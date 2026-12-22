use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::models::ThreadArtifact;
use crate::studio::media_powers::{AspectPreset, ImageGenProvider};
use crate::studio::{
    ThumbnailSpec, generate_brand_svg, generate_cloudflare_flux_image,
    generate_local_brand_svg_image, generate_pollinations_flux_image,
};

/// Contract for `launch_pack.json` (`schema_version: 1`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchPack {
    pub schema_version: u32,
    pub job: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub badge: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub duration_secs: Option<f32>,
    #[serde(default)]
    pub fps: Option<u32>,
    #[serde(default)]
    pub scenes: Vec<LaunchScene>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchScene {
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default = "default_scene_duration")]
    pub duration_secs: f32,
}

fn default_scene_duration() -> f32 {
    2.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchManifest {
    pub schema_version: u32,
    pub job: String,
    pub provider: String,
    pub outputs: Vec<String>,
    pub manifest_path: String,
    pub artifacts: Vec<ThreadArtifact>,
}

pub fn validate_pack(pack: &LaunchPack) -> Result<()> {
    if pack.schema_version != 1 {
        bail!(
            "unsupported schema_version {} (expected 1)",
            pack.schema_version
        );
    }
    match pack.job.as_str() {
        "image" | "video" => {}
        other => bail!("unsupported job `{other}` (expected `image` or `video`)"),
    }
    if pack.job == "image" && pack.prompt.trim().is_empty() && pack.title.trim().is_empty() {
        bail!("image job needs `prompt` or `title`");
    }
    Ok(())
}

pub async fn run_pack(spec_path: &Path, out_dir: &Path) -> Result<LaunchManifest> {
    let raw = std::fs::read_to_string(spec_path)
        .with_context(|| format!("cannot read launch pack {}", spec_path.display()))?;
    let pack: LaunchPack = serde_json::from_str(&raw).context("invalid launch_pack.json")?;
    validate_pack(&pack)?;
    std::fs::create_dir_all(out_dir)?;

    let (provider, artifacts) = match pack.job.as_str() {
        "image" => run_image(&pack, out_dir).await?,
        "video" => run_video(&pack, out_dir).await?,
        _ => unreachable!(),
    };

    let manifest_path = out_dir.join("manifest.json");
    let manifest = LaunchManifest {
        schema_version: 1,
        job: pack.job.clone(),
        provider,
        outputs: artifacts.iter().map(|a| a.path.clone()).collect(),
        manifest_path: manifest_path.to_string_lossy().into_owned(),
        artifacts,
    };
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;
    Ok(manifest)
}

async fn run_image(
    pack: &LaunchPack,
    out_dir: &Path,
) -> Result<(String, Vec<ThreadArtifact>)> {
    let provider = pack
        .provider
        .as_deref()
        .unwrap_or("auto")
        .trim()
        .to_ascii_lowercase();
    let prompt = if pack.prompt.trim().is_empty() {
        &pack.title
    } else {
        &pack.prompt
    };
    let confirm = matches!(provider.as_str(), "local" | "local_svg" | "svg");
    let confirm_fallback = confirm || pack.provider.is_none();
    let res = if provider == "cloudflare" {
        generate_cloudflare_flux_image(prompt, out_dir).await
    } else if provider == "pollinations" {
        generate_pollinations_flux_image(prompt, pack.width.unwrap_or(1280), pack.height.unwrap_or(720), out_dir).await
    } else if confirm_fallback {
        generate_local_brand_svg_image(prompt, out_dir)
    } else {
        match generate_pollinations_flux_image(prompt, 1280, 720, out_dir).await {
            Ok(r) => Ok(r),
            Err(_) => generate_local_brand_svg_image(prompt, out_dir),
        }
    };
    let res = match res {
        Ok(r) => r,
        Err(err) if !confirm => {
            let fallback = generate_local_brand_svg_image(prompt, out_dir)?;
            return Ok((
                format!("{} (fallback after {err})", fallback.model),
                vec![artifact(&fallback, "image", &pack.title, out_dir)],
            ));
        }
        Err(err) => return Err(err),
    };
    let _ = ImageGenProvider::LocalBrandSvg;
    let _ = ThumbnailSpec {
        title: pack.title.clone(),
        subtitle: pack.subtitle.clone(),
        badge: pack.badge.clone(),
        width: 1,
        height: 1,
    };
    let _ = AspectPreset::Landscape16x9;
    Ok((
        res.model.clone(),
        vec![artifact(&res, "image", &pack.title, out_dir)],
    ))
}

fn artifact(
    res: &crate::studio::gemini_image::NanoBananaResult,
    kind: &str,
    title: &str,
    out_dir: &Path,
) -> ThreadArtifact {
    let rel = res
        .path
        .strip_prefix(out_dir)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| res.path.to_string_lossy().into_owned());
    ThreadArtifact {
        id: uuid::Uuid::new_v4().to_string(),
        thread_id: "quel-studio".into(),
        path: rel,
        kind: kind.into(),
        prompt: title.into(),
        style_type: "launch-pack".into(),
        provider: res.model.clone(),
        parent_artifact_id: None,
        created_at: chrono::Utc::now().timestamp(),
    }
}

async fn run_video(
    pack: &LaunchPack,
    out_dir: &Path,
) -> Result<(String, Vec<ThreadArtifact>)> {
    // H.264 with yuv420p needs even dimensions.
    let width = (pack.width.unwrap_or(1280).max(2)) & !1;
    let height = (pack.height.unwrap_or(720).max(2)) & !1;
    let fps = pack.fps.unwrap_or(30);
    let duration = pack.duration_secs.unwrap_or(4.0);
    let scenes = if pack.scenes.is_empty() {
        vec![
            LaunchScene {
                title: if pack.title.trim().is_empty() {
                    "Quel Studio".into()
                } else {
                    pack.title.clone()
                },
                subtitle: if pack.subtitle.trim().is_empty() {
                    pack.prompt.clone()
                } else {
                    pack.subtitle.clone()
                },
                duration_secs: duration,
            },
        ]
    } else {
        pack.scenes.clone()
    };

    let frames_dir = out_dir.join("frames");
    std::fs::create_dir_all(&frames_dir)?;
    let mut frame_paths = Vec::new();
    for (idx, scene) in scenes.iter().enumerate() {
        let svg = generate_brand_svg(&ThumbnailSpec {
            title: scene.title.clone(),
            subtitle: scene.subtitle.clone(),
            badge: pack.badge.clone(),
            width,
            height,
        });
        let svg_path = frames_dir.join(format!("scene-{:02}.svg", idx + 1));
        std::fs::write(&svg_path, svg)?;
        let res = crate::studio::render_svg_string_to_png_exact(
            &std::fs::read_to_string(&svg_path)?,
            &frames_dir,
            &format!("scene-{:02}", idx + 1),
        )?;
        frame_paths.push((res.path, scene.duration_secs.max(0.5)));
    }

    let output = out_dir.join("launch-reel.mp4");
    let mut args: Vec<String> = vec!["-y".into()];
    for (path, dur) in &frame_paths {
        args.extend([
            "-loop".into(),
            "1".into(),
            "-t".into(),
            format!("{dur:.2}"),
            "-i".into(),
            path.to_string_lossy().into_owned(),
        ]);
    }
    let mut filter = String::new();
    for idx in 0..frame_paths.len() {
        filter.push_str(&format!("[{idx}:v]"));
    }
    filter.push_str(&format!(
        "concat=n={}:v=1:a=0[v];[v]fps={fps},format=yuv420p[out]",
        frame_paths.len()
    ));
    args.extend([
        "-filter_complex".into(),
        filter,
        "-map".into(),
        "[out]".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "ultrafast".into(),
        "-movflags".into(),
        "+faststart".into(),
        output.to_string_lossy().into_owned(),
    ]);
    let ffmpeg = crate::runtime::find_in_path("ffmpeg")
        .ok_or_else(|| anyhow::anyhow!("local `ffmpeg` CLI not found in PATH"))?;
    let status = tokio::process::Command::new(ffmpeg)
        .args(&args)
        .status()
        .await
        .context("failed to start ffmpeg")?;
    if !status.success() {
        bail!("ffmpeg failed with status {status}");
    }
    let meta = std::fs::metadata(&output)?;
    if meta.len() == 0 {
        bail!("ffmpeg produced an empty MP4");
    }
    let path_str = output.to_string_lossy().into_owned();
    let art = ThreadArtifact {
        id: uuid::Uuid::new_v4().to_string(),
        thread_id: "quel-studio".into(),
        path: path_str,
        kind: "video".into(),
        prompt: pack.prompt.clone(),
        style_type: "local-storyboard".into(),
        provider: "local/ffmpeg-storyboard".into(),
        parent_artifact_id: None,
        created_at: chrono::Utc::now().timestamp(),
    };
    Ok(("local/ffmpeg-storyboard".into(), vec![art]))
}

pub fn default_out_dir() -> PathBuf {
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".quel/media/studio")
}
