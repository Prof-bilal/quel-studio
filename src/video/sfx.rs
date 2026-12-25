use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;
use std::path::{Path, PathBuf};

/// Default micro-SFX level relative to voiceover (subtle, never jarring).
pub const DEFAULT_SFX_GAIN_DB: f32 = -20.0;

/// All 12 procedurally synthesized micro-SFX identifiers (zero copyrighted assets).
pub const ALL_SFX_IDS: &[&str] = &[
    "click_crisp",
    "whoosh_soft",
    "pop_toast",
    "approve_chime",
    "key_tap",
    "crt_off",
    "chapter_swell",
    "counter_tick",
    "alert_soft",
    "slide_in",
    "focus_in",
    "end_resolve",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SfxEvent {
    pub at_sec: f64,
    pub id: String,
    #[serde(default = "default_sfx_gain_db")]
    pub gain_db: f32,
}

fn default_sfx_gain_db() -> f32 {
    DEFAULT_SFX_GAIN_DB
}

/// Auto-emit subtle SFX defaults for a scene's motion primitive while enforcing
/// the restraint budget of **at most 1 SFX per beat**.
pub fn auto_sfx_for_primitive(layout: &str, scene_start_sec: f64, beat_sec: f64) -> Vec<SfxEvent> {
    let mut events = Vec::new();
    match layout {
        "cursor_action_toast" => {
            events.push(SfxEvent {
                at_sec: scene_start_sec + 1.0,
                id: "click_crisp".into(),
                gain_db: DEFAULT_SFX_GAIN_DB,
            });
            events.push(SfxEvent {
                at_sec: scene_start_sec + 1.0 + beat_sec.max(0.5),
                id: "pop_toast".into(),
                gain_db: DEFAULT_SFX_GAIN_DB,
            });
        }
        "kinetic_headline_caption" => events.push(SfxEvent {
            at_sec: scene_start_sec,
            id: "whoosh_soft".into(),
            gain_db: DEFAULT_SFX_GAIN_DB,
        }),
        "spotlight_modal" => events.push(SfxEvent {
            at_sec: scene_start_sec + 0.08,
            id: "focus_in".into(),
            gain_db: DEFAULT_SFX_GAIN_DB,
        }),
        "stacked_deck" => events.push(SfxEvent {
            at_sec: scene_start_sec + 0.12,
            id: "slide_in".into(),
            gain_db: DEFAULT_SFX_GAIN_DB,
        }),
        "kinetic_cta" => events.push(SfxEvent {
            at_sec: scene_start_sec,
            id: "end_resolve".into(),
            gain_db: DEFAULT_SFX_GAIN_DB,
        }),
        _ => {}
    }
    enforce_sfx_budget(events, beat_sec.max(0.5))
}

/// Enforce max 1 SFX event per `min_gap_sec` beat window.
pub fn enforce_sfx_budget(mut events: Vec<SfxEvent>, min_gap_sec: f64) -> Vec<SfxEvent> {
    events.sort_by(|a, b| a.at_sec.total_cmp(&b.at_sec));
    let mut kept: Vec<SfxEvent> = Vec::new();
    for ev in events {
        if let Some(last) = kept.last()
            && ev.at_sec - last.at_sec < min_gap_sec
        {
            continue;
        }
        kept.push(ev);
    }
    kept
}

/// Synthesize a tiny 48 kHz mono 16-bit PCM WAV for any of the 12 micro-SFX IDs.
pub fn synthesize_sfx_wav(id: &str) -> Vec<u8> {
    let sr = 48_000u32;
    let (dur_s, freq_start, freq_end, attack_s, is_noise) = match id {
        "click_crisp" => (0.045, 2200.0, 900.0, 0.002, true),
        "whoosh_soft" => (0.28, 320.0, 120.0, 0.06, true),
        "pop_toast" => (0.09, 520.0, 880.0, 0.005, false),
        "approve_chime" => (0.22, 660.0, 990.0, 0.008, false),
        "key_tap" => (0.03, 1800.0, 600.0, 0.001, true),
        "crt_off" => (0.25, 1600.0, 60.0, 0.005, false),
        "chapter_swell" => (0.45, 180.0, 360.0, 0.14, false),
        "counter_tick" => (0.025, 1400.0, 1100.0, 0.001, false),
        "alert_soft" => (0.18, 440.0, 392.0, 0.01, false),
        "slide_in" => (0.16, 260.0, 520.0, 0.03, true),
        "focus_in" => (0.18, 380.0, 640.0, 0.02, false),
        "end_resolve" => (0.42, 440.0, 220.0, 0.02, false),
        _ => (0.08, 600.0, 400.0, 0.005, false),
    };
    let n = (dur_s * sr as f32).round() as usize;
    let mut pcm = Vec::with_capacity(n * 2);
    let mut phase = 0.0f32;
    let mut lfsr: u32 = 0xACE1;

    for i in 0..n {
        let t = i as f32 / sr as f32;
        let u = t / dur_s;
        let env = if t < attack_s {
            t / attack_s.max(0.0005)
        } else {
            ((1.0 - u).max(0.0)).powf(2.2)
        };
        let freq = freq_start + (freq_end - freq_start) * u;
        phase += 2.0 * PI * freq / sr as f32;
        let tone = phase.sin();
        let sample = if is_noise {
            // Deterministic LFSR noise (zero randomness / reproducible output).
            let bit = ((lfsr) ^ (lfsr >> 2) ^ (lfsr >> 3) ^ (lfsr >> 5)) & 1;
            lfsr = (lfsr >> 1) | (bit << 15);
            let noise = (lfsr as f32 / 32768.0) - 1.0;
            (0.55 * tone + 0.45 * noise) * env * 0.45
        } else {
            tone * env * 0.55
        };
        let s16 = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        pcm.extend_from_slice(&s16.to_le_bytes());
    }

    encode_wav_pcm16(sr, 1, &pcm)
}

/// Ensure the named SFX WAV exists inside `cache_dir` and return its path.
pub fn ensure_cached_sfx_wav(cache_dir: &Path, id: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(cache_dir)?;
    let safe_id: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let path = cache_dir.join(format!("{safe_id}.wav"));
    if !path.is_file() {
        std::fs::write(&path, synthesize_sfx_wav(&safe_id))
            .with_context(|| format!("failed writing cached SFX {}", path.display()))?;
    }
    Ok(path)
}

fn encode_wav_pcm16(sample_rate: u32, channels: u16, pcm_bytes: &[u8]) -> Vec<u8> {
    let data_len = pcm_bytes.len() as u32;
    let byte_rate = sample_rate * channels as u32 * 2;
    let block_align = channels * 2;
    let mut wav = Vec::with_capacity(44 + pcm_bytes.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm_bytes);
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procedural_sfx_synthesizes_all_12_valid_wavs_and_enforces_budget() {
        for id in ALL_SFX_IDS {
            let wav = synthesize_sfx_wav(id);
            assert!(wav.len() > 44, "SFX {id} produced empty WAV");
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert_eq!(&wav[36..40], b"data");
        }
        assert_eq!(ALL_SFX_IDS.len(), 12);

        // Restraint budget keeps max 1 SFX per beat.
        let dense = vec![
            SfxEvent { at_sec: 1.0, id: "click_crisp".into(), gain_db: -20.0 },
            SfxEvent { at_sec: 1.1, id: "pop_toast".into(), gain_db: -20.0 },
            SfxEvent { at_sec: 2.2, id: "slide_in".into(), gain_db: -20.0 },
        ];
        let trimmed = enforce_sfx_budget(dense, 1.0);
        assert_eq!(trimmed.len(), 2);
        assert_eq!(trimmed[0].id, "click_crisp");
        assert_eq!(trimmed[1].id, "slide_in");

        let auto = auto_sfx_for_primitive("cursor_action_toast", 0.0, 1.0);
        assert_eq!(auto.len(), 2);
        assert_eq!(auto[0].gain_db, -20.0);
    }
}
