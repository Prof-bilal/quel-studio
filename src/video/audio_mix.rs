use crate::video::modes::AudioPolicy;
use crate::video::sfx::SfxEvent;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Broadcast loudness target for mixed video audio (EBU/streaming standard).
pub const TARGET_LUFS: f32 = -14.0;
pub const TARGET_TP_DB: f32 = -1.5;
pub const TARGET_LRA: f32 = 11.0;

/// Built-in CC0 BGM mood names selectable via `--bgm <mood>` or `.quel/brand.json`.
pub const BGM_MOODS: &[&str] = &[
    "minimal_pulse",
    "dark_ambient",
    "cinematic_pad",
    "light_groove",
];

/// Common audio normalization applied to every input branch before mixing so
/// mono TTS WAVs and stereo BGM beds never cause silent channel mismatches.
pub const NORMALIZE_BRANCH_FILTER: &str =
    "aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo";

/// Sidechain compressor settings (first input = BGM bed, second input = VO control key `[sc]`).
pub const SIDECHAIN_DUCK_FILTER: &str =
    "sidechaincompress=threshold=0.035:ratio=8:attack=20:release=450";

/// Broadcast loudness normalization filter applied at the final mix bus.
pub const LOUDNORM_FILTER: &str = "loudnorm=I=-14:TP=-1.5:LRA=11";

/// Supported Kokoro-82M built-in language codes (zero extra model downloads).
pub const KOKORO_SUPPORTED_LANGS: &[&str] = &[
    "en-us", "en-gb", "hi", "es", "fr", "ja", "zh", "it", "pt",
];

/// Return `"rtl"` for right-to-left languages (`ur`, `ar`, `fa`, `he`), else `"ltr"`.
pub fn direction_for_lang(lang: &str) -> &'static str {
    let base = lang
        .trim()
        .to_ascii_lowercase()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_string();
    match base.as_str() {
        "ur" | "ar" | "fa" | "he" => "rtl",
        _ => "ltr",
    }
}

/// Resolve a friendly male/female voice persona preset (or explicit Kokoro voice id)
/// to a built-in `kokoro-v1.0.int8.onnx` voice identifier.
pub fn resolve_voice_preset(input: &str) -> String {
    match input.trim().to_ascii_lowercase().as_str() {
        "female:crisp_presenter" | "crisp_presenter" => "af_heart".into(),
        "female:warm_british" | "warm_british" => "bf_emma".into(),
        "male:calm_tech" | "calm_tech" => "am_michael".into(),
        "male:deep_doc" | "deep_doc" => "bm_george".into(),
        "male:punchy_launch" | "punchy_launch" => "am_fenrir".into(),
        other if !other.is_empty() => other.to_string(),
        _ => "af_heart".into(),
    }
}

/// Load a per-language pronunciation lexicon (`tts_lexicon.<lang>.json`), falling
/// back cleanly to the default `tts_lexicon.json` when absent.
pub fn load_lexicon_json_for_lang(lang: &str, project_dir: Option<&Path>) -> Option<String> {
    let clean_lang = lang
        .trim()
        .to_ascii_lowercase()
        .replace('_', "-");
    let base_lang = clean_lang.split('-').next().unwrap_or(&clean_lang);
    let mut candidates = Vec::new();
    if let Some(dir) = project_dir {
        candidates.push(dir.join(".quel").join(format!("tts_lexicon.{clean_lang}.json")));
        candidates.push(dir.join(".quel").join(format!("tts_lexicon.{base_lang}.json")));
        candidates.push(dir.join(".quel").join("tts_lexicon.json"));
    }
    for path in candidates {
        if path.is_file()
            && let Ok(raw) = std::fs::read_to_string(&path)
        {
            return Some(raw);
        }
    }
    Some(include_str!("../../assets/studio/tts/tts_lexicon.json").to_string())
}

/// Pluggable trait for regional dialects (e.g. Urdu `ur-PK`) supplied by an
/// optional user-configured plugin without hard-coding cloud keys into core.
pub trait RegionalTtsProvider: Send + Sync {
    fn lang_code(&self) -> &str;
    fn synthesize(&self, text: &str, out_wav: &Path) -> Result<()>;
}

/// Attribution record written to `credits.json` whenever an external CC0 track is used.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudioCredit {
    pub title: String,
    pub license: String,
    pub source_url: String,
    pub attribution: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CreditsFile {
    #[serde(default)]
    pub tracks: Vec<AudioCredit>,
}

/// Build the strict CC0-only Freesound search URL (gated by `FREESOUND_API_KEY`).
pub fn build_freesound_cc0_search_url(query: &str, api_key: &str) -> String {
    let encoded_q = query.trim().replace(' ', "+");
    let encoded_filter = "license%3A%22Creative+Commons+0%22";
    format!(
        "https://freesound.org/apiv2/search/text/?query={encoded_q}&filter={encoded_filter}&fields=id,name,license,url,previews&token={api_key}"
    )
}

/// Plan returned by [`build_audio_mix_plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioMixPlan {
    /// Emit zero audio stream (`-an`), zero BGM, zero SFX (`landing-loop`).
    MutedNoAudio,
    /// No BGM and no SFX: pass clean voiceover through directly (loudness normalized).
    PassThroughVoice,
    /// Full FFmpeg `filter_complex` graph with `aformat`, `asplit=2`, sidechain ducking,
    /// optional SFX bus, `amix`, and `loudnorm=I=-14:TP=-1.5:LRA=11`.
    FilterComplex {
        input_args: Vec<String>,
        filter_complex: String,
        output_map: String,
    },
}

/// Build a deterministic broadcast FFmpeg audio mixing plan for VO + optional BGM + SFX.
pub fn build_audio_mix_plan(
    audio_policy: AudioPolicy,
    voice_wav: Option<&Path>,
    bgm_path: Option<&Path>,
    sfx_events: &[(SfxEvent, PathBuf)],
) -> AudioMixPlan {
    if audio_policy == AudioPolicy::MutedLoop {
        return AudioMixPlan::MutedNoAudio;
    }
    let Some(vo) = voice_wav else {
        return AudioMixPlan::MutedNoAudio;
    };
    if bgm_path.is_none() && sfx_events.is_empty() {
        return AudioMixPlan::PassThroughVoice;
    }

    let mut input_args = vec!["-i".into(), vo.display().to_string()];
    let mut filters = Vec::new();
    let mut mix_inputs = vec!["[vox]".to_string()];
    let mut next_idx = 1usize;

    if let Some(bgm) = bgm_path {
        // Split voiceover into `[sc]` (sidechain key) and `[vox]` (program audio).
        filters.push(format!(
            "[0:a]{NORMALIZE_BRANCH_FILTER},asplit=2[sc][vox]"
        ));
        input_args.extend(["-stream_loop".into(), "-1".into(), "-i".into(), bgm.display().to_string()]);
        let bgm_idx = next_idx;
        next_idx += 1;
        filters.push(format!(
            "[{bgm_idx}:a]{NORMALIZE_BRANCH_FILTER},volume=-16dB[bed_raw]"
        ));
        // First input MUST be the BGM bed, second MUST be `[sc]`.
        filters.push(format!(
            "[bed_raw][sc]{SIDECHAIN_DUCK_FILTER}[bed]"
        ));
        mix_inputs.push("[bed]".into());
    } else {
        filters.push(format!("[0:a]{NORMALIZE_BRANCH_FILTER}[vox]"));
    }

    if !sfx_events.is_empty() {
        let mut sfx_labels = Vec::new();
        for (i, (ev, path)) in sfx_events.iter().enumerate() {
            input_args.extend(["-i".into(), path.display().to_string()]);
            let idx = next_idx;
            next_idx += 1;
            let delay_ms = (ev.at_sec.max(0.0) * 1000.0).round() as u64;
            let label = format!("[sfx{i}]");
            filters.push(format!(
                "[{idx}:a]{NORMALIZE_BRANCH_FILTER},volume={}dB,adelay={delay_ms}|{delay_ms}{label}",
                ev.gain_db
            ));
            sfx_labels.push(label);
        }
        if sfx_labels.len() == 1 {
            filters.push(format!("{}anull[sfx]", sfx_labels[0]));
        } else {
            filters.push(format!(
                "{}amix=inputs={}:duration=longest:normalize=0[sfx]",
                sfx_labels.join(""),
                sfx_labels.len()
            ));
        }
        mix_inputs.push("[sfx]".into());
    }

    filters.push(format!(
        "{}amix=inputs={}:duration=first:normalize=0,{LOUDNORM_FILTER}[aout]",
        mix_inputs.join(""),
        mix_inputs.len()
    ));

    AudioMixPlan::FilterComplex {
        input_args,
        filter_complex: filters.join(";"),
        output_map: "[aout]".into(),
    }
}

/// Execute the FFmpeg audio mix plan to produce `out_wav`.
pub fn execute_audio_mix(
    plan: &AudioMixPlan,
    voice_wav: Option<&Path>,
    out_wav: &Path,
) -> Result<bool> {
    match plan {
        AudioMixPlan::MutedNoAudio => Ok(false),
        AudioMixPlan::PassThroughVoice => {
            if let Some(vo) = voice_wav {
                let status = Command::new("ffmpeg")
                    .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
                    .arg(vo)
                    .args(["-af", &format!("{NORMALIZE_BRANCH_FILTER},{LOUDNORM_FILTER}")])
                    .arg(out_wav)
                    .status()
                    .context("failed spawning ffmpeg for voice loudness normalize")?;
                anyhow::ensure!(status.success(), "ffmpeg voice normalize failed ({status})");
                Ok(true)
            } else {
                Ok(false)
            }
        }
        AudioMixPlan::FilterComplex {
            input_args,
            filter_complex,
            output_map,
        } => {
            let status = Command::new("ffmpeg")
                .args(["-y", "-hide_banner", "-loglevel", "error"])
                .args(input_args)
                .args(["-filter_complex", filter_complex, "-map", output_map])
                .arg(out_wav)
                .status()
                .context("failed spawning ffmpeg for audio mix")?;
            anyhow::ensure!(status.success(), "ffmpeg audio mix failed ({status})");
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_mix_filtergraph_normalizes_ducks_and_bypasses_muted_loop() {
        let vo = Path::new("/tmp/vo.wav");
        let bgm = Path::new("/tmp/bgm.wav");
        let sfx = vec![(
            SfxEvent {
                at_sec: 1.2,
                id: "click_crisp".into(),
                gain_db: -20.0,
            },
            PathBuf::from("/tmp/click.wav"),
        )];

        // MutedLoop bypasses everything.
        assert_eq!(
            build_audio_mix_plan(AudioPolicy::MutedLoop, Some(vo), Some(bgm), &sfx),
            AudioMixPlan::MutedNoAudio
        );

        // No BGM and no SFX passes voice through cleanly.
        assert_eq!(
            build_audio_mix_plan(AudioPolicy::Vo, Some(vo), None, &[]),
            AudioMixPlan::PassThroughVoice
        );

        // Full mix checks required filtergraph invariants.
        match build_audio_mix_plan(AudioPolicy::VoSfx, Some(vo), Some(bgm), &sfx) {
            AudioMixPlan::FilterComplex { filter_complex, output_map, .. } => {
                assert_eq!(output_map, "[aout]");
                assert!(filter_complex.contains("aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo"));
                assert!(filter_complex.contains("asplit=2[sc][vox]"));
                assert!(
                    filter_complex.contains("[bed_raw][sc]sidechaincompress=threshold=0.035:ratio=8:attack=20:release=450[bed]"),
                    "sidechaincompress must receive [bed_raw][sc] in that exact order, got: {filter_complex}"
                );
                assert!(filter_complex.contains("amix=inputs=3:duration=first:normalize=0"));
                assert!(filter_complex.contains("loudnorm=I=-14:TP=-1.5:LRA=11"));
            }
            other => panic!("expected FilterComplex, got {other:?}"),
        }
    }

    #[test]
    fn voice_presets_lexicon_fallback_and_rtl_detection_work() {
        assert_eq!(resolve_voice_preset("female:crisp_presenter"), "af_heart");
        assert_eq!(resolve_voice_preset("female:warm_british"), "bf_emma");
        assert_eq!(resolve_voice_preset("male:calm_tech"), "am_michael");
        assert_eq!(resolve_voice_preset("male:deep_doc"), "bm_george");
        assert_eq!(resolve_voice_preset("male:punchy_launch"), "am_fenrir");
        assert_eq!(resolve_voice_preset("custom_voice"), "custom_voice");

        for rtl in ["ur", "ur-PK", "ar", "fa", "he-IL"] {
            assert_eq!(direction_for_lang(rtl), "rtl", "expected rtl for {rtl}");
        }
        for ltr in ["en-us", "en-gb", "hi", "es", "fr", "ja", "zh", "it", "pt"] {
            assert_eq!(direction_for_lang(ltr), "ltr", "expected ltr for {ltr}");
        }

        // Per-language lexicon falls back to built-in tts_lexicon.json.
        let lex = load_lexicon_json_for_lang("es", None).expect("fallback lexicon");
        assert!(lex.contains("RAM") || lex.contains("SQLite"));

        // Freesound helper enforces CC0-only filter.
        let url = build_freesound_cc0_search_url("ambient pulse", "testkey");
        assert!(url.contains("license%3A%22Creative+Commons+0%22"));
    }

    #[test]
    fn ffmpeg_5s_synthetic_mix_preserves_voice_near_minus_14_lufs() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let tmp = std::env::temp_dir().join(format!("quel-mix-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let vo = tmp.join("vo.wav");
        let bgm = tmp.join("bgm.wav");
        let out = tmp.join("out.wav");

        // 5s synthetic mono VO + 5s stereo BGM bed
        assert!(
            Command::new("ffmpeg")
                .args(["-y", "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=5", "-ac", "1"])
                .arg(&vo)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("ffmpeg")
                .args(["-y", "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "sine=frequency=110:duration=5", "-ac", "2"])
                .arg(&bgm)
                .status()
                .unwrap()
                .success()
        );

        let plan = build_audio_mix_plan(AudioPolicy::VoSfx, Some(&vo), Some(&bgm), &[]);
        assert!(execute_audio_mix(&plan, Some(&vo), &out).unwrap());
        assert!(std::fs::metadata(&out).unwrap().len() > 10_000);

        let probe = Command::new("ffmpeg")
            .args(["-hide_banner", "-nostats", "-i"])
            .arg(&out)
            .args(["-af", "ebur128=framelog=quiet", "-f", "null", "-"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&probe.stderr);
        if let Some(line) = stderr.lines().rev().find(|l| l.trim_start().starts_with("I:"))
            && let Some(val_str) = line.split_whitespace().nth(1)
            && let Ok(lufs) = val_str.parse::<f32>()
        {
            assert!(
                (lufs - (-14.0)).abs() <= 2.0,
                "expected integrated loudness near -14 LUFS, got {lufs} (line: {line})"
            );
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
