use crate::studio::capture::{FocusRect, ShotEntry, ShotManifest, ShotMediaKind, probe_duration_s};
use crate::studio::{
    ImageCredentials, ImageGenOptions, ImageGenProvider, ImageGenRequest, generate_image,
    generate_local_brand_svg_image_with_aspect,
};
use crate::video::archetypes;
use crate::video::audio_mix;
use crate::video::avatar;
use crate::video::critic;
use crate::video::grounding::{self, ProductRelevance};
use crate::video::modes::AudioPolicy;
use crate::video::product_context::{
    BrandPalette, ProductContext, ProductContextInput, ProductMetric,
    build_product_context,
};
use crate::video::sfx;
use crate::video::stock_media;
use crate::video::storyboard::{
    MediaKind, Scene, SceneKind, SceneLayout, Storyboard, VideoMode, VisualType,
    find_shot_for_scene, is_video_ext,
};
use crate::video::local_tts;
use crate::video::tts::{
    CaptionBeat, WordTiming, build_caption_beats, ffprobe_duration_sec, format_srt, format_vtt,
    resolve_voice_clip, word_timings,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

const RENDERER_JS: &str = include_str!("../../assets/studio/renderer/quel_renderer.mjs");
const MASCOT_RIG_JS: &str = include_str!("../../assets/studio/renderer/mascot_rig.mjs");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderStage {
    Storyboard,
    CaptureMedia,
    Voiceover,
    Timeline,
    Capture,
    Encode,
}

impl RenderStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Storyboard => "Ground product & storyboard",
            Self::CaptureMedia => "Resolve captured screens / CLI clips",
            Self::Voiceover => "Synthesize local voiceover & word timings",
            Self::Timeline => "Route visuals, layouts & phrase captions",
            Self::Capture => "Render frames & Playwright overlap QA",
            Self::Encode => "Encode 1080p MP4",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Storyboard => 1,
            Self::CaptureMedia => 2,
            Self::Voiceover => 3,
            Self::Timeline => 4,
            Self::Capture => 5,
            Self::Encode => 6,
        }
    }
}

/// Structured live progress events emitted across the 6 video render stages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderEvent {
    StageStarted {
        stage: usize,
        total: usize,
        label: String,
    },
    StageProgress {
        stage: usize,
        detail: String,
        done: usize,
        total: usize,
    },
    StageCompleted {
        stage: usize,
        summary: String,
        elapsed_ms: u64,
    },
    StageFailed {
        stage: usize,
        error: String,
    },
    ToolStarted {
        name: String,
        detail: String,
    },
    ToolFinished {
        name: String,
        detail: String,
        ok: bool,
        elapsed_ms: u64,
    },
}

/// Optional structured event callback on `RenderOptions`.
pub type RenderEventCallback = std::sync::Arc<dyn Fn(RenderEvent) + Send + Sync>;

/// Silence tail appended to every scene WAV before concatenation so final
/// spoken words (e.g. "with zero swap.") never clip.
pub const SCENE_TAIL_PAD_SEC: f64 = 0.35;

/// Optional progress callback for live status updates during a render.
pub type RenderProgress = std::sync::Arc<dyn Fn(RenderStage, String) + Send + Sync>;

fn emit_progress(progress: &Option<RenderProgress>, stage: RenderStage, detail: impl Into<String>) {
    if let Some(callback) = progress {
        callback(stage, detail.into());
    }
}

fn emit_event(cb: &Option<RenderEventCallback>, event: RenderEvent) {
    if let Some(callback) = cb {
        callback(event);
    }
}

#[derive(Clone, Default)]
pub struct RenderOptions {
    pub project_dir: PathBuf,
    /// Final media output directory. Default: `<project>/.quel/media/videos`.
    pub out_dir: Option<PathBuf>,
    /// Embed an SRT subtitle stream into the MP4 in addition to sidecar files.
    pub embed_subtitles: bool,
    /// Keep the captured per-frame JPEGs after encoding.
    pub keep_frames: bool,
    pub image_credentials: ImageCredentials,
    /// Output mode: marketing | technical | presenter. Overrides storyboard.mode.
    pub mode: Option<VideoMode>,
    /// Optional shots folder override.
    pub shots_dir: Option<PathBuf>,
    /// Optional target URL override for product grounding.
    pub target_url: Option<String>,
    /// Capture FPS for the HTML renderer frames (default: min(board.fps, 30)).
    pub capture_fps: Option<u32>,
    /// Optional structured event callback for live auto-todo & tool-call UI.
    pub on_progress: Option<RenderEventCallback>,
    /// Optional subtle film grain applied via FFmpeg's fast `noise` filter during encode
    /// instead of heavy per-frame CSS/SVG filters inside Chromium.
    pub grain: bool,
    /// Canonical `ModeBlueprint` id (e.g. `concept`, `documentary`, `reels-short`).
    /// Defaults to the blueprint matching `mode` when `None`.
    pub blueprint_id: Option<String>,
    /// Optional Style Kit override (`swiss-mono`, `editorial-cinema`, …).
    pub style_kit: Option<String>,
    /// Optional user mascot image (`.png` / `.svg` / `.jpg` / `.jpeg` / `.webp`).
    pub mascot_path: Option<PathBuf>,
}

impl std::fmt::Debug for RenderOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderOptions")
            .field("project_dir", &self.project_dir)
            .field("out_dir", &self.out_dir)
            .field("embed_subtitles", &self.embed_subtitles)
            .field("keep_frames", &self.keep_frames)
            .field("mode", &self.mode)
            .field("shots_dir", &self.shots_dir)
            .field("target_url", &self.target_url)
            .field("capture_fps", &self.capture_fps)
            .field("on_progress", &self.on_progress.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenePlan {
    pub id: String,
    pub kind: String,
    pub duration_sec: f64,
    pub voice_clip: String,
    pub media_source: String,
    pub media_path: Option<String>,
    pub media_is_video: bool,
    pub visual_type: String,
    pub layout: String,
    pub product_grounded: bool,
    pub focus_rects: usize,
    pub beats: usize,
    pub captions: Vec<CaptionBeat>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct QaFailure {
    #[serde(default)]
    pub check: String,
    #[serde(default)]
    pub scene: Option<String>,
    pub message: String,
    #[serde(default)]
    pub time: f64,
    #[serde(default)]
    pub bbox_px: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct QaReport {
    #[serde(default)]
    pub passed: bool,
    #[serde(default)]
    pub failures: Vec<QaFailure>,
    #[serde(default)]
    pub checks_run: Vec<String>,
    #[serde(default)]
    pub samples_checked: u32,
    #[serde(default)]
    pub product_relevance_ratio: f64,
    #[serde(default)]
    pub grounded_scenes: usize,
    #[serde(default)]
    pub total_scenes: usize,
    #[serde(default)]
    pub keyframes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderReport {
    pub title: String,
    pub archetype: String,
    pub mode: String,
    pub aspect_ratio: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub capture_fps: u32,
    pub total_duration: f64,
    pub end_card_start: Option<f64>,
    pub output_mp4: String,
    pub poster_png_path: String,
    pub lint_report_path: String,
    pub qa_report_path: String,
    pub timeline_path: String,
    pub product_context_path: String,
    pub brand_kit_path: String,
    pub srt_path: String,
    pub vtt_path: String,
    pub full_audio_path: String,
    pub frames_captured: usize,
    pub work_dir: String,
    pub keyframes_dir: String,
    pub product_relevance_ratio: f64,
    pub scenes: Vec<ScenePlan>,
    pub lint: crate::video::linter::LintReport,
    pub warnings: Vec<String>,
}

// ---------- Timeline JSON passed to the HTML/Playwright renderer ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrandFonts {
    pub display: String,
    pub body: String,
    pub mono: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrandKit {
    pub brand_name: String,
    pub palette: BrandPalette,
    pub fonts: BrandFonts,
    pub negative_cliches: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimedWord {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimedCaption {
    pub text: String,
    pub start: f64,
    pub end: f64,
    pub words: Vec<TimedWord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderMedia {
    /// "image" | "video_frames"
    pub kind: String,
    #[serde(default)]
    pub image_path: Option<String>,
    #[serde(default)]
    pub video_frames: Vec<String>,
    #[serde(default)]
    pub frame_fps: u32,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub is_presenter: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderScene {
    pub id: String,
    pub kind: String,
    pub layout: String,
    pub visual_type: String,
    pub start: f64,
    pub end: f64,
    pub duration: f64,
    pub eyebrow: String,
    pub headline: String,
    pub body: Option<String>,
    pub points: Vec<String>,
    pub annotations: Vec<String>,
    pub cta: Option<String>,
    pub under_development: bool,
    #[serde(default)]
    pub status_badge: Option<String>,
    pub media: Option<RenderMedia>,
    pub presenter_media: Option<RenderMedia>,
    pub focus_rects: Vec<FocusRect>,
    pub captions: Vec<TimedCaption>,
    pub metrics: Vec<ProductMetric>,
    pub features: Vec<String>,
    /// Optional chart variant hint (e.g. `horizontal_bars`).
    #[serde(default)]
    pub chart_variant: Option<String>,
    #[serde(default)]
    pub boundary_rows: Vec<crate::video::storyboard::BoundaryRow>,
    #[serde(default)]
    pub code_snippet: Option<String>,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub compare_left: Option<crate::video::storyboard::CompareSide>,
    #[serde(default)]
    pub compare_right: Option<crate::video::storyboard::CompareSide>,
    #[serde(default)]
    pub cards: Vec<crate::video::storyboard::SpotlightCard>,
    #[serde(default)]
    pub callout_pills: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderTimeline {
    pub title: String,
    pub mode: String,
    pub aspect_ratio: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub capture_fps: u32,
    pub total_duration: f64,
    pub brand: BrandKit,
    pub product_context: ProductContext,
    pub product_relevance: ProductRelevance,
    pub shots_dir: String,
    pub product_context_path: String,
    pub scenes: Vec<RenderScene>,
    #[serde(default)]
    pub style_kit: Option<String>,
    #[serde(default)]
    pub caption_mode: Option<String>,
    #[serde(default)]
    pub status_badge: Option<String>,
    #[serde(default)]
    pub mascot_path: Option<String>,
}

fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut prev = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev = false;
        } else if !prev && !out.is_empty() {
            out.push('-');
            prev = true;
        }
    }
    let s = out.trim_matches('-');
    if s.is_empty() { "video".to_string() } else { s.chars().take(48).collect() }
}

fn run_cmd(cmd: &mut Command, label: &str) -> Result<()> {
    let output = cmd
        .output()
        .with_context(|| format!("failed to launch {label} (is ffmpeg installed?)"))?;
    if !output.status.success() {
        bail!(
            "{label} failed (exit {:?}):\n{}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

fn scene_kind_label(kind: SceneKind) -> &'static str {
    match kind {
        SceneKind::Beat => "beat",
        SceneKind::Hook => "hook",
        SceneKind::Chapter => "chapter",
        SceneKind::EndCard => "end_card",
    }
}

fn board_palette(board: &Storyboard, archetype: &crate::video::archetypes::ArchetypeSpec) -> BrandPalette {
    let mut p = BrandPalette {
        background: archetype.palette.background.clone(),
        surface: archetype.palette.surface.clone(),
        primary: archetype.palette.primary.clone(),
        muted: archetype.palette.muted.clone(),
        accent: archetype.palette.accent.clone(),
        accent_secondary: archetype.palette.accent_secondary.clone(),
        caption_bg: "rgba(10,11,14,0.72)".into(),
        caption_fg: "#FFFFFF".into(),
    };
    if let Some(ov) = &board.palette {
        if let Some(v) = &ov.background { p.background = v.clone(); }
        if let Some(v) = &ov.surface { p.surface = v.clone(); }
        if let Some(v) = &ov.primary { p.primary = v.clone(); }
        if let Some(v) = &ov.muted { p.muted = v.clone(); }
        if let Some(v) = &ov.accent { p.accent = v.clone(); }
        if let Some(v) = &ov.accent_secondary { p.accent_secondary = v.clone(); }
    }
    p
}

/// Extract a clip into numbered JPEG frames for the HTML renderer.
fn extract_video_frames(path: &Path, out_dir: &Path, fps: u32) -> Result<Vec<String>> {
    if out_dir.exists() {
        let _ = std::fs::remove_dir_all(out_dir);
    }
    std::fs::create_dir_all(out_dir)?;
    let pattern = out_dir.join("frame-%05d.jpg");
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-vf", &format!("fps={fps}"), "-an", "-q:v", "2"])
        .arg(&pattern);
    run_cmd(&mut cmd, "ffmpeg (extract clip frames)")?;
    let mut frames: Vec<PathBuf> = std::fs::read_dir(out_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("frame-") && n.ends_with(".jpg"))
        })
        .collect();
    frames.sort();
    if frames.is_empty() {
        bail!("ffmpeg extracted no frames from clip {}", path.display());
    }
    Ok(frames
        .into_iter()
        .map(|p| {
            std::fs::canonicalize(&p)
                .unwrap_or(p)
                .display()
                .to_string()
        })
        .collect())
}

fn find_manifest_entry<'a>(manifest: &'a ShotManifest, scene: &Scene) -> Option<&'a ShotEntry> {
    if let Some(id) = scene.shot_id.as_deref() {
        if let Some(e) = manifest.find(id) {
            return Some(e);
        }
    }
    manifest
        .shots
        .iter()
        .find(|s| s.id == scene.id)
        .or_else(|| {
            manifest.shots.iter().find(|s| {
                s.id.starts_with(&format!("{}-", scene.id))
                    || s.id.starts_with(&format!("{}_", scene.id))
                    || scene.id.starts_with(&format!("{}-", s.id))
            })
        })
}

async fn resolve_non_prompt_media(
    scene: &Scene,
    manifest: &ShotManifest,
    storyboard_base: &Path,
    shots_dir: &Path,
    work_dir: &Path,
) -> Result<(Option<PathBuf>, bool, String)> {
    if scene.kind == SceneKind::EndCard {
        return Ok((None, false, "none (end card)".into()));
    }
    let spec = scene.media.clone().unwrap_or_default();
    match spec.kind {
        MediaKind::ImagePrompt => Ok((None, false, "image_prompt (deferred)".into())),
        MediaKind::File | MediaKind::Clip => {
            let raw = spec
                .path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("media.kind=file/clip needs media.path")?;
            let p = PathBuf::from(raw);
            let resolved = if p.is_absolute() { p } else { storyboard_base.join(&p) };
            if !resolved.is_file() {
                let alt = shots_dir.join(Path::new(raw).file_name().unwrap_or_default());
                if alt.is_file() {
                    let is_vid = spec.kind == MediaKind::Clip || is_video_ext(&alt);
                    return Ok((Some(alt), is_vid, "shots-drop".into()));
                }
                bail!(
                    "scene `{}` media file not found: {} (also checked {})",
                    scene.id,
                    resolved.display(),
                    shots_dir.display()
                );
            }
            let is_vid = spec.kind == MediaKind::Clip || is_video_ext(&resolved);
            let source = if resolved.starts_with(shots_dir) { "shots-drop" } else { "file" };
            Ok((Some(resolved), is_vid, source.into()))
        }
        MediaKind::LocalSvg => {
            let prompt = spec
                .prompt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&scene.headline);
            let assets_dir = work_dir.join("assets");
            let res = generate_local_brand_svg_image_with_aspect(
                prompt,
                &assets_dir,
                Some("16:9"),
            )?;
            Ok((Some(res.path), false, "local-svg".into()))
        }
        MediaKind::Auto => {
            // 1. Captured shots manifest entry (clip or screenshot).
            if let Some(entry) = find_manifest_entry(manifest, scene) {
                let p = PathBuf::from(&entry.path);
                let resolved = if p.is_absolute() { p } else { shots_dir.join(p) };
                if resolved.is_file() {
                    let is_vid = entry.media_kind == ShotMediaKind::Video || is_video_ext(&resolved);
                    return Ok((Some(resolved), is_vid, "shots-manifest".into()));
                }
            }
            // 2. Dropped file in shots/ matching the scene id.
            if let Some(found) = find_shot_for_scene(shots_dir, &scene.id) {
                let is_vid = is_video_ext(&found);
                return Ok((Some(found), is_vid, "shots-drop".into()));
            }
            // 3. No stock/SVG fallback: visual routing will use a grounded
            //    live mockup, product diagram, or metric chart.
            Ok((None, false, "none (grounded visual)".into()))
        }
    }
}

async fn generate_editorial_image(
    scene: &Scene,
    brand_name: &str,
    palette_hex: &[&str],
    board_aspect: &str,
    work_dir: &Path,
    creds: &ImageCredentials,
) -> Result<PathBuf> {
    let spec = scene.media.clone().unwrap_or_default();
    let provider_key = spec
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("gemini_nano_banana_3");
    let provider = ImageGenProvider::from_str_loose(provider_key)
        .with_context(|| format!("unknown image provider `{provider_key}`"))?;
    if !provider.is_remote() {
        bail!("editorial_art needs an AI image provider (e.g. gemini_nano_banana_3, openai_gpt_image)");
    }
    let raw_prompt = spec
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&scene.headline);
    let prompt = grounding::screen_editorial_prompt(raw_prompt, brand_name, palette_hex)?;
    // Request 16:10 for wide containers, 4:3 otherwise so slots cover cleanly.
    let request_aspect = if board_aspect == "9:16" {
        "4:3"
    } else {
        "16:10"
    };
    let req = ImageGenRequest {
        prompt,
        out_dir: work_dir.join("assets").join("editorial"),
        width: 0,
        height: 0,
        options: ImageGenOptions {
            aspect_ratio: Some(request_aspect.to_string()),
            ..Default::default()
        },
    };
    let res = generate_image(provider, &req, creds).await?;
    Ok(res.path)
}

fn norm_caption_token(tok: &str) -> String {
    tok.trim_matches(|c: char| !(c.is_alphanumeric() || c == '_'))
        .to_ascii_lowercase()
}

/// Build karaoke word timings for one caption beat. When a measured
/// alignment sidecar exists (local TTS), words are matched against the real
/// synthesized audio timeline; otherwise falls back to proportional timing.
fn caption_words(
    beat_text: &str,
    beat_start: f64,
    beat_end: f64,
    alignment: &[WordTiming],
    cursor: &mut usize,
) -> Vec<TimedWord> {
    let fallback = || {
        word_timings(beat_text, beat_start, beat_end)
            .into_iter()
            .map(|w| TimedWord {
                text: w.text,
                start: w.start,
                end: w.end,
            })
            .collect::<Vec<_>>()
    };
    if alignment.is_empty() {
        return fallback();
    }
    let tokens: Vec<&str> = beat_text.split_whitespace().collect();
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut matched: Vec<Option<(f64, f64)>> = vec![None; tokens.len()];
    let mut idx = *cursor;
    let mut hits = 0usize;
    'outer: for (ti, tok) in tokens.iter().enumerate() {
        let want = norm_caption_token(tok);
        if want.is_empty() {
            continue;
        }
        let limit = (idx + 60).min(alignment.len());
        let mut j = idx;
        while j < limit {
            if norm_caption_token(&alignment[j].text) == want {
                matched[ti] = Some((alignment[j].start, alignment[j].end));
                idx = j + 1;
                hits += 1;
                continue 'outer;
            }
            j += 1;
        }
        // Token not found ahead; keep scanning window but don't advance cursor.
    }
    *cursor = idx;
    if hits * 2 < tokens.len() {
        return fallback();
    }
    // Fill unmatched tokens by interpolating between neighbouring matches,
    // clamped inside the beat window.
    let mut out: Vec<TimedWord> = Vec::with_capacity(tokens.len());
    let mut last_end = beat_start;
    for (ti, tok) in tokens.iter().enumerate() {
        if let Some((s, e)) = matched[ti] {
            let ws = s.max(beat_start);
            let we = e.max(ws + 0.01).min(beat_end.max(ws + 0.02));
            last_end = we;
            out.push(TimedWord {
                text: tok.to_string(),
                start: ws,
                end: we,
            });
        } else {
            // Proportional slot inside the remaining beat space.
            let span = (beat_end - last_end).max(0.05);
            let per = span / (tokens.len() - ti).max(1) as f64;
            out.push(TimedWord {
                text: tok.to_string(),
                start: last_end,
                end: (last_end + per).min(beat_end),
            });
            last_end += per;
        }
    }
    out
}

fn build_scene_wavs(
    voice_paths: &[PathBuf],
    durations: &[f64],
    audio_dir: &Path,
) -> Result<Vec<PathBuf>> {
    let mut scene_wavs = Vec::new();
    for (idx, (voice, dur)) in voice_paths.iter().zip(durations.iter()).enumerate() {
        let wav = audio_dir.join(format!("scene-{idx:02}.wav"));
        // Pad every scene clip with at least SCENE_TAIL_PAD_SEC trailing silence
        // before trimming to the scene duration so final words never clip.
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
            .arg(voice)
            .arg("-af")
            .arg(format!(
                "apad=pad_dur={SCENE_TAIL_PAD_SEC:.3},apad=whole_dur={dur:.6},atrim=0:{dur:.6}"
            ))
            .args(["-t", &format!("{dur:.6}"), "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le"])
            .arg(&wav);
        run_cmd(&mut cmd, "ffmpeg (voice clip → wav)")?;
        scene_wavs.push(wav);
    }
    Ok(scene_wavs)
}

fn concat_voiceover(scene_wavs: &[PathBuf], out: &Path) -> Result<()> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-hide_banner", "-loglevel", "error"]);
    for wav in scene_wavs {
        cmd.arg("-i").arg(wav);
    }
    if scene_wavs.len() == 1 {
        cmd.args(["-c:a", "pcm_s16le"]).arg(out);
    } else {
        let mut filters = String::new();
        for i in 0..scene_wavs.len() {
            filters.push_str(&format!("[{i}:a]"));
        }
        filters.push_str(&format!("concat=n={}:v=0:a=1[out]", scene_wavs.len()));
        cmd.args(["-filter_complex", &filters, "-map", "[out]", "-c:a", "pcm_s16le"])
            .arg(out);
    }
    run_cmd(&mut cmd, "ffmpeg (concat voiceover)")
}

/// Deterministic SHA-256 fingerprint of a storyboard + mode used to scope
/// resume checkpoints strictly to the exact same prompt/project content.
/// Two different prompts (e.g. Warden vs ReposSpine) never share a checkpoint.
pub fn storyboard_fingerprint(board: &Storyboard, mode: VideoMode) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(mode.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(board.title.as_bytes());
    hasher.update(b"\0");
    hasher.update(board.aspect_ratio.as_bytes());
    hasher.update(b"\0");
    hasher.update(board.brand.as_deref().unwrap_or("").as_bytes());
    hasher.update(b"\0");
    hasher.update(board.target_url.as_deref().unwrap_or("").as_bytes());
    for scene in &board.scenes {
        hasher.update(b"\n");
        hasher.update(scene.id.as_bytes());
        hasher.update(b"|");
        hasher.update(scene.headline.as_bytes());
        hasher.update(b"|");
        hasher.update(scene.voiceover.as_deref().unwrap_or("").as_bytes());
        hasher.update(b"|");
        if let Some(m) = &scene.media {
            hasher.update(m.path.as_deref().unwrap_or("").as_bytes());
        }
    }
    format!("{:x}", hasher.finalize())
}

fn find_node() -> Result<String> {
    if crate::runtime::find_in_path("node").is_none() {
        bail!(
            "Node.js is required for the Quel Studio HTML renderer + Playwright QA linter. Install Node or add it to PATH."
        );
    }
    Ok("node".to_string())
}

/// Scan captured terminal transcript text for a scene (shot summary and any
/// sibling `.txt`/`.log`/`.cast` transcript files) for unhandled crashes, host
/// path leaks, or secret prefixes.
fn scan_scene_terminal_transcript(
    scene: &Scene,
    shot_entry: Option<&ShotEntry>,
    shots_dir: &Path,
) -> Vec<critic::CriticIssue> {
    let mut chunks = Vec::new();
    if let Some(entry) = shot_entry
        && entry.target_type == crate::studio::capture::CaptureTargetType::Terminal
    {
        if !entry.summary.trim().is_empty() {
            chunks.push(entry.summary.clone());
        }
        let media_path = PathBuf::from(&entry.path);
        let abs = if media_path.is_absolute() {
            media_path
        } else {
            shots_dir.join(media_path)
        };
        for ext in ["txt", "log", "cast"] {
            let sidecar = abs.with_extension(ext);
            if sidecar.is_file()
                && let Ok(raw) = std::fs::read_to_string(&sidecar)
            {
                chunks.push(raw);
            }
        }
    }
    for ext in ["txt", "log", "cast"] {
        let sidecar = shots_dir.join(format!("{}.{ext}", scene.id));
        if sidecar.is_file()
            && let Ok(raw) = std::fs::read_to_string(&sidecar)
        {
            chunks.push(raw);
        }
    }
    if chunks.is_empty() {
        return Vec::new();
    }
    critic::scan_terminal_capture(&chunks.join("\n"), &scene.id, scene.expect_error)
}

/// Convert Playwright QA failures into `CriticIssue`s, draw red-box overlays for
/// any scene whose issues carry `bbox_px` and have a keyframe PNG, and write
/// `<out_dir>/critic_report.json`.
fn finalize_critic_report(
    mut issues: Vec<critic::CriticIssue>,
    qa_report: Option<&QaReport>,
    scene_ids: &[String],
    keyframes_dir: &Path,
    out_dir: &Path,
) -> Result<critic::CriticReport> {
    if let Some(qa) = qa_report {
        for f in &qa.failures {
            issues.push(critic::CriticIssue {
                scene_id: f.scene.clone().unwrap_or_else(|| "global".into()),
                source: "tier1".into(),
                severity: critic::CriticSeverity::Blocker,
                code: if f.check.is_empty() {
                    "qa_failure".into()
                } else {
                    f.check.clone()
                },
                message: f.message.clone(),
                bbox_px: f.bbox_px,
                bbox_pct: None,
                fix_action: critic::CriticFixAction::None,
            });
        }
    }

    let mut overlay_paths = Vec::new();
    let overlay_dir = out_dir.join("critic_overlays");
    for (idx, scene_id) in scene_ids.iter().enumerate() {
        let scene_issues: Vec<critic::CriticIssue> = issues
            .iter()
            .filter(|i| &i.scene_id == scene_id && i.bbox_px.is_some())
            .cloned()
            .collect();
        if scene_issues.is_empty() {
            continue;
        }
        let keyframe = qa_report
            .and_then(|qa| qa.keyframes.get(idx).map(PathBuf::from))
            .unwrap_or_else(|| keyframes_dir.join(format!("scene-{:02}.png", idx + 1)));
        if keyframe.is_file() {
            let out_png = overlay_dir.join(format!("scene-{:02}-{}.png", idx + 1, slugify(scene_id)));
            if let Ok(saved) = critic::draw_red_box_overlay(&keyframe, &scene_issues, &out_png) {
                overlay_paths.push(saved);
            }
        }
    }

    let report = critic::CriticReport::from_issues(issues, overlay_paths, None, 0);
    std::fs::create_dir_all(out_dir)?;
    report.save_json(&out_dir.join("critic_report.json"))?;
    Ok(report)
}

/// Resolve optional stock media credits strictly when `stock_media_allowed_for_mode`
/// returns true (`concept` and `documentary`). Fails closed on restricted licenses
/// or non-HTTPS URLs, and writes `<out_dir>/credits.json`.
fn resolve_and_write_stock_credits(
    mode_id: &str,
    scenes: &[Scene],
    out_dir: &Path,
) -> Result<Option<PathBuf>> {
    if !stock_media::stock_media_allowed_for_mode(mode_id) {
        return Ok(None);
    }
    let cache_dir = out_dir.join("stock_cache");
    std::fs::create_dir_all(&cache_dir)?;
    let mut credits = stock_media::StockCreditsFile::default();
    let now = std::time::SystemTime::now();
    let pixabay_key = std::env::var("PIXABAY_API_KEY").ok();
    for scene in scenes {
        let Some(spec) = scene.media.as_ref() else {
            continue;
        };
        let Some(query) = spec.prompt.as_deref().map(str::trim).filter(|q| !q.is_empty()) else {
            continue;
        };
        let cache_file = cache_dir.join(format!("{}.json", slugify(query)));
        let _fresh = stock_media::is_cache_fresh(&cache_file, now, stock_media::STOCK_CACHE_TTL);
        let search_url = stock_media::build_pixabay_photo_url(query, pixabay_key.as_deref())
            .unwrap_or_else(|| stock_media::build_openverse_search_url(query, 5));
        let _fallback_url = stock_media::build_wikimedia_search_url(query, 5);
        if stock_media::is_safe_stock_url(&search_url)
            && stock_media::is_verified_free_license("cc0")
            && let Some(local_path) = spec.path.as_deref()
        {
            let _ = credits.push_verified(stock_media::StockCredit {
                asset_id: scene.id.clone(),
                source: if pixabay_key.is_some() {
                    "pixabay".into()
                } else {
                    "openverse".into()
                },
                title: scene.headline.clone(),
                author: "CC0/PD".into(),
                license: "cc0".into(),
                source_url: search_url,
                local_path: local_path.to_string(),
            });
        }
    }
    let credits_path = out_dir.join("credits.json");
    credits.save_json(&credits_path)?;
    Ok(Some(credits_path))
}

/// End-to-end 3-mode video render:
/// product_context.json → visual routing + relevance gate → timeline.json →
/// audio-first captions (phrase-aware + word timing) → HTML renderer with
/// Playwright DOM QA → keyframes → FFmpeg final MP4.
pub async fn render_storyboard(
    storyboard_path: &Path,
    options: RenderOptions,
) -> Result<RenderReport> {
    render_storyboard_with_progress(storyboard_path, options, None).await
}

/// Render a storyboard and report coarse phase changes (storyboard, voiceover,
/// timeline, capture, encode) through `progress`. Also holds a cross-process
/// lock so only one video render can run in a project at a time.
pub async fn render_storyboard_with_progress(
    storyboard_path: &Path,
    options: RenderOptions,
    progress: Option<RenderProgress>,
) -> Result<RenderReport> {
    let board = Storyboard::load(storyboard_path)?;
    let meta_violations = crate::video::storyboard::check_meta_prompt_narration(&board);
    if !meta_violations.is_empty() {
        bail!(
            "Meta-prompt guard rejected storyboard narration:\n  - {}",
            meta_violations.join("\n  - ")
        );
    }
    let archetype = archetypes::load(&board.archetype)?;
    let layout = archetype.aspect(&board.aspect_ratio)?.clone();
    let mode = options.mode.or(board.mode).unwrap_or(VideoMode::Marketing);
    let blueprint_id = options
        .blueprint_id
        .clone()
        .unwrap_or_else(|| crate::video::modes::blueprint_id_for_mode(mode).to_string());
    let capture_fps = options
        .capture_fps
        .unwrap_or_else(|| board.fps.max(12).min(30))
        .clamp(10, 60);
    let storyboard_base = Storyboard::base_dir(storyboard_path);
    let project_dir = if options.project_dir.as_os_str().is_empty() {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    } else {
        options.project_dir.clone()
    };
    // Canonicalize so Node (launched with `current_dir = work_dir`) and FFmpeg
    // receive absolute paths and never double-prefix relative work directories.
    let project_dir = std::fs::canonicalize(&project_dir).unwrap_or(project_dir);

    // One render at a time per project, across all Quel windows and CLI runs.
    let lock_dir = project_dir.join(".quel/media/video_work");
    std::fs::create_dir_all(&lock_dir)?;
    let lock_path = lock_dir.join(".render.lock");
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("failed to open render lock {}", lock_path.display()))?;
    if lock_file.try_lock().is_err() {
        bail!("Another video render is already running. Wait for it to finish, then try again.");
    }
    let _render_lock = lock_file;

    let on_event = options.on_progress.clone();
    let s1_start = std::time::Instant::now();
    emit_progress(&progress, RenderStage::Storyboard, "Ground product & storyboard");
    emit_event(
        &on_event,
        RenderEvent::StageStarted {
            stage: 1,
            total: 6,
            label: RenderStage::Storyboard.label().into(),
        },
    );
    let shots_dir = options
        .shots_dir
        .clone()
        .unwrap_or_else(|| board.shots_dir(&storyboard_base, &project_dir));

    let slug = slugify(&board.title);
    let fingerprint = storyboard_fingerprint(&board, mode);
    let short_hash = &fingerprint[..12];
    let work_dir = project_dir
        .join(".quel/media/video_work")
        .join(format!("{slug}-{short_hash}"));
    let assets_dir = work_dir.join("assets");
    let audio_dir = work_dir.join("audio");
    std::fs::create_dir_all(&assets_dir)?;
    std::fs::create_dir_all(&audio_dir)?;
    let work_dir = std::fs::canonicalize(&work_dir).unwrap_or(work_dir);
    let checkpoint_path = work_dir.join("checkpoint.json");
    let resume_matching = std::fs::read_to_string(&checkpoint_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|v| v.get("fingerprint")?.as_str().map(str::to_string))
        .is_some_and(|saved| saved == fingerprint);
    std::fs::write(
        &checkpoint_path,
        serde_json::json!({
            "fingerprint": fingerprint,
            "title": board.title,
            "mode": mode.as_str(),
        })
        .to_string(),
    )
    .with_context(|| format!("failed writing checkpoint {}", checkpoint_path.display()))?;

    let palette = board_palette(&board, &archetype);
    let palette_hex = [
        palette.accent.as_str(),
        palette.accent_secondary.as_str(),
        palette.primary.as_str(),
        palette.background.as_str(),
    ];

    // ---- Product grounding layer (before any scene/image generation) ----
    let mut extra_metrics: Vec<ProductMetric> = Vec::new();
    for scene in &board.scenes {
        for m in &scene.metrics {
            extra_metrics.push(ProductMetric {
                label: m.label.clone(),
                value: m.value.clone(),
                numeric: m.numeric,
                source: Some("storyboard".into()),
            });
        }
    }
    let target_url = options.target_url.clone().or(board.target_url.clone());
    let product_ctx = build_product_context(&ProductContextInput {
        project_dir: project_dir.clone(),
        shots_dir: shots_dir.clone(),
        brand_override: board.brand.clone(),
        target_url,
        palette: Some(palette.clone()),
        extra_metrics,
    })?;
    let media_root = project_dir.join(".quel/media");
    std::fs::create_dir_all(&media_root)?;
    let product_context_path = media_root.join("product_context.json");
    product_ctx.write(&product_context_path)?;
    product_ctx.write(&work_dir.join("product_context.json"))?;
    let brand_kit = BrandKit {
        brand_name: product_ctx.brand_name.clone(),
        palette: palette.clone(),
        fonts: BrandFonts {
            display: archetype.typography.display.clone(),
            body: archetype.typography.body.clone(),
            mono: archetype.typography.mono.clone(),
        },
        negative_cliches: grounding::BANNED_STOCK_TROPES
            .iter()
            .map(|s| s.to_string())
            .collect(),
    };
    let brand_kit_path = media_root.join("brand_kit.json");
    std::fs::write(&brand_kit_path, serde_json::to_string_pretty(&brand_kit)?)?;
    std::fs::write(
        work_dir.join("brand_kit.json"),
        serde_json::to_string_pretty(&brand_kit)?,
    )?;

    let manifest = ShotManifest::load(&shots_dir);
    emit_event(
        &on_event,
        RenderEvent::StageCompleted {
            stage: 1,
            summary: format!("{} · {} scenes", product_ctx.brand_name, board.scenes.len()),
            elapsed_ms: s1_start.elapsed().as_millis() as u64,
        },
    );

    // ---- Stage 2: capture/resolve media; Stage 3: voiceover + word timings ----
    let s2_start = std::time::Instant::now();
    emit_progress(&progress, RenderStage::CaptureMedia, "Capture screens / CLI clips");
    emit_event(
        &on_event,
        RenderEvent::StageStarted {
            stage: 2,
            total: 6,
            label: RenderStage::CaptureMedia.label().into(),
        },
    );
    struct ResolvedScene {
        media_path: Option<PathBuf>,
        media_is_video: bool,
        media_is_image_prompt: bool,
        media_source: String,
        voice_path: PathBuf,
        raw_duration: f64,
        focus_rects: Vec<FocusRect>,
        alignment: Vec<WordTiming>,
    }
    let mut resolved: Vec<ResolvedScene> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut critic_issues: Vec<critic::CriticIssue> = Vec::new();
    let mut captured_count = 0usize;
    let mut resolved_media_list = Vec::with_capacity(board.scenes.len());
    for (scene_idx, scene) in board.scenes.iter().enumerate() {
        let t_media = std::time::Instant::now();
        let (media_path, media_is_video, media_source) =
            resolve_non_prompt_media(scene, &manifest, &storyboard_base, &shots_dir, &work_dir)
                .await?;
        let shot_entry = find_manifest_entry(&manifest, scene);
        critic_issues.extend(scan_scene_terminal_transcript(scene, shot_entry, &shots_dir));
        if media_path.is_some() {
            captured_count += 1;
        }
        emit_event(
            &on_event,
            RenderEvent::StageProgress {
                stage: 2,
                detail: format!("{}/{} · {}", scene_idx + 1, board.scenes.len(), scene.id),
                done: scene_idx + 1,
                total: board.scenes.len(),
            },
        );
        emit_event(
            &on_event,
            RenderEvent::ToolFinished {
                name: "media".into(),
                detail: format!("{} → {media_source}", scene.id),
                ok: true,
                elapsed_ms: t_media.elapsed().as_millis() as u64,
            },
        );
        resolved_media_list.push((media_path, media_is_video, media_source));
    }
    let total_scenes_n = board.scenes.len();
    let grounded_n = total_scenes_n.saturating_sub(captured_count);
    let stage2_summary = if captured_count == 0 {
        format!("0 pre-captured · {grounded_n} grounded visuals")
    } else if grounded_n == 0 {
        format!("{captured_count}/{total_scenes_n} pre-captured clips/shots")
    } else {
        format!("{captured_count}/{total_scenes_n} pre-captured · {grounded_n} grounded")
    };
    emit_event(
        &on_event,
        RenderEvent::StageCompleted {
            stage: 2,
            summary: stage2_summary,
            elapsed_ms: s2_start.elapsed().as_millis() as u64,
        },
    );

    // Pre-encode critic gate for terminal capture crashes, host-path leaks, and secret prefixes.
    let early_out_dir = options
        .out_dir
        .clone()
        .unwrap_or_else(|| project_dir.join(".quel/media/videos"));
    if critic_issues
        .iter()
        .any(|i| i.severity == critic::CriticSeverity::Blocker)
    {
        let scene_ids: Vec<String> = board.scenes.iter().map(|s| s.id.clone()).collect();
        let report = finalize_critic_report(
            critic_issues,
            None,
            &scene_ids,
            &work_dir.join("keyframes"),
            &early_out_dir,
        )?;
        let summary = report
            .issues
            .iter()
            .take(8)
            .map(|i| format!("[{}] {}: {}", i.code, i.scene_id, i.message))
            .collect::<Vec<_>>()
            .join("\n  ");
        bail!(
            "Critic held render ({:?}) on terminal capture issues. See {}.\n  {}",
            report.verdict,
            early_out_dir.join("critic_report.json").display(),
            summary
        );
    }

    let s3_start = std::time::Instant::now();
    emit_event(
        &on_event,
        RenderEvent::StageStarted {
            stage: 3,
            total: 6,
            label: RenderStage::Voiceover.label().into(),
        },
    );
    for (scene_idx, scene) in board.scenes.iter().enumerate() {
        emit_progress(
            &progress,
            RenderStage::Voiceover,
            format!("Local voiceover ({}/{})", scene_idx + 1, board.scenes.len()),
        );
        emit_event(
            &on_event,
            RenderEvent::StageProgress {
                stage: 3,
                detail: format!("{}/{} · {}", scene_idx + 1, board.scenes.len(), scene.id),
                done: scene_idx + 1,
                total: board.scenes.len(),
            },
        );
        emit_event(
            &on_event,
            RenderEvent::ToolStarted {
                name: "local_tts".into(),
                detail: format!("scene {}", scene.id),
            },
        );
        let t_tts = std::time::Instant::now();
        let (media_path, media_is_video, media_source) = resolved_media_list[scene_idx].clone();
        let media_is_image_prompt = scene
            .media
            .as_ref()
            .map(|m| m.kind == MediaKind::ImagePrompt)
            .unwrap_or(false);
        let cached_wav = audio_dir.join(format!("{}-local.wav", scene.id));
        let (voice_path, resumed) = if resume_matching
            && cached_wav.is_file()
            && ffprobe_duration_sec(&cached_wav).is_ok_and(|d| d > 0.1)
        {
            (cached_wav, true)
        } else {
            let p = match resolve_voice_clip(
                scene,
                &board.tts,
                &storyboard_base,
                &shots_dir,
                &audio_dir,
            )
            .await
            {
                Ok(p) => p,
                Err(err) => {
                    let elapsed_ms = t_tts.elapsed().as_millis() as u64;
                    emit_event(
                        &on_event,
                        RenderEvent::ToolFinished {
                            name: "local_tts".into(),
                            detail: format!("{err:#}"),
                            ok: false,
                            elapsed_ms,
                        },
                    );
                    emit_event(
                        &on_event,
                        RenderEvent::StageFailed {
                            stage: 3,
                            error: format!("{err:#}"),
                        },
                    );
                    return Err(err);
                }
            };
            (p, false)
        };
        let raw_duration = ffprobe_duration_sec(&voice_path)?;
        emit_event(
            &on_event,
            RenderEvent::ToolFinished {
                name: "local_tts".into(),
                detail: if resumed {
                    format!("{} ({raw_duration:.1}s · resumed)", scene.id)
                } else {
                    format!("{} ({raw_duration:.1}s)", scene.id)
                },
                ok: true,
                elapsed_ms: t_tts.elapsed().as_millis() as u64,
            },
        );
        let alignment = local_tts::load_alignment(&voice_path).unwrap_or_default();
        let focus_rects = find_manifest_entry(&manifest, scene)
            .map(|e| e.focus_rects.clone())
            .unwrap_or_default();
        resolved.push(ResolvedScene {
            media_path,
            media_is_video,
            media_is_image_prompt,
            media_source,
            voice_path,
            raw_duration,
            focus_rects,
            alignment,
        });
    }
    emit_event(
        &on_event,
        RenderEvent::StageCompleted {
            stage: 3,
            summary: format!("{} clips synthesized", resolved.len()),
            elapsed_ms: s3_start.elapsed().as_millis() as u64,
        },
    );

    // ---- Natural pacing floors & audio-first scene duration ----
    // Never hard-cut any scene before its Kokoro TTS WAV finishes playing + tail pad.
    let raw_durations: Vec<f64> = resolved
        .iter()
        .zip(board.scenes.iter())
        .enumerate()
        .map(|(idx, (r, s))| scene_pacing_duration(idx, s.kind, s.visual_type, r.raw_duration, s.duration_sec))
        .collect();
    let (mut durations, pacing_warnings) =
        grounding::fit_scene_durations(&board.scenes, &raw_durations, mode);
    // Guarantee fit_scene_durations never trims below audio + tail pad floor.
    for (d, floor) in durations.iter_mut().zip(raw_durations.iter()) {
        if *d < *floor {
            *d = *floor;
        }
    }
    warnings.extend(pacing_warnings);

    // ---- Visual routing + Product Relevance Gate ----
    let mut scenes_for_gate: Vec<Scene> = board.scenes.clone();
    let mut visuals: Vec<VisualType> = Vec::new();
    let mut editorial_used = 0usize;
    for (idx, scene) in scenes_for_gate.iter().enumerate() {
        let r = &resolved[idx];
        let mut v = grounding::route_visual_type(
            scene,
            mode,
            idx,
            &product_ctx,
            &manifest,
            r.media_path.as_deref(),
            r.media_is_video,
            r.media_is_image_prompt,
            editorial_used,
        );
        // Sanitize impossible captured visuals.
        if v == VisualType::CapturedVideoZoom && !r.media_is_video {
            v = if r.media_path.is_some() {
                VisualType::CapturedUiZoom
            } else {
                VisualType::ProductDiagram
            };
        }
        if v == VisualType::CapturedUiZoom
            && r.media_path.is_none()
            && !r.media_is_image_prompt
        {
            v = VisualType::ProductDiagram;
        }
        if v == VisualType::EditorialArt {
            editorial_used += 1;
        }
        visuals.push(v);
    }
    let relevance = grounding::enforce_product_relevance(&mut scenes_for_gate, &mut visuals, mode)?;

    // Generate editorial art only for scenes that kept `editorial_art`.
    for (idx, scene) in board.scenes.iter().enumerate() {
        if visuals[idx] != VisualType::EditorialArt {
            continue;
        }
        let r = &mut resolved[idx];
        if r.media_is_image_prompt {
            let path = generate_editorial_image(
                scene,
                &product_ctx.brand_name,
                &palette_hex,
                &board.aspect_ratio,
                &work_dir,
                &options.image_credentials,
            )
            .await?;
            r.media_path = Some(path);
            r.media_is_video = false;
            r.media_source = "image:editorial".into();
        } else if r.media_path.is_none() {
            bail!(
                "editorial_art scene `{}` has no image. Add media.prompt + BYOK provider.",
                scene.id
            );
        }
    }

    // ---- Layout rotation (no consecutive duplicates; end card -> kinetic_cta) ----
    let layouts = grounding::assign_layouts(&board.scenes, mode);
    for pair in layouts.windows(2) {
        if pair[0] == pair[1] {
            bail!("layout rotation error: consecutive duplicate layout {:?}", pair[0]);
        }
    }

    let s4_start = std::time::Instant::now();
    emit_progress(&progress, RenderStage::Timeline, "Route visuals, layouts & phrase captions");
    emit_event(
        &on_event,
        RenderEvent::StageStarted {
            stage: 4,
            total: 6,
            label: RenderStage::Timeline.label().into(),
        },
    );

    // ---- Build RenderTimeline scenes ----
    let mut render_scenes: Vec<RenderScene> = Vec::new();
    let mut scene_plans: Vec<ScenePlan> = Vec::new();
    let mut voice_paths: Vec<PathBuf> = Vec::new();
    let mut cursor = 0.0_f64;
    let mut end_card_start: Option<f64> = None;
    for (idx, scene) in board.scenes.iter().enumerate() {
        let r = &resolved[idx];
        let duration = durations[idx];
        let start = cursor;
        let end = cursor + duration;
        if scene.kind == SceneKind::EndCard {
            end_card_start = Some(start);
        }
        let caption_text = scene.render_caption_text();
        let caption_beats = if caption_text.trim().is_empty() {
            Vec::new()
        } else {
            build_caption_beats(
                &caption_text,
                duration,
                &board.aspect_ratio,
                archetype.motion.beat_sec.max.max(2.0),
            )
        };
        let mut align_cursor = 0usize;
        let timed_captions: Vec<TimedCaption> = caption_beats
            .iter()
            .map(|b| TimedCaption {
                text: b.text.clone(),
                start: b.start,
                end: b.end,
                words: caption_words(&b.text, b.start, b.end, &r.alignment, &mut align_cursor),
            })
            .collect();

        // Media frames/images for the HTML renderer.
        let media = if let Some(path) = r.media_path.as_deref() {
            if r.media_is_video || is_video_ext(path) {
                let frame_dir = work_dir
                    .join("assets/clips")
                    .join(format!("{idx:02}-{}", slugify(&scene.id)));
                let frames = extract_video_frames(path, &frame_dir, capture_fps)?;
                Some(RenderMedia {
                    kind: "video_frames".into(),
                    image_path: None,
                    video_frames: frames,
                    frame_fps: capture_fps,
                    width: layout.width,
                    height: layout.height,
                    is_presenter: false,
                })
            } else {
                let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
                Some(RenderMedia {
                    kind: "image".into(),
                    image_path: Some(abs.display().to_string()),
                    video_frames: Vec::new(),
                    frame_fps: 0,
                    width: layout.width,
                    height: layout.height,
                    is_presenter: false,
                })
            }
        } else {
            None
        };

        // Presenter A-roll (webcam/phone clip or BYOK avatar output) in shots/.
        let presenter_media = if mode == VideoMode::Presenter {
            if let Some(p) = avatar::resolve_presenter_media(&shots_dir, scene.presenter_media.as_deref()) {
                if is_video_ext(&p) {
                    let dir = work_dir.join("assets/presenter").join(format!("{idx:02}"));
                    let frames = extract_video_frames(&p, &dir, capture_fps)?;
                    Some(RenderMedia {
                        kind: "video_frames".into(),
                        image_path: None,
                        video_frames: frames,
                        frame_fps: capture_fps,
                        width: layout.width,
                        height: layout.height,
                        is_presenter: true,
                    })
                } else {
                    let abs = std::fs::canonicalize(&p).unwrap_or(p);
                    Some(RenderMedia {
                        kind: "image".into(),
                        image_path: Some(abs.display().to_string()),
                        video_frames: Vec::new(),
                        frame_fps: 0,
                        width: layout.width,
                        height: layout.height,
                        is_presenter: true,
                    })
                }
            } else {
                None
            }
        } else {
            None
        };

        let mut visual = visuals[idx];
        let layout_sel = layouts[idx];
        let eyebrow = scene
            .eyebrow
            .clone()
            .unwrap_or_else(|| format!("{:02} · {}", idx + 1, mode.label().to_uppercase()));
        let feature_cap = if visual == VisualType::ProductDiagram
            && scene
                .chart_variant
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case("collapse"))
        {
            6
        } else {
            5
        };
        let features = grounding::scene_features(scene, &product_ctx, feature_cap);
        let metrics = if visual == VisualType::MetricChart || layout_sel == SceneLayout::MetricSpotlight {
            grounding::scene_metrics(scene, &product_ctx, 4)
        } else if !scene.metrics.is_empty() {
            grounding::scene_metrics(scene, &product_ctx, 3)
        } else {
            Vec::new()
        };
        if visual == VisualType::MetricChart && metrics.is_empty() {
            visual = VisualType::ProductDiagram;
        }
        let under_development = scene.under_development;
        let status_badge = scene
            .status_badge
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| board.status_badge.clone().filter(|s| !s.trim().is_empty()));

        render_scenes.push(RenderScene {
            id: scene.id.clone(),
            kind: scene_kind_label(scene.kind).to_string(),
            layout: layout_sel.as_str().to_string(),
            visual_type: visual.as_str().to_string(),
            start,
            end,
            duration,
            eyebrow: eyebrow.clone(),
            headline: scene.headline.clone(),
            body: scene.body.clone(),
            points: scene.points.clone(),
            annotations: scene.annotations.clone(),
            cta: scene.cta.clone(),
            under_development,
            status_badge,
            media,
            presenter_media,
            focus_rects: r.focus_rects.clone(),
            captions: timed_captions,
            metrics,
            features,
            chart_variant: scene.chart_variant.clone(),
            boundary_rows: scene.boundary_rows.clone(),
            code_snippet: scene.code_snippet.clone(),
            steps: scene.steps.clone(),
            compare_left: scene.compare_left.clone(),
            compare_right: scene.compare_right.clone(),
            cards: scene.cards.clone(),
            callout_pills: scene.callout_pills.clone(),
        });
        scene_plans.push(ScenePlan {
            id: scene.id.clone(),
            kind: scene_kind_label(scene.kind).to_string(),
            duration_sec: duration,
            voice_clip: r.voice_path.display().to_string(),
            media_source: r.media_source.clone(),
            media_path: r.media_path.as_ref().map(|p| p.display().to_string()),
            media_is_video: r.media_is_video,
            visual_type: visual.as_str().to_string(),
            layout: layout_sel.as_str().to_string(),
            product_grounded: visual.is_product_grounded(),
            focus_rects: r.focus_rects.len(),
            beats: caption_beats.len(),
            captions: caption_beats,
        });
        voice_paths.push(r.voice_path.clone());
        cursor = end;
    }
    let total_duration = cursor;

    let bp_opt = crate::video::modes::load_blueprint(&blueprint_id, Some(&options.project_dir)).ok();
    let style_kit_str = options
        .style_kit
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| crate::video::brand::StyleKitId::from_str_loose(s).as_str().to_string())
        .unwrap_or_else(|| {
            if blueprint_id == "x-launch" {
                "swiss-mono".to_string()
            } else {
                bp_opt
                    .as_ref()
                    .map(|bp| bp.style_default.clone())
                    .unwrap_or_else(|| "terminal-noir".to_string())
            }
        });
    let caption_mode_str = match blueprint_id.as_str() {
        "x-launch" | "reels-short" => "kinetic_headline".to_string(),
        "landing-loop" => "none".to_string(),
        _ => {
            let kit = crate::video::brand::StyleKitId::from_str_loose(&style_kit_str);
            crate::video::brand::style_kit_defaults(kit)
                .caption_mode
                .as_str()
                .to_string()
        }
    };
    let timeline = RenderTimeline {
        title: board.title.clone(),
        mode: mode.as_str().to_string(),
        aspect_ratio: board.aspect_ratio.clone(),
        width: layout.width,
        height: layout.height,
        fps: board.fps.max(1),
        capture_fps,
        total_duration,
        brand: brand_kit,
        product_context: product_ctx.clone(),
        product_relevance: relevance.clone(),
        shots_dir: shots_dir.display().to_string(),
        product_context_path: product_context_path.display().to_string(),
        scenes: render_scenes,
        style_kit: Some(style_kit_str),
        caption_mode: Some(caption_mode_str),
        status_badge: board.status_badge.clone().filter(|s| !s.trim().is_empty()),
        mascot_path: options
            .mascot_path
            .as_ref()
            .map(|p| p.display().to_string()),
    };
    let timeline_work = work_dir.join("timeline.json");
    std::fs::write(&timeline_work, serde_json::to_string_pretty(&timeline)?)?;
    let timeline_media = media_root.join("timeline.json");
    std::fs::write(&timeline_media, serde_json::to_string_pretty(&timeline)?)?;

    // ---- Audio-first per-scene WAVs + concatenated voiceover ----
    let scene_wavs = build_scene_wavs(&voice_paths, &durations, &audio_dir)?;
    let full_audio_path = audio_dir.join("voiceover.wav");
    concat_voiceover(&scene_wavs, &full_audio_path)?;
    emit_event(
        &on_event,
        RenderEvent::StageCompleted {
            stage: 4,
            summary: format!("{} scenes · {total_duration:.1}s", timeline.scenes.len()),
            elapsed_ms: s4_start.elapsed().as_millis() as u64,
        },
    );

    // ---- Caption sidecars ----
    let global_captions: Vec<(f64, f64, String)> = timeline
        .scenes
        .iter()
        .flat_map(|s| {
            s.captions.iter().map(move |c| (s.start + c.start, s.start + c.end, c.text.clone()))
        })
        .collect();
    let srt_text = format_srt(&global_captions);
    let vtt_text = format_vtt(&global_captions);
    let srt_work = work_dir.join("captions.srt");
    let vtt_work = work_dir.join("captions.vtt");
    std::fs::write(&srt_work, &srt_text)?;
    std::fs::write(&vtt_work, &vtt_text)?;

    // ---- HTML renderer + Playwright DOM QA linter + keyframes + frames ----
    let node = find_node()?;
    let renderer_script = work_dir.join("quel_renderer.mjs");
    std::fs::write(&renderer_script, RENDERER_JS)?;
    std::fs::write(work_dir.join("mascot_rig.mjs"), MASCOT_RIG_JS)?;
    let mut node_cmd = Command::new(&node);
    node_cmd
        .arg(&renderer_script)
        .arg(&timeline_work)
        .arg(&work_dir)
        .current_dir(&work_dir)
        .env("QUEL_PLAYWRIGHT_NODE_MODULES", std::env::var("QUEL_PLAYWRIGHT_NODE_MODULES").unwrap_or_default());
    if let Some(node_path) = crate::studio::capture::playwright_node_path() {
        node_cmd.env("NODE_PATH", node_path);
    }
    if let Some(chromium) = crate::studio::capture::find_chromium() {
        node_cmd.env("QUEL_CHROMIUM", chromium);
    }
    let s5_start = std::time::Instant::now();
    emit_progress(&progress, RenderStage::Capture, "Render frames & Playwright overlap QA");
    emit_event(
        &on_event,
        RenderEvent::StageStarted {
            stage: 5,
            total: 6,
            label: RenderStage::Capture.label().into(),
        },
    );
    emit_event(
        &on_event,
        RenderEvent::ToolStarted {
            name: "quel_renderer.mjs".into(),
            detail: format!("{} scenes @ {capture_fps}fps + Playwright QA", timeline.scenes.len()),
        },
    );
    let node_output = node_cmd
        .output()
        .context("failed launching Node HTML renderer (is node installed?)")?;
    let renderer_elapsed = s5_start.elapsed().as_millis() as u64;
    let qa_report_path = work_dir.join("qa-report.json");
    let qa_report: Option<QaReport> = std::fs::read_to_string(&qa_report_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok());
    let out_dir = early_out_dir;
    let scene_ids: Vec<String> = timeline.scenes.iter().map(|s| s.id.clone()).collect();
    let keyframes_dir = work_dir.join("keyframes");
    if !node_output.status.success() {
        emit_event(
            &on_event,
            RenderEvent::ToolFinished {
                name: "quel_renderer.mjs".into(),
                detail: format!("exit {:?}", node_output.status.code()),
                ok: false,
                elapsed_ms: renderer_elapsed,
            },
        );
        emit_event(
            &on_event,
            RenderEvent::StageFailed {
                stage: 5,
                error: "Playwright QA / frame render failed".into(),
            },
        );
        if let Some(qa) = &qa_report
            && !qa.passed
        {
            let _ = finalize_critic_report(
                critic_issues.clone(),
                Some(qa),
                &scene_ids,
                &keyframes_dir,
                &out_dir,
            );
            let detail = qa
                .failures
                .iter()
                .take(12)
                .map(|f| {
                    format!(
                        "[{}] {}: {}",
                        f.check,
                        f.scene.clone().unwrap_or_else(|| "-".into()),
                        f.message
                    )
                })
                .collect::<Vec<_>>()
                .join("\n  ");
            bail!(
                "Pre-encode QA linter failed ({} issue(s)). See {} and {}.\n  {}",
                qa.failures.len(),
                qa_report_path.display(),
                out_dir.join("critic_report.json").display(),
                detail
            );
        }
        bail!(
            "HTML renderer failed (exit {:?}):\n{}\n{}",
            node_output.status.code(),
            String::from_utf8_lossy(&node_output.stdout)
                .chars()
                .rev()
                .take(1200)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>(),
            String::from_utf8_lossy(&node_output.stderr)
                .chars()
                .rev()
                .take(1800)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        );
    }
    let qa_report = qa_report.context("HTML renderer did not write qa-report.json")?;
    let critic_report = finalize_critic_report(
        critic_issues,
        Some(&qa_report),
        &scene_ids,
        &keyframes_dir,
        &out_dir,
    )?;
    if !qa_report.passed || critic_report.verdict == critic::PublishVerdict::HoldForReview {
        emit_event(
            &on_event,
            RenderEvent::StageFailed {
                stage: 5,
                error: format!("QA failed ({} issue(s))", qa_report.failures.len()),
            },
        );
        bail!(
            "Pre-encode QA linter failed: {} issue(s). See {} and {}.",
            qa_report.failures.len(),
            qa_report_path.display(),
            out_dir.join("critic_report.json").display()
        );
    }
    emit_event(
        &on_event,
        RenderEvent::ToolFinished {
            name: "quel_renderer.mjs".into(),
            detail: format!("QA pass ({} samples)", qa_report.samples_checked),
            ok: true,
            elapsed_ms: renderer_elapsed,
        },
    );
    emit_event(
        &on_event,
        RenderEvent::StageCompleted {
            stage: 5,
            summary: format!("QA pass · {} samples", qa_report.samples_checked),
            elapsed_ms: renderer_elapsed,
        },
    );
    let lint = crate::video::linter::LintReport {
        passed: qa_report.passed,
        width: layout.width,
        height: layout.height,
        total_duration,
        samples_checked: qa_report.samples_checked,
        checks_run: qa_report.checks_run.clone(),
        first_frame: None,
        failures: qa_report
            .failures
            .iter()
            .map(|f| crate::video::linter::LintFailure {
                check: f.check.clone(),
                time: f.time,
                message: f.message.clone(),
                scene: f.scene.clone(),
                beat: None,
            })
            .collect(),
    };

    // ---- Final FFmpeg encode ----
    std::fs::create_dir_all(&out_dir)?;
    let _credits_path = resolve_and_write_stock_credits(&blueprint_id, &board.scenes, &out_dir)?;
    let output_mp4 = out_dir.join(format!("{slug}.mp4"));
    let srt_path = out_dir.join(format!("{slug}.srt"));
    let vtt_path = out_dir.join(format!("{slug}.vtt"));
    std::fs::copy(&srt_work, &srt_path)?;
    std::fs::copy(&vtt_work, &vtt_path)?;
    let first_key = qa_report
        .keyframes
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| keyframes_dir.join("scene-01.png"));
    let poster_png_path = out_dir.join(format!("{slug}.poster.png"));
    if first_key.is_file() {
        std::fs::copy(&first_key, &poster_png_path)?;
    } else {
        warnings.push(format!(
            "poster frame not found at {}; skipping poster copy",
            first_key.display()
        ));
    }
    let qa_copy = out_dir.join(format!("{slug}.qa.json"));
    std::fs::copy(&qa_report_path, &qa_copy)?;
    let lint_copy = out_dir.join(format!("{slug}.lint.json"));
    std::fs::copy(&qa_report_path, &lint_copy)?;

    let frames_dir = work_dir.join("frames");
    let frames_glob = frames_dir.join("frame-%05d.jpg");
    let frames_captured = std::fs::read_dir(&frames_dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_name()
                        .to_str()
                        .is_some_and(|n| n.starts_with("frame-") && n.ends_with(".jpg"))
                })
                .count()
        })
        .unwrap_or(0);
    if frames_captured == 0 {
        bail!("HTML renderer produced no frames in {}", frames_dir.display());
    }
    let audio_policy = crate::video::modes::load_blueprint(&blueprint_id, Some(&options.project_dir))
        .map(|bp| bp.audio_policy)
        .unwrap_or(AudioPolicy::Vo);
    let muted_loop = audio_policy == AudioPolicy::MutedLoop;

    // Synthesize/cache micro-SFX emitted by scene primitives and execute audio mix plan.
    let mixed_audio_path = audio_dir.join("mixed_audio.wav");
    let final_audio_path = if muted_loop {
        None
    } else {
        let beat_sec = archetype.motion.beat_sec.min.max(0.5);
        let mut raw_sfx = Vec::new();
        for scene in &timeline.scenes {
            raw_sfx.extend(sfx::auto_sfx_for_primitive(&scene.layout, scene.start, beat_sec));
        }
        let budgeted_sfx = sfx::enforce_sfx_budget(raw_sfx, beat_sec);
        let sfx_cache_dir = audio_dir.join("sfx_cache");
        let mut sfx_with_paths = Vec::with_capacity(budgeted_sfx.len());
        for ev in budgeted_sfx {
            let wav = sfx::ensure_cached_sfx_wav(&sfx_cache_dir, &ev.id)?;
            sfx_with_paths.push((ev, wav));
        }
        let mix_plan = audio_mix::build_audio_mix_plan(
            audio_policy,
            Some(&full_audio_path),
            None,
            &sfx_with_paths,
        );
        if audio_mix::execute_audio_mix(&mix_plan, Some(&full_audio_path), &mixed_audio_path)? {
            Some(&mixed_audio_path)
        } else {
            Some(&full_audio_path)
        }
    };

    let mp4_args = build_mp4_encode_args_with_grain(
        &frames_glob,
        final_audio_path.map(|p| p.as_path()),
        if muted_loop || !options.embed_subtitles {
            None
        } else {
            Some(&srt_work)
        },
        capture_fps,
        timeline.fps,
        total_duration,
        muted_loop,
        options.grain,
        &output_mp4,
    );
    let mut cmd = Command::new("ffmpeg");
    cmd.args(mp4_args);
    let s6_start = std::time::Instant::now();
    emit_progress(&progress, RenderStage::Encode, "Encode 1080p MP4");
    emit_event(
        &on_event,
        RenderEvent::StageStarted {
            stage: 6,
            total: 6,
            label: RenderStage::Encode.label().into(),
        },
    );
    emit_event(
        &on_event,
        RenderEvent::ToolStarted {
            name: "ffmpeg".into(),
            detail: format!("mux {frames_captured} frames + audio → {slug}.mp4"),
        },
    );
    if let Err(err) = run_cmd(&mut cmd, "ffmpeg (final video + voiceover mux)") {
        let elapsed_ms = s6_start.elapsed().as_millis() as u64;
        emit_event(
            &on_event,
            RenderEvent::ToolFinished {
                name: "ffmpeg".into(),
                detail: format!("{err:#}"),
                ok: false,
                elapsed_ms,
            },
        );
        emit_event(
            &on_event,
            RenderEvent::StageFailed {
                stage: 6,
                error: format!("{err:#}"),
            },
        );
        return Err(err);
    }
    let encode_ms = s6_start.elapsed().as_millis() as u64;
    emit_event(
        &on_event,
        RenderEvent::ToolFinished {
            name: "ffmpeg".into(),
            detail: format!("{slug}.mp4 ({total_duration:.1}s)"),
            ok: true,
            elapsed_ms: encode_ms,
        },
    );
    emit_event(
        &on_event,
        RenderEvent::StageCompleted {
            stage: 6,
            summary: format!("{slug}.mp4 · {frames_captured} frames"),
            elapsed_ms: encode_ms,
        },
    );

    if !options.keep_frames {
        let _ = std::fs::remove_dir_all(&frames_dir);
    }

    Ok(RenderReport {
        title: board.title.clone(),
        archetype: archetype.id.clone(),
        mode: mode.as_str().to_string(),
        aspect_ratio: board.aspect_ratio.clone(),
        width: layout.width,
        height: layout.height,
        fps: timeline.fps,
        capture_fps,
        total_duration,
        end_card_start,
        output_mp4: output_mp4.display().to_string(),
        poster_png_path: poster_png_path.display().to_string(),
        lint_report_path: lint_copy.display().to_string(),
        qa_report_path: qa_copy.display().to_string(),
        timeline_path: timeline_media.display().to_string(),
        product_context_path: product_context_path.display().to_string(),
        brand_kit_path: brand_kit_path.display().to_string(),
        srt_path: srt_path.display().to_string(),
        vtt_path: vtt_path.display().to_string(),
        full_audio_path: full_audio_path.display().to_string(),
        frames_captured,
        work_dir: work_dir.display().to_string(),
        keyframes_dir: keyframes_dir.display().to_string(),
        product_relevance_ratio: qa_report.product_relevance_ratio,
        scenes: scene_plans,
        lint,
        warnings,
    })
}

/// Audio-first natural pacing floor per scene so Kokoro TTS never clips mid-word
/// and viewers have comfortable reading time on charts/terminals/end cards.
pub fn scene_pacing_duration(
    scene_idx: usize,
    kind: SceneKind,
    visual_type: Option<VisualType>,
    raw_tts_dur: f64,
    planned_dur: Option<f64>,
) -> f64 {
    let base = raw_tts_dur.max(planned_dur.unwrap_or(0.0));
    if kind == SceneKind::EndCard {
        return base.max(3.8) + 0.80;
    }
    if scene_idx == 0 || kind == SceneKind::Hook {
        return base.max(3.2) + 0.55;
    }
    let is_dense_visual = matches!(
        visual_type,
        Some(
            VisualType::MetricChart
                | VisualType::LiveTuiMockup
                | VisualType::CapturedVideoZoom
                | VisualType::CapturedUiZoom
                | VisualType::BoundaryMatrix
                | VisualType::Scorecard5Row
                | VisualType::YamlCodeCard
        )
    );
    if is_dense_visual {
        base.max(5.0) + 0.65
    } else {
        base.max(4.0) + 0.55
    }
}

/// Cap Playwright concurrent pages to `1` on hosts with `<= 8 GiB` total RAM.
pub fn max_playwright_pages_for_ram_gib(total_ram_gib: f64) -> usize {
    if total_ram_gib <= 8.0 { 1 } else { 2 }
}

/// Build FFmpeg arguments for final MP4 encoding. When `muted_loop` is true
/// (`landing-loop`), emits zero audio stream (`-an`), zero captions, CRF 26,
/// and `+faststart` targeting `< 4 MB` for 15s 1080p.
#[allow(clippy::too_many_arguments)]
pub fn build_mp4_encode_args(
    frames_glob: &Path,
    audio_path: Option<&Path>,
    srt_path: Option<&Path>,
    capture_fps: u32,
    output_fps: u32,
    duration_sec: f64,
    muted_loop: bool,
    output_mp4: &Path,
) -> Vec<String> {
    build_mp4_encode_args_with_grain(
        frames_glob,
        audio_path,
        srt_path,
        capture_fps,
        output_fps,
        duration_sec,
        muted_loop,
        false,
        output_mp4,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_mp4_encode_args_with_grain(
    frames_glob: &Path,
    audio_path: Option<&Path>,
    srt_path: Option<&Path>,
    capture_fps: u32,
    output_fps: u32,
    duration_sec: f64,
    muted_loop: bool,
    grain: bool,
    output_mp4: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-framerate".into(),
        capture_fps.to_string(),
        "-start_number".into(),
        "1".into(),
        "-i".into(),
        frames_glob.display().to_string(),
    ];
    if !muted_loop && let Some(audio) = audio_path {
        args.push("-i".into());
        args.push(audio.display().to_string());
    }
    if !muted_loop && let Some(srt) = srt_path {
        args.push("-i".into());
        args.push(srt.display().to_string());
    }
    let vf = if grain {
        format!("fps={output_fps},noise=alls=6:allf=t+u,format=yuv420p")
    } else {
        format!("fps={output_fps},format=yuv420p")
    };
    args.push("-vf".into());
    args.push(vf);
    args.push("-map".into());
    args.push("0:v:0".into());
    if !muted_loop && audio_path.is_some() {
        args.push("-map".into());
        args.push("1:a:0".into());
    }
    if !muted_loop && srt_path.is_some() {
        args.push("-map".into());
        args.push("2:s:0".into());
    }
    args.extend([
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "veryfast".into(),
        "-x264-params".into(),
        "threads=4".into(),
        "-crf".into(),
        if muted_loop { "26" } else { "20" }.into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
    ]);
    if muted_loop || audio_path.is_none() {
        args.push("-an".into());
    } else {
        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "160k".into()]);
    }
    if !muted_loop && srt_path.is_some() {
        args.extend([
            "-c:s".into(),
            "mov_text".into(),
            "-metadata:s:s:0".into(),
            "language=eng".into(),
        ]);
    }
    args.extend([
        "-t".into(),
        format!("{duration_sec:.6}"),
        "-movflags".into(),
        "+faststart".into(),
        output_mp4.display().to_string(),
    ]);
    args
}

/// Build FFmpeg arguments for companion muted VP9 `.webm` output on `landing-loop`.
pub fn build_webm_loop_encode_args(input_mp4: &Path, output_webm: &Path) -> Vec<String> {
    vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        input_mp4.display().to_string(),
        "-an".into(),
        "-c:v".into(),
        "libvpx-vp9".into(),
        "-b:v".into(),
        "0".into(),
        "-crf".into(),
        "33".into(),
        output_webm.display().to_string(),
    ]
}

/// Probe a clip for tests/tools.
pub fn probe_media_duration(path: &Path) -> f64 {
    probe_duration_s(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_is_filesystem_safe() {
        assert_eq!(slugify("Quel — Studio v2!"), "quel-studio-v2");
        assert_eq!(slugify("!!!"), "video");
    }

    #[test]
    fn storyboard_fingerprint_resumes_same_prompt_and_isolates_different_projects() {
        let warden_a = Storyboard::from_prompt("Explain Warden sandbox", VideoMode::Technical, Path::new("/tmp/warden"));
        let warden_b = Storyboard::from_prompt("Explain Warden sandbox", VideoMode::Technical, Path::new("/tmp/warden"));
        let repospine = Storyboard::from_prompt("Explain ReposSpine", VideoMode::Technical, Path::new("/tmp/repospine"));
        assert_eq!(
            storyboard_fingerprint(&warden_a, VideoMode::Technical),
            storyboard_fingerprint(&warden_b, VideoMode::Technical),
            "identical prompt and mode must share checkpoint fingerprint"
        );
        assert_ne!(
            storyboard_fingerprint(&warden_a, VideoMode::Technical),
            storyboard_fingerprint(&repospine, VideoMode::Technical),
            "different prompts (Warden vs ReposSpine) must never share a checkpoint"
        );
        assert_ne!(
            storyboard_fingerprint(&warden_a, VideoMode::Technical),
            storyboard_fingerprint(&warden_a, VideoMode::Marketing),
            "different render modes must not share a checkpoint"
        );
    }

    #[test]
    fn on_progress_emits_ordered_stages_and_preserves_exact_path() {
        let events: std::sync::Arc<std::sync::Mutex<Vec<RenderEvent>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = events.clone();
        let cb: Option<RenderEventCallback> = Some(std::sync::Arc::new(move |ev| {
            captured.lock().unwrap().push(ev);
        }));
        let exact_path = "/home/alice/workspace/quel/out/demo-video.mp4";
        let stages = [
            RenderStage::Storyboard,
            RenderStage::CaptureMedia,
            RenderStage::Voiceover,
            RenderStage::Timeline,
            RenderStage::Capture,
            RenderStage::Encode,
        ];
        for stage in stages {
            emit_event(
                &cb,
                RenderEvent::StageStarted {
                    stage: stage.index(),
                    total: 6,
                    label: stage.label().to_string(),
                },
            );
            let summary = if stage == RenderStage::Encode {
                exact_path.to_string()
            } else {
                "ok".to_string()
            };
            emit_event(
                &cb,
                RenderEvent::StageCompleted {
                    stage: stage.index(),
                    summary,
                    elapsed_ms: 10,
                },
            );
        }
        let log = events.lock().unwrap();
        assert_eq!(log.len(), 12);
        let started_indices: Vec<usize> = log
            .iter()
            .filter_map(|e| match e {
                RenderEvent::StageStarted { stage, .. } => Some(*stage),
                _ => None,
            })
            .collect();
        assert_eq!(started_indices, vec![1, 2, 3, 4, 5, 6]);
        match log.last().unwrap() {
            RenderEvent::StageCompleted { stage, summary, .. } => {
                assert_eq!(*stage, 6);
                assert_eq!(summary, exact_path);
                assert!(!summary.contains("~/…/"));
            }
            other => panic!("expected final StageCompleted, got {other:?}"),
        }
    }

    #[test]
    fn landing_loop_encode_args_emit_an_and_companion_webm() {
        let frames = Path::new("/tmp/frames/frame-%05d.jpg");
        let audio = Path::new("/tmp/full.wav");
        let srt = Path::new("/tmp/sub.srt");
        let mp4 = Path::new("/tmp/hero-loop.mp4");
        let webm = Path::new("/tmp/hero-loop.webm");

        let mp4_args = build_mp4_encode_args(frames, Some(audio), Some(srt), 30, 30, 12.0, true, mp4);
        assert!(mp4_args.contains(&"-an".to_string()));
        assert!(!mp4_args.iter().any(|a| a.contains("full.wav")));
        assert!(!mp4_args.iter().any(|a| a.contains("sub.srt")));
        assert!(mp4_args.windows(2).any(|w| w == ["-crf", "26"]));
        assert!(mp4_args.windows(2).any(|w| w == ["-movflags", "+faststart"]));

        let webm_args = build_webm_loop_encode_args(mp4, webm);
        assert!(webm_args.contains(&"-an".to_string()));
        assert!(webm_args.windows(2).any(|w| w == ["-c:v", "libvpx-vp9"]));
        assert!(webm_args.windows(2).any(|w| w == ["-crf", "33"]));
        assert_eq!(webm_args.last().unwrap(), "/tmp/hero-loop.webm");

        let grain_args =
            build_mp4_encode_args_with_grain(frames, None, None, 30, 30, 10.0, true, true, mp4);
        assert!(grain_args.iter().any(|a| a.contains("noise=alls=6:allf=t+u")));
        assert_eq!(max_playwright_pages_for_ram_gib(7.2), 1);
        assert_eq!(max_playwright_pages_for_ram_gib(16.0), 2);
    }

    #[test]
    fn natural_pacing_floors_and_swiss_mono_cta_contrast() {
        // Hook floor: 3.2 + 0.55 = 3.75s
        assert!((scene_pacing_duration(0, SceneKind::Hook, None, 1.5, Some(2.0)) - 3.75).abs() < 1e-6);
        // Never shorter than TTS + 0.55
        assert!((scene_pacing_duration(0, SceneKind::Hook, None, 6.0, Some(2.0)) - 6.55).abs() < 1e-6);
        // Standard feature floor: 4.0 + 0.55 = 4.55s
        assert!((scene_pacing_duration(1, SceneKind::Beat, None, 2.0, None) - 4.55).abs() < 1e-6);
        // Chart/Terminal floor: 5.0 + 0.65 = 5.65s
        assert!(
            (scene_pacing_duration(2, SceneKind::Beat, Some(VisualType::MetricChart), 2.5, None) - 5.65).abs()
                < 1e-6
        );
        // End CTA floor: 3.8 + 0.80 = 4.60s
        assert!((scene_pacing_duration(5, SceneKind::EndCard, None, 1.8, None) - 4.60).abs() < 1e-6);

        // swiss-mono white pill button must have dark #080808 text contrast.
        assert!(
            RENDERER_JS.contains(r#".stage[data-style="swiss-mono"] .cta-btn{background:#FFFFFF;color:#080808"#),
            "swiss-mono CTA button must force #080808 text on #FFFFFF background"
        );
    }
}
