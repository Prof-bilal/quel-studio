//! Presenter mode talking-avatar BYOK providers + local A-roll resolution.
//!
//! The `presenter` mode uses a real webcam/phone clip in `shots/` by default.
//! When no clip exists, a BYOK talking-avatar provider can generate one
//! (fal.ai Avatar 6 Turbo, HeyGen, or Magic Hour). Missing keys fail clearly;
//! no silent fallback.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AvatarProvider {
    FalAvatar6Turbo,
    HeyGen,
    MagicHour,
}

impl AvatarProvider {
    pub const ALL: &'static [AvatarProvider] = &[
        AvatarProvider::FalAvatar6Turbo,
        AvatarProvider::HeyGen,
        AvatarProvider::MagicHour,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::FalAvatar6Turbo => "fal_avatar_6_turbo",
            Self::HeyGen => "heygen",
            Self::MagicHour => "magic_hour",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FalAvatar6Turbo => "fal.ai Avatar 6 Turbo (BYOK fal key)",
            Self::HeyGen => "HeyGen talking avatar (BYOK HeyGen key)",
            Self::MagicHour => "Magic Hour talking avatar (BYOK Magic Hour key)",
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "fal_avatar_6_turbo" | "fal_avatar" | "avatar_6_turbo" | "fal" => {
                Some(Self::FalAvatar6Turbo)
            }
            "heygen" => Some(Self::HeyGen),
            "magic_hour" | "magichour" => Some(Self::MagicHour),
            _ => None,
        }
    }

    pub fn required_env(self) -> &'static str {
        match self {
            Self::FalAvatar6Turbo => "FAL_API_KEY",
            Self::HeyGen => "HEYGEN_API_KEY",
            Self::MagicHour => "MAGIC_HOUR_API_KEY",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AvatarRequest {
    /// Script/voice text for the avatar.
    pub script: String,
    /// Optional local A-roll image (portrait) or audio reference.
    pub reference_image: Option<PathBuf>,
    pub audio_path: Option<PathBuf>,
    pub out_dir: PathBuf,
}

/// Resolve presenter A-roll media from `shots/` (scene override, `presenter.*`,
/// or any video/image whose id starts with `presenter`).
pub fn resolve_presenter_media(shots_dir: &Path, override_rel: Option<&str>) -> Option<PathBuf> {
    if let Some(rel) = override_rel.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(rel);
        let resolved = if p.is_absolute() { p } else { shots_dir.join(p) };
        if resolved.is_file() {
            return Some(resolved);
        }
    }
    let entries = std::fs::read_dir(shots_dir).ok()?;
    let mut matches: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            let is_media = matches!(
                ext.as_deref(),
                Some("mp4" | "mov" | "webm" | "png" | "jpg" | "jpeg" | "webp")
            );
            if !is_media {
                return false;
            }
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            stem == "presenter" || stem.starts_with("presenter-") || stem.starts_with("presenter_")
        })
        .collect();
    matches.sort();
    matches.into_iter().next()
}

/// Generate a talking-avatar clip through a BYOK provider. Without a key this
/// returns a clear setup error; no silent fallback is used.
pub async fn generate_talking_avatar(
    provider: AvatarProvider,
    req: &AvatarRequest,
) -> Result<PathBuf> {
    let key = std::env::var(provider.required_env())
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .with_context(|| {
            format!(
                "{} is not configured. Set {} (BYOK) or drop a presenter clip in shots/presenter.mp4.",
                provider.label(),
                provider.required_env()
            )
        })?;
    if req.script.trim().is_empty() {
        bail!("talking-avatar request needs a non-empty script");
    }
    std::fs::create_dir_all(&req.out_dir)?;
    let client = crate::http::shared_http_client();
    match provider {
        AvatarProvider::FalAvatar6Turbo => {
            let image = req
                .reference_image
                .as_deref()
                .map(|p| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, std::fs::read(p).unwrap_or_default()))
                .map(|b64| format!("data:image/png;base64,{b64}"))
                .unwrap_or_default();
            let resp = client
                .post("https://fal.run/fal-ai/avatar/6/turbo")
                .timeout(Duration::from_secs(180))
                .header("Authorization", format!("Key {key}"))
                .json(&serde_json::json!({
                    "text": req.script,
                    "image_url": image,
                    "audio_url": req.audio_path.as_ref().map(|p| p.display().to_string()),
                }))
                .send()
                .await
                .context("failed calling fal.ai Avatar 6 Turbo")?;
            let status = resp.status();
            let val: serde_json::Value = resp.json().await.context("invalid fal.ai Avatar response")?;
            if !status.is_success() {
                bail!("fal.ai Avatar 6 Turbo error ({status}): {val}");
            }
            let url = val
                .pointer("/video/url")
                .or_else(|| val.get("video_url"))
                .and_then(|v| v.as_str())
                .context("fal.ai Avatar response missing video.url")?;
            let bytes = client
                .get(url)
                .timeout(Duration::from_secs(120))
                .send()
                .await
                .context("failed downloading fal.ai avatar video")?
                .bytes()
                .await?
                .to_vec();
            let out = req.out_dir.join("presenter.mp4");
            std::fs::write(&out, bytes)?;
            Ok(out)
        }
        AvatarProvider::HeyGen => {
            let resp = client
                .post("https://api.heygen.com/v2/video/generate")
                .timeout(Duration::from_secs(120))
                .header("x-api-key", key)
                .json(&serde_json::json!({
                    "video_inputs": [{
                        "character": {"type": "avatar", "avatar_id": "default"},
                        "voice": {"type": "text", "input_text": req.script}
                    }]
                }))
                .send()
                .await
                .context("failed calling HeyGen")?;
            let status = resp.status();
            let val: serde_json::Value = resp.json().await.context("invalid HeyGen response")?;
            if !status.is_success() {
                bail!("HeyGen error ({status}): {val}");
            }
            let id = val
                .pointer("/data/video_id")
                .and_then(|v| v.as_str())
                .context("HeyGen response missing data.video_id")?;
            bail!(
                "HeyGen video job `{id}` created. Download it and save as {} (polling is done with your HeyGen account).",
                req.out_dir.join("presenter.mp4").display()
            )
        }
        AvatarProvider::MagicHour => {
            let resp = client
                .post("https://api.magichour.ai/v1/ai-avatar-video")
                .timeout(Duration::from_secs(120))
                .bearer_auth(&key)
                .json(&serde_json::json!({
                    "text": req.script,
                    "style": {"name": "Quel presenter"},
                }))
                .send()
                .await
                .context("failed calling Magic Hour")?;
            let status = resp.status();
            let val: serde_json::Value = resp.json().await.context("invalid Magic Hour response")?;
            if !status.is_success() {
                bail!("Magic Hour error ({status}): {val}");
            }
            let url = val
                .get("download_url")
                .or_else(|| val.get("url"))
                .and_then(|v| v.as_str());
            if let Some(url) = url {
                let bytes = client
                    .get(url)
                    .timeout(Duration::from_secs(120))
                    .send()
                    .await?
                    .bytes()
                    .await?
                    .to_vec();
                let out = req.out_dir.join("presenter.mp4");
                std::fs::write(&out, bytes)?;
                Ok(out)
            } else {
                bail!(
                    "Magic Hour job created but no download URL yet. Set MAGIC_HOUR_API_KEY and poll the job, or drop shots/presenter.mp4."
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presenter_media_lookup_prefers_explicit_then_shots() {
        let tmp = std::env::temp_dir().join(format!("quel-presenter-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("presenter-clip.mp4"), b"x").unwrap();
        let found = resolve_presenter_media(&tmp, None).unwrap();
        assert_eq!(found.file_name().unwrap(), "presenter-clip.mp4");
        std::fs::write(tmp.join("custom.png"), b"x").unwrap();
        let explicit = resolve_presenter_media(&tmp, Some("custom.png")).unwrap();
        assert_eq!(explicit.file_name().unwrap(), "custom.png");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn avatar_without_key_fails_clearly() {
        let req = AvatarRequest {
            script: "Hello".into(),
            reference_image: None,
            audio_path: None,
            out_dir: std::env::temp_dir().join("quel-avatar-test"),
        };
        for provider in AvatarProvider::ALL {
            // Skip if the developer happens to have the key set.
            if std::env::var(provider.required_env()).is_ok() {
                continue;
            }
            let err = generate_talking_avatar(*provider, &req).await.unwrap_err();
            let msg = format!("{err:#}");
            assert!(msg.contains("not configured"), "{msg}");
            assert!(msg.contains(provider.required_env()), "{msg}");
        }
    }
}
