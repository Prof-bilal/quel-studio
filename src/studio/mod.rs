pub mod backend;
pub mod drivers;
pub mod gemini_image;
pub mod media_powers;
pub mod project;
pub mod providers;
pub mod router;
pub mod runner;
pub mod storyboard;
pub mod svg_render;
pub mod tts;

pub use project::{
    ExportArtifact, PositioningBrief, SafeZone, ShotKind, StoryboardShot, StudioBible,
    StudioProject, VisualAnchor, VoiceProfile, sanitize_segment, studio_project_root,
    validate_studio_path,
};
pub use runner::{
    CaptionBeat, HostStudioRunner, build_dual_export_ffmpeg_args, build_keyframe_ffmpeg_args,
    compile_karaoke_ass, format_ass_time, parse_vtt_to_beats,
};

pub use backend::{
    LicenseClass, MediaBackend, MediaBackendError, MediaKind, MediaOutput, MediaRequest,
    ResolutionPreset, StudioModelEntry, StudioTier,
};
pub use providers::{
    CLOUDFLARE_STUDIO_CATALOG, COLAB_STUDIO_CATALOG, CloudflareStudioBackend,
    ColabCliStudioBackend, DEFAULT_HIGGSFIELD_REFERRAL_URL, GEMINI_NANO_BANANA_3_ID,
    GEMINI_STUDIO_CATALOG, GeminiStudioBackend, HIGGSFIELD_CATALOG, HIGGSFIELD_CLI_PACKAGE,
    HIGGSFIELD_KEYCHAIN_ALIAS, HIGGSFIELD_MCP_URL, HiggsfieldAuthMode, HiggsfieldBackend,
    LOCAL_STUDIO_CATALOG, LocalStudioBackend, full_studio_catalog, higgsfield_referral_url,
};
pub use router::{
    CONDITIONAL_COMMERCIAL_PATTERNS, NON_COMMERCIAL_WEIGHT_TRAPS, StudioRouter, StudioRouterConfig,
    classify_model_license,
};

pub use drivers::{
    CLOUDFLARE_FREE_NEURONS_PER_DAY, CloudflareModel, CloudflareWorkersAiDriver, ColabGpuDriver,
    ColabGpuModel, ColabGpuTier, ColabJobSpec, CommercialModelDescriptor, EXCLUDED_MODEL_PATTERNS,
    MediaDriverTier, assert_commercial_safe_model, dimensions_for_aspect_ratio,
};
pub use storyboard::{
    AssemblySpec, CharacterDna, CharacterLock, KeyframeConditioning, LockedShot, MotionClass,
    PipelineStage, ScenePlate, ShotRenderRoute, StoryboardManifest, VISION_AUDIT_PASS_THRESHOLD,
    VisionAuditVerdict, VisualBible, build_final_assembly_ffmpeg_args, build_ken_burns_ffmpeg_args,
    detect_optional_remotion_skill,
};
pub use svg_render::{
    generate_local_brand_svg_image, render_svg_string_to_png, render_svg_string_to_png_exact,
};

pub use gemini_image::{
    ExtractedGeminiImage, NanoBananaModel, NanoBananaResult, build_nano_banana_request_body,
    extract_image_from_gemini_response, generate_agnes_image_with_key,
    generate_cloudflare_flux_image, generate_cloudflare_flux_image_with_creds,
    generate_huggingface_flux_image, generate_huggingface_flux_image_with_token,
    generate_nano_banana_image, generate_pollinations_flux_image, resolve_gemini_api_key,
};

pub use media_powers::{
    AspectPreset, CreativePowerKind, ImageGenProvider, ImageStyleArchetype, MediaCostEstimate,
    REFERENCE_IMAGE_LOCK, StoryboardScene, VideoCreatorPlan, VideoGenProvider, VideoStylePreset,
    build_creative_director_prompt, build_videocreator_plan, classify_image_archetype,
    detect_video_style_preset, direct_image_prompt, direct_image_prompt_with_refs,
    estimate_imagegen_cost, estimate_videogen_cost, is_svg_vector_request,
    parse_image_command_args, render_local_imagegen_svg, resolve_image_aspect_ratio,
    scan_local_media_assets,
};
pub use tts::{TtsEngine, detect_best_tts_engine};

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Ephemeral `/dev-studio` media generator (0.00 MiB idle RAM, strictly MIT/Apache-2.0 in Rust).
/// External `ffmpeg` is NEVER linked (strict LGPL/GPL subprocess boundary).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailSpec {
    pub title: String,
    pub subtitle: String,
    pub badge: String,
    pub width: u32,
    pub height: u32,
}

/// Generate a crisp Graphite Dark (#141518) + Warm Amber (#FFBD4E) SVG thumbnail or carousel slide
/// in pure Rust (zero external C/MPL-2.0 graphics crates linked).
pub fn generate_brand_svg(spec: &ThumbnailSpec) -> String {
    let title = xml_escape(&spec.title);
    let subtitle = xml_escape(&spec.subtitle);
    let badge = xml_escape(&spec.badge);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">
  <rect width="100%" height="100%" fill="#141518"/>
  <rect x="48" y="48" width="{iw}" height="{ih}" fill="#1C1E23" stroke="#2B2E36" stroke-width="2"/>
  <rect x="88" y="92" width="220" height="44" fill="#FFBD4E"/>
  <text x="108" y="122" font-family="monospace" font-size="24" font-weight="bold" fill="#141518">{badge}</text>
  <text x="88" y="260" font-family="monospace" font-size="56" font-weight="bold" fill="#E6E8EC">{title}</text>
  <text x="88" y="330" font-family="monospace" font-size="28" fill="#7C828E">{subtitle}</text>
</svg>"##,
        w = spec.width,
        h = spec.height,
        iw = spec.width.saturating_sub(96),
        ih = spec.height.saturating_sub(96),
    )
}

/// Build the exact external `ffmpeg` subprocess arguments for Instagram Reels / YouTube Shorts:
/// Enforces `-movflags +faststart` (`moov` atom at front), closed GOP, `yuv420p`, AAC 48 kHz.
pub fn build_reel_ffmpeg_args(input: &Path, output: &Path, use_vaapi: bool) -> Vec<String> {
    let mut args = vec!["-y".into()];
    if use_vaapi {
        args.extend([
            "-vaapi_device".into(),
            "/dev/dri/renderD128".into(),
            "-i".into(),
            input.to_string_lossy().into_owned(),
            "-vf".into(),
            "format=nv12,hwupload".into(),
            "-c:v".into(),
            "h264_vaapi".into(),
        ]);
    } else {
        args.extend([
            "-i".into(),
            input.to_string_lossy().into_owned(),
            "-c:v".into(),
            "libx264".into(),
            "-profile:v".into(),
            "high".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
        ]);
    }
    args.extend([
        "-r".into(),
        "30".into(),
        "-b:v".into(),
        "9M".into(),
        "-maxrate".into(),
        "10M".into(),
        "-bufsize".into(),
        "20M".into(),
        "-g".into(),
        "60".into(),
        "-keyint_min".into(),
        "60".into(),
        "-sc_threshold".into(),
        "0".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "128k".into(),
        "-ar".into(),
        "48000".into(),
        "-ac".into(),
        "2".into(),
        "-movflags".into(),
        "+faststart".into(),
        output.to_string_lossy().into_owned(),
    ]);
    args
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PixelEditOp {
    Brightness(i32),
    Contrast(i32),
    Crop { margin_pct: u32 },
    Resize { width: u32, height: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowUpImageRoute {
    PixelTweaks(Vec<PixelEditOp>),
    SemanticEdit {
        base_path: String,
        prior_prompt: String,
        edit_delta: String,
    },
}

/// Classify a follow-up user message when a thread already has a recent image artifact.
pub fn classify_follow_up_image_edit(
    text: &str,
    latest_artifact: Option<&crate::models::ThreadArtifact>,
) -> Option<FollowUpImageRoute> {
    let art = latest_artifact?;
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 240 {
        return None;
    }
    // Never hijack slash commands or Creative Director `/imagegen` LLM prompts.
    if trimmed.starts_with('/') || trimmed.contains("QUEL STUDIO CREATIVE DIRECTOR PROTOCOL") {
        return None;
    }
    let lower = trimmed.to_lowercase();

    // Never hijack requests to create a brand-new image/logo/asset (those must go to the LLM).
    let is_new_creation = lower.contains("create a ")
        || lower.contains("create an ")
        || lower.contains("generate a ")
        || lower.contains("generate an ")
        || lower.contains("design a ")
        || lower.contains("design an ")
        || lower.contains("draw a ")
        || lower.contains("draw an ")
        || lower.contains("make a new")
        || lower.contains("make a ")
        || lower.contains("make an ")
        || lower.contains("new image")
        || lower.contains("new logo");
    if is_new_creation {
        return None;
    }

    let has_visual_subject = lower.contains("image")
        || lower.contains("photo")
        || lower.contains("picture")
        || lower.contains("visual")
        || lower.contains("background")
        || lower.contains("icon")
        || lower.contains("logo")
        || lower.contains("banner")
        || lower.contains("poster")
        || lower.contains("thumbnail")
        || lower.contains("color")
        || lower.contains("palette")
        || lower.contains("lighting")
        || lower.contains("screenshot");
    let has_edit_verb = lower.contains("change ")
        || lower.contains("swap ")
        || lower.contains("replace ")
        || lower.contains("edit ")
        || lower.contains("update ")
        || lower.contains("remove ")
        || lower.contains("turn ")
        || lower.starts_with("change")
        || lower.starts_with("swap")
        || lower.starts_with("replace")
        || lower.starts_with("edit")
        || lower.starts_with("remove");
    let is_semantic_kw = has_visual_subject && has_edit_verb;

    if !is_semantic_kw {
        let mut ops = Vec::new();
        if lower.contains("brighter") || lower.contains("brightness") {
            let delta = if lower.contains("less brightness") || lower.contains("lower brightness") {
                -22
            } else {
                22
            };
            ops.push(PixelEditOp::Brightness(delta));
        } else if lower.contains("darker") || lower.contains("dim") || lower.contains("less bright")
        {
            ops.push(PixelEditOp::Brightness(-22));
        }
        if lower.contains("contrast") {
            let delta = if lower.contains("less") || lower.contains("lower") {
                -20
            } else {
                22
            };
            ops.push(PixelEditOp::Contrast(delta));
        }
        if lower.contains("crop") {
            ops.push(PixelEditOp::Crop { margin_pct: 10 });
        }
        if lower.contains("resize") {
            ops.push(PixelEditOp::Resize {
                width: 1024,
                height: 1024,
            });
        }
        if !ops.is_empty() {
            return Some(FollowUpImageRoute::PixelTweaks(ops));
        }
    }

    if is_semantic_kw {
        return Some(FollowUpImageRoute::SemanticEdit {
            base_path: art.path.clone(),
            prior_prompt: art.prompt.clone(),
            edit_delta: text.trim().to_string(),
        });
    }

    None
}

/// Apply pixel-level adjustments locally in Rust using the `image` crate (`<100 ms`, `$0`).
pub fn apply_pixel_edits_to_file(
    src_path: &Path,
    dst_path: &Path,
    ops: &[PixelEditOp],
) -> anyhow::Result<()> {
    let mut img = image::open(src_path)
        .map_err(|e| anyhow::anyhow!("failed to open {}: {e}", src_path.display()))?;
    for op in ops {
        img = match op {
            PixelEditOp::Brightness(delta) => img.brighten(*delta),
            PixelEditOp::Contrast(delta) => img.adjust_contrast(*delta as f32),
            PixelEditOp::Crop { margin_pct } => {
                let w = img.width();
                let h = img.height();
                let dx = (w * margin_pct / 100).min(w / 4);
                let dy = (h * margin_pct / 100).min(h / 4);
                img.crop_imm(dx, dy, (w - 2 * dx).max(1), (h - 2 * dy).max(1))
            }
            PixelEditOp::Resize { width, height } => img.resize_exact(
                (*width).max(1),
                (*height).max(1),
                image::imageops::FilterType::Lanczos3,
            ),
        };
    }
    if let Some(parent) = dst_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    img.save(dst_path)
        .map_err(|e| anyhow::anyhow!("failed to save {}: {e}", dst_path.display()))?;
    Ok(())
}

/// Scan local watch folders (`~/Downloads`, `.quel/inbox`) for newly saved `.png`/`.jpg`/`.webp`
/// images, copying them into `attachments_dir` and returning the copied paths.
/// Strictly local filesystem only (zero browser automation).
pub fn scan_watch_folders_for_new_images(
    watch_dirs: &[std::path::PathBuf],
    attachments_dir: &Path,
    seen: &mut std::collections::HashSet<std::path::PathBuf>,
) -> Vec<std::path::PathBuf> {
    let mut imported = Vec::new();
    for dir in watch_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || seen.contains(&path) {
                continue;
            }
            // Skip 0-byte files still being written by a browser or external tool
            if std::fs::metadata(&path).is_ok_and(|m| m.len() == 0) {
                continue;
            }
            let is_img = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "png" | "jpg" | "jpeg" | "webp"
                    )
                });
            if !is_img {
                continue;
            }
            seen.insert(path.clone());
            if std::fs::create_dir_all(attachments_dir).is_err() {
                continue;
            }
            let fname = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("import.png");
            let mut dst = attachments_dir.join(fname);
            if dst.exists() {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("import");
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png");
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                dst = attachments_dir.join(format!("{stem}-{ts}.{ext}"));
            }
            if std::fs::copy(&path, &dst).is_ok() {
                imported.push(dst);
            }
        }
    }
    imported
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_svg_and_faststart_ffmpeg_args() {
        let svg = generate_brand_svg(&ThumbnailSpec {
            title: "Quel TUI".into(),
            subtitle: "0.0% Idle CPU".into(),
            badge: "QUEL".into(),
            width: 1280,
            height: 720,
        });
        assert!(svg.contains("#141518"));
        assert!(svg.contains("#FFBD4E"));

        let args = build_reel_ffmpeg_args(Path::new("in.mp4"), Path::new("out.mp4"), false);
        assert!(args.contains(&"+faststart".to_string()));
        assert!(args.contains(&"yuv420p".to_string()));
    }

    #[test]
    fn image_archetypes_prompt_director_and_watch_folder_detection() {
        let (arch, raw) = parse_image_command_args("--type diagram auth flow between quel and mcp");
        assert_eq!(arch, ImageStyleArchetype::Diagram);
        assert_eq!(raw, "auth flow between quel and mcp");

        let (resolved, directed) = direct_image_prompt(
            "bwrap kernel sandbox architecture",
            ImageStyleArchetype::Auto,
        );
        assert_eq!(resolved, ImageStyleArchetype::Diagram);
        assert!(directed.contains("Composition:"));
        assert!(directed.contains("Color palette:"));
        assert!(directed.contains("Typography rules:"));
        assert!(directed.contains("Negative constraints:"));

        let tmp = std::env::temp_dir().join(format!("quel-watch-{}", std::process::id()));
        let watch = tmp.join("downloads");
        let attach = tmp.join("attachments");
        std::fs::create_dir_all(&watch).unwrap();
        let img_file = watch.join("gemini-export.png");
        std::fs::write(&img_file, b"fake-png").unwrap();
        std::fs::write(watch.join("notes.txt"), b"ignore").unwrap();

        let mut seen = std::collections::HashSet::new();
        let imported =
            scan_watch_folders_for_new_images(std::slice::from_ref(&watch), &attach, &mut seen);
        assert_eq!(imported.len(), 1);
        assert!(imported[0].exists());
        assert_eq!(imported[0].file_name().unwrap(), "gemini-export.png");

        // Second scan does not re-import already seen image
        let second = scan_watch_folders_for_new_images(&[watch], &attach, &mut seen);
        assert!(second.is_empty());

        // Normal coding prompts must NOT be hijacked as semantic image edits
        let art = crate::models::ThreadArtifact {
            id: "a1".into(),
            thread_id: "t1".into(),
            path: "/tmp/x.png".into(),
            kind: "generated_image".into(),
            prompt: "hero".into(),
            style_type: "editorial".into(),
            provider: "Gemini".into(),
            parent_artifact_id: None,
            created_at: 0,
        };
        assert!(
            classify_follow_up_image_edit("change the function signature in main.rs", Some(&art))
                .is_none()
        );
        assert!(classify_follow_up_image_edit("remove unused imports", Some(&art)).is_none());
        assert!(matches!(
            classify_follow_up_image_edit("change background to dark blue", Some(&art)),
            Some(FollowUpImageRoute::SemanticEdit { .. })
        ));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
