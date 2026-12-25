use crate::video::local_tts;
use crate::video::storyboard::{Scene, TtsConfig, TtsProvider};
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Measure the real duration of an audio/video clip using `ffprobe`.
pub fn ffprobe_duration_sec(path: &Path) -> Result<f64> {
    let output = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .output()
        .with_context(|| format!("failed to launch ffprobe for {}", path.display()))?;
    if !output.status.success() {
        bail!(
            "ffprobe failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let value: f64 = raw
        .trim()
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .parse()
        .with_context(|| format!("ffprobe gave invalid duration `{raw}` for {}", path.display()))?;
    if !(value.is_finite() && value > 0.0) {
        bail!("ffprobe returned non-positive duration {value} for {}", path.display());
    }
    Ok(value)
}

fn find_audio_in_shots(shots_dir: &Path, scene_id: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(shots_dir).ok()?;
    let mut out: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            if !matches!(ext.as_deref(), Some("wav" | "mp3" | "m4a" | "flac" | "aiff" | "aac")) {
                return false;
            }
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            stem == scene_id
                || stem.starts_with(&format!("{scene_id}-"))
                || stem.starts_with(&format!("{scene_id}_"))
        })
        .collect();
    out.sort();
    out.into_iter().next()
}

/// Pluggable audio-first voice step.
/// Order: explicit local WAV path → `shots/<scene-id>.*` → API TTS (BYOK key).
pub async fn resolve_voice_clip(
    scene: &Scene,
    tts: &TtsConfig,
    storyboard_base: &Path,
    shots_dir: &Path,
    audio_work_dir: &Path,
) -> Result<PathBuf> {
    if let Some(rel) = scene.voice_wav.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(rel);
        let resolved = if p.is_absolute() { p } else { storyboard_base.join(p) };
        if resolved.is_file() {
            return Ok(resolved);
        }
        if let Some(name) = Path::new(rel).file_name()
            && shots_dir.join(name).is_file()
        {
            return Ok(shots_dir.join(name));
        }
        if tts.provider == TtsProvider::LocalWav {
            bail!(
                "scene `{}` voice clip `{}` not found (also checked {}). Drop a WAV there or set tts.provider.",
                scene.id,
                resolved.display(),
                shots_dir.display()
            );
        }
    }
    if let Some(found) = find_audio_in_shots(shots_dir, &scene.id) {
        return Ok(found);
    }
    match tts.provider {
        TtsProvider::LocalWav => bail!(
            "scene `{}` has no local WAV voice clip. Add `voice_wav` in the storyboard or drop `{id}.wav` into `{}`.",
            scene.id,
            shots_dir.display(),
            id = scene.id
        ),
        TtsProvider::OpenAi => {
            let key = std::env::var("OPENAI_API_KEY")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .context(
                    "OpenAI TTS needs OPENAI_API_KEY (BYOK). Set it or use tts.provider=local_wav.",
                )?;
            std::fs::create_dir_all(audio_work_dir)?;
            let path = audio_work_dir.join(format!("{}-openai.wav", scene.id));
            openai_tts(&scene.voice_text(), &key, tts, &path).await?;
            Ok(path)
        }
        TtsProvider::Local => {
            let backend = local_tts::detect_local_tts(storyboard_base, tts).context(
                "tts.provider=local needs a local CPU TTS backend (Kokoro-82M ONNX, Piper, or espeak-ng/flite). Install one or use tts.provider=local_wav.",
            )?;
            std::fs::create_dir_all(audio_work_dir)?;
            local_tts::synthesize_scene_voice(
                &scene.voice_text(),
                &backend,
                audio_work_dir,
                &scene.id,
            )
        }
        TtsProvider::ElevenLabs => {
            let key = std::env::var("ELEVENLABS_API_KEY")
                .ok()
                .or_else(|| std::env::var("XI_API_KEY").ok())
                .filter(|v| !v.trim().is_empty())
                .context(
                    "ElevenLabs TTS needs ELEVENLABS_API_KEY (BYOK). Set it or use tts.provider=local_wav.",
                )?;
            std::fs::create_dir_all(audio_work_dir)?;
            let path = audio_work_dir.join(format!("{}-elevenlabs.mp3", scene.id));
            elevenlabs_tts(&scene.voice_text(), &key, tts, &path).await?;
            Ok(path)
        }
    }
}

async fn openai_tts(text: &str, key: &str, tts: &TtsConfig, out: &Path) -> Result<()> {
    let model = tts.model.as_deref().unwrap_or("gpt-4o-mini-tts");
    let voice = tts.voice.as_deref().unwrap_or("alloy");
    let client = crate::http::shared_http_client();
    let resp = client
        .post("https://api.openai.com/v1/audio/speech")
        .timeout(Duration::from_secs(90))
        .bearer_auth(key.trim())
        .json(&json!({
            "model": model,
            "voice": voice,
            "input": text,
            "response_format": "wav"
        }))
        .send()
        .await
        .context("failed calling OpenAI TTS")?;
    let status = resp.status();
    let bytes = resp.bytes().await?.to_vec();
    if !status.is_success() {
        bail!(
            "OpenAI TTS error ({status}): {}",
            String::from_utf8_lossy(&bytes).chars().take(200).collect::<String>()
        );
    }
    std::fs::write(out, &bytes).with_context(|| format!("failed writing {}", out.display()))
}

async fn elevenlabs_tts(text: &str, key: &str, tts: &TtsConfig, out: &Path) -> Result<()> {
    let voice_id = tts.voice.as_deref().unwrap_or("21m00Tcm4TlvDq8ikWAM");
    let model = tts.model.as_deref().unwrap_or("eleven_multilingual_v2");
    let url = format!("https://api.elevenlabs.io/v1/text-to-speech/{voice_id}?output_format=mp3_44100_128");
    let client = crate::http::shared_http_client();
    let resp = client
        .post(&url)
        .timeout(Duration::from_secs(90))
        .header("xi-api-key", key.trim())
        .json(&json!({"text": text, "model_id": model}))
        .send()
        .await
        .context("failed calling ElevenLabs TTS")?;
    let status = resp.status();
    let bytes = resp.bytes().await?.to_vec();
    if !status.is_success() {
        bail!(
            "ElevenLabs TTS error ({status}): {}",
            String::from_utf8_lossy(&bytes).chars().take(200).collect::<String>()
        );
    }
    std::fs::write(out, &bytes).with_context(|| format!("failed writing {}", out.display()))
}

/// One caption beat (max 2 short lines) synced to a slice of the voice clip.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CaptionBeat {
    pub lines: Vec<String>,
    pub text: String,
    pub start: f64,
    pub end: f64,
}

fn wrap_lines(text: &str, max_chars: usize, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if candidate.chars().count() <= max_chars || current.is_empty() && word.chars().count() <= max_chars {
            current = candidate;
        } else {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            if word.chars().count() <= max_chars {
                current = word.to_string();
            } else {
                // Hard-break an oversized single word.
                let mut rest: Vec<char> = word.chars().collect();
                while rest.len() > max_chars {
                    let chunk: String = rest.iter().take(max_chars).collect();
                    lines.push(chunk);
                    rest = rest.iter().skip(max_chars).copied().collect();
                }
                current = rest.into_iter().collect();
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            let mut chars: Vec<char> = last.chars().collect();
            if chars.len() >= max_chars {
                chars.truncate(max_chars.saturating_sub(1));
            } else if !chars.is_empty() {
                chars.pop();
            }
            chars.push('…');
            *last = chars.into_iter().collect();
        }
    }
    lines
}

fn ends_clause(word: &str) -> bool {
    let trimmed = word.trim_end_matches(['"', '\'', ')', ']', '\u{201d}', '\u{2019}']);
    trimmed.ends_with(['.', '!', '?', ';', ':'])
}

/// Words that must never end a caption chunk (dangling articles, conjunctions,
/// prepositions, and auxiliaries).
const DANGLING_WORDS: &[&str] = &[
    "a", "an", "the", "or", "and", "but", "nor", "in", "on", "to", "of", "for", "with",
    "at", "by", "from", "as", "is", "are", "was", "were", "be", "been", "being", "that",
    "which", "this", "these", "those", "it", "its", "your", "our", "my", "their", "his",
    "her", "than", "then", "so", "if", "when", "while", "into", "onto", "over", "under",
    "about", "not", "no", "per", "via", "vs", "very", "can", "will", "would", "should",
    "could", "have", "has", "had", "do", "does", "did",
];

fn normalized_word(word: &str) -> String {
    word.trim_matches(|c: char| !(c.is_alphanumeric() || c == '_'))
        .to_ascii_lowercase()
}

fn is_dangling(word: &str) -> bool {
    let w = normalized_word(word);
    !w.is_empty() && DANGLING_WORDS.contains(&w.as_str())
}

fn fits_two_lines(text: &str, max_chars: usize) -> bool {
    wrap_lines(text, max_chars, 99).len() <= 2
}

/// Split a clause into 4–7 word chunks (target 5), never leaving a 1-word
/// remainder and never ending a chunk on a dangling word.
fn split_clause_chunks(clause: &[&str], max_chars: usize) -> Vec<Vec<String>> {
    if clause.is_empty() {
        return Vec::new();
    }
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut idx = 0usize;
    while idx < clause.len() {
        let remaining = clause.len() - idx;
        let take = if remaining <= 7 {
            remaining
        } else if remaining % 5 == 1 {
            4
        } else {
            5
        };
        let take = take.max(1).min(remaining);
        groups.push(clause[idx..idx + take].iter().map(|s| s.to_string()).collect());
        idx += take;
    }
    // Split over-wide chunks so each fits two lines at max_chars.
    let mut fitted: Vec<Vec<String>> = Vec::new();
    fn fit_recursive(chunk: Vec<String>, max_chars: usize, out: &mut Vec<Vec<String>>) {
        let text = chunk.join(" ");
        if chunk.len() <= 2 || fits_two_lines(&text, max_chars) {
            out.push(chunk);
            return;
        }
        let mid = chunk.len() / 2;
        fit_recursive(chunk[..mid].to_vec(), max_chars, out);
        fit_recursive(chunk[mid..].to_vec(), max_chars, out);
    }
    for chunk in groups {
        fit_recursive(chunk, max_chars, &mut fitted);
    }
    let mut groups = fitted;

    // Fix dangling words and 1-word orphans; repeat until stable.
    for _ in 0..4 {
        let mut changed = false;
        let mut i = 0usize;
        while i < groups.len() {
            if groups[i].len() > 7 {
                let mid = groups[i].len() / 2;
                let tail = groups[i].split_off(mid);
                groups.insert(i + 1, tail);
                changed = true;
            }
            i += 1;
        }
        for i in 0..groups.len().saturating_sub(1) {
            while groups[i].len() > 2
                && groups[i].last().is_some_and(|w| is_dangling(w))
            {
                let Some(moved) = groups[i].pop() else {
                    break;
                };
                groups[i + 1].insert(0, moved);
                changed = true;
            }
        }
        let mut i = 0usize;
        while i < groups.len() {
            if groups[i].len() <= 1 && groups.len() > 1 {
                if i > 0 && groups[i - 1].len() < 7 {
                    let g = groups.remove(i);
                    groups[i - 1].extend(g);
                } else if i + 1 < groups.len() && groups[i + 1].len() < 7 {
                    let g = groups.remove(i);
                    groups[i].splice(0..0, g);
                } else if i > 0 {
                    let g = groups.remove(i);
                    groups[i - 1].extend(g);
                } else {
                    let g = groups.remove(i);
                    groups[0].splice(0..0, g);
                }
                changed = true;
                continue;
            }
            i += 1;
        }
        if !changed {
            break;
        }
    }
    groups.retain(|g| !g.is_empty());
    groups
}

/// Split a caption into phrase-aware segments: break on punctuation/clauses,
/// 4–7 words per chunk, minimum 2 words, never ending on a dangling
/// article/conjunction/preposition. One-word clauses merge into a neighbor.
pub fn split_caption_segments(
    text: &str,
    max_chars: usize,
    _max_beat_sec: f64,
    _total_duration: f64,
) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return vec![String::new()];
    }
    // 1. Group words into clauses on sentence/clause punctuation.
    let mut clauses: Vec<Vec<&str>> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for word in &words {
        current.push(word);
        if ends_clause(word) {
            clauses.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        clauses.push(current);
    }
    // 2. Phrase-aware chunks inside each clause.
    let mut segments: Vec<String> = Vec::new();
    for clause in clauses {
        for group in split_clause_chunks(&clause, max_chars.max(16)) {
            let joined = group.join(" ");
            if !joined.trim().is_empty() {
                segments.push(joined);
            }
        }
    }
    if segments.is_empty() {
        segments.push(String::new());
    }
    segments
}

/// Word-level timing inside one caption beat, derived from the audio beat span
/// and weighted by word length so active-word highlighting locks to audio.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct WordTiming {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

pub fn word_timings(text: &str, start: f64, end: f64) -> Vec<WordTiming> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let weights: Vec<f64> = words
        .iter()
        .map(|w| {
            let alnum = w.chars().filter(|c| c.is_alphanumeric()).count() as f64;
            alnum + 1.0
        })
        .collect();
    let total: f64 = weights.iter().sum::<f64>().max(1.0);
    let dur = (end - start).max(0.0);
    let mut cursor = start;
    let mut out = Vec::with_capacity(words.len());
    for (word, weight) in words.iter().zip(weights.iter()) {
        let d = dur * weight / total;
        let s = cursor;
        cursor += d;
        out.push(WordTiming {
            text: word.to_string(),
            start: s,
            end: cursor,
        });
    }
    if let Some(last) = out.last_mut() {
        last.end = end;
    }
    out
}

/// Build synced caption beats that exactly cover `scene_duration`.
pub fn build_caption_beats(
    text: &str,
    scene_duration: f64,
    aspect_ratio: &str,
    max_beat_sec: f64,
) -> Vec<CaptionBeat> {
    let max_chars = if aspect_ratio == "9:16" { 24 } else { 44 };
    let segments = split_caption_segments(text, max_chars, max_beat_sec, scene_duration);
    let total_words: usize = segments
        .iter()
        .map(|s| s.split_whitespace().count().max(1))
        .sum();
    let mut beats = Vec::new();
    let mut cursor = 0.0_f64;
    for (idx, seg) in segments.iter().enumerate() {
        let words = seg.split_whitespace().count().max(1) as f64;
        let dur = if idx + 1 == segments.len() {
            (scene_duration - cursor).max(0.05)
        } else {
            (scene_duration * words / total_words as f64).max(0.05)
        };
        let end = if idx + 1 == segments.len() {
            scene_duration
        } else {
            (cursor + dur).min(scene_duration)
        };
        beats.push(CaptionBeat {
            lines: wrap_lines(seg, max_chars, 2),
            text: seg.trim().to_string(),
            start: cursor,
            end,
        });
        cursor = end;
    }
    if let Some(last) = beats.last_mut() {
        last.end = scene_duration;
    }
    beats
}

fn fmt_timestamp(sec: f64, comma: bool) -> String {
    let clamped = sec.max(0.0);
    let total_ms = (clamped * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let s = total_s % 60;
    let total_m = total_s / 60;
    let m = total_m % 60;
    let h = total_m / 60;
    let sep = if comma { ',' } else { '.' };
    format!("{h:02}:{m:02}:{s:02}{sep}{ms:03}")
}

pub fn format_srt(beats: &[(f64, f64, String)]) -> String {
    let mut out = String::new();
    for (idx, (start, end, text)) in beats.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            idx + 1,
            fmt_timestamp(*start, true),
            fmt_timestamp(*end, true),
            text
        ));
    }
    out
}

pub fn format_vtt(beats: &[(f64, f64, String)]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for (idx, (start, end, text)) in beats.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            idx + 1,
            fmt_timestamp(*start, false),
            fmt_timestamp(*end, false),
            text
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_beats_never_exceed_two_lines_and_cover_clip() {
        let text = "One router for Cloudflare, Hugging Face, Gemini, OpenAI, and local SVG. Every remote provider is BYOK and fails clearly when a key is missing.";
        let beats = build_caption_beats(text, 5.4, "16:9", 3.0);
        assert!(beats.len() >= 2, "long text splits into beats: {beats:?}");
        assert!((beats.last().unwrap().end - 5.4).abs() < 1e-6);
        let mut cursor = 0.0;
        for beat in &beats {
            assert!(beat.lines.len() <= 2, "max 2 lines: {:?}", beat.lines);
            assert!(beat.end > beat.start);
            assert!((beat.start - cursor).abs() < 1e-6);
            cursor = beat.end;
        }
    }

    #[test]
    fn caption_segments_keep_short_sentences_whole() {
        let text = "Meet Quel. One calm place. Your files stay home.";
        let segs = split_caption_segments(text, 44, 3.0, 6.0);
        assert_eq!(
            segs,
            vec!["Meet Quel.", "One calm place.", "Your files stay home."]
        );
    }

    #[test]
    fn long_sentence_without_punctuation_falls_back_to_words() {
        let text = "word ".repeat(40);
        let segs = split_caption_segments(&text, 44, 3.0, 16.0);
        assert!(segs.len() > 1, "long sentence must split: {segs:?}");
        assert_eq!(segs.join(" ").split_whitespace().count(), 40);
        for seg in &segs {
            assert!(wrap_lines(seg, 44, 99).len() <= 2, "too many lines: {seg}");
        }
    }

    #[test]
    fn blank_caption_returns_single_empty_segment() {
        assert_eq!(
            split_caption_segments("   ", 44, 3.0, 2.0),
            vec![String::new()]
        );
    }

    #[test]
    fn srt_and_vtt_timestamps_are_valid() {
        let srt = format_srt(&[(0.0, 1.25, "Hello".into()), (1.25, 3.0, "World".into())]);
        assert!(srt.contains("00:00:00,000 --> 00:00:01,250"));
        assert!(srt.contains("2\n00:00:01,250 --> 00:00:03,000"));
        let vtt = format_vtt(&[(0.5, 2.0, "Hi".into())]);
        assert!(vtt.starts_with("WEBVTT"));
        assert!(vtt.contains("00:00:00.500 --> 00:00:02.000"));
    }

    #[test]
    fn local_tts_provider_parses_and_detects_backends() {
        let p: TtsProvider = serde_json::from_str("\"local\"").unwrap();
        assert_eq!(p, TtsProvider::Local);
        let p2: TtsProvider = serde_json::from_str("\"local_wav\"").unwrap();
        assert_eq!(p2, TtsProvider::LocalWav);
        // Backend selection prefers Kokoro when assets+python exist, else
        // falls back through Piper/espeak; with none present it returns None.
        let tmp = std::env::temp_dir().join(format!("quel-tts-sel-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let cfg = TtsConfig::default();
        // With no assets on PATH the detector must return None or a real
        // backend — never panic.
        let _ = local_tts::detect_local_tts(&tmp, &cfg);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn narration_caption_chunks_never_dangle() {
        let text = "Ten agents share one terminal on eight gigs of RAM.                     Stop juggling five browser tabs and heavy Electron apps.                     Warden fails closed, so dot env, ssh, and aws stay locked out.";
        let segs = split_caption_segments(text, 44, 3.0, 30.0);
        assert!(segs.len() >= 3, "{segs:?}");
        for seg in &segs {
            let words = seg.split_whitespace().count();
            assert!(words >= 2, "1-word orphan: {seg}");
            assert!(words <= 7, "chunk too long: {seg}");
            let last = seg.split_whitespace().last().unwrap();
            assert!(!is_dangling(last), "dangling end word: {seg}");
        }
    }

    #[test]
    fn probe_real_duration_requires_existing_media() {
        let tmp = std::env::temp_dir().join(format!("quel-probe-{}.wav", uuid::Uuid::new_v4()));
        let status = std::process::Command::new("ffmpeg")
            .args(["-y", "-f", "lavfi", "-i", "sine=frequency=220:duration=1.37", "-ar", "48000", "-ac", "2"])
            .arg(&tmp)
            .status()
            .expect("ffmpeg");
        assert!(status.success());
        let dur = ffprobe_duration_sec(&tmp).unwrap();
        assert!((dur - 1.37).abs() < 0.05, "probed {dur}");
        let _ = std::fs::remove_file(&tmp);
    }
}
