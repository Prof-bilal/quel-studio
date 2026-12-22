use crate::studio::backend::{
    LicenseClass, MediaBackend, MediaBackendError, MediaKind, MediaOutput, MediaRequest,
    StudioModelEntry, StudioTier,
};
use crate::studio::{ThumbnailSpec, generate_brand_svg};
use async_trait::async_trait;

pub const LOCAL_STUDIO_CATALOG: &[StudioModelEntry] = &[
    StudioModelEntry {
        id: "local-brand-svg",
        provider: "local",
        kind: MediaKind::Image,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "AGPL-3.0-only",
        quota_note: "$0 instant pure-Rust SVG brand cards",
    },
    StudioModelEntry {
        id: "ffmpeg-ken-burns-2.5d",
        provider: "local",
        kind: MediaKind::Video,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "External-CLI",
        quota_note: "$0 instant local FFmpeg 2.5D Ken Burns + xfade transitions",
    },
    StudioModelEntry {
        id: "kokoro-82m",
        provider: "local",
        kind: MediaKind::VoiceoverTts,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Apache-2.0",
        quota_note: "Local CPU ~550 MB RAM, $0 offline TTS",
    },
    StudioModelEntry {
        id: "edge-tts",
        provider: "local",
        kind: MediaKind::VoiceoverTts,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "MIT-CLI",
        quota_note: "Fallback $0 neural TTS CLI",
    },
];

#[derive(Default)]
pub struct LocalStudioBackend;

#[async_trait]
impl MediaBackend for LocalStudioBackend {
    fn name(&self) -> &'static str {
        "local"
    }

    fn tier(&self) -> StudioTier {
        StudioTier::FreeTier
    }

    fn supported_kinds(&self) -> &'static [MediaKind] {
        &[
            MediaKind::Image,
            MediaKind::CharacterConsistentImage,
            MediaKind::Video,
            MediaKind::VoiceoverTts,
        ]
    }

    fn catalog(&self) -> &'static [StudioModelEntry] {
        LOCAL_STUDIO_CATALOG
    }

    async fn generate(&self, req: &MediaRequest) -> Result<MediaOutput, MediaBackendError> {
        match req.kind {
            MediaKind::Image | MediaKind::CharacterConsistentImage => {
                let title: String = req.prompt.chars().take(42).collect();
                let svg = generate_brand_svg(&ThumbnailSpec {
                    title,
                    subtitle: "Quel /dev-studio · $0 Local Brand Card".into(),
                    badge: "STUDIO".into(),
                    width: req.width.max(320),
                    height: req.height.max(180),
                });
                let out_path = if req.output_path.extension().is_none() {
                    req.output_path.with_extension("svg")
                } else {
                    req.output_path.clone()
                };
                if let Some(parent) = out_path.parent() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }
                tokio::fs::write(&out_path, svg)
                    .await
                    .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
                Ok(MediaOutput {
                    path: out_path,
                    provider: self.name().into(),
                    model: "local-brand-svg".into(),
                    tier: StudioTier::FreeTier,
                    license: LicenseClass::CommercialSafe,
                    est_cost_usd: 0.0,
                    notes: "Rendered locally in pure Rust ($0)".into(),
                })
            }
            MediaKind::Video => {
                let Some(ffmpeg) = crate::runtime::find_in_path("ffmpeg") else {
                    return Err(MediaBackendError::ProviderFailure(
                        "external `ffmpeg` CLI not found in PATH".into(),
                    ));
                };
                let Some(src_img) = req.reference_images.first() else {
                    return Err(MediaBackendError::ProviderFailure(
                        "local FFmpeg Ken Burns requires at least 1 reference image".into(),
                    ));
                };
                let args = crate::studio::build_ken_burns_ffmpeg_args(
                    src_img,
                    &req.output_path,
                    5.0,
                    req.width.max(320),
                    req.height.max(180),
                    30,
                    "zoom-in",
                );
                if let Some(parent) = req.output_path.parent() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }
                let out = tokio::process::Command::new(ffmpeg)
                    .args(&args)
                    .output()
                    .await
                    .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
                if !out.status.success() {
                    return Err(MediaBackendError::ProviderFailure(
                        String::from_utf8_lossy(&out.stderr).trim().to_string(),
                    ));
                }
                Ok(MediaOutput {
                    path: req.output_path.clone(),
                    provider: self.name().into(),
                    model: "ffmpeg-ken-burns-2.5d".into(),
                    tier: StudioTier::FreeTier,
                    license: LicenseClass::CommercialSafe,
                    est_cost_usd: 0.0,
                    notes: "Rendered locally via external FFmpeg 2.5D Ken Burns ($0)".into(),
                })
            }
            MediaKind::VoiceoverTts => {
                let engine = crate::studio::detect_best_tts_engine();
                if let Some(kokoro) = crate::runtime::find_in_path("kokoro-tts") {
                    let out = tokio::process::Command::new(kokoro)
                        .args([
                            "--text",
                            &req.prompt,
                            "--output",
                            &req.output_path.to_string_lossy(),
                        ])
                        .output()
                        .await
                        .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
                    if out.status.success() {
                        return Ok(MediaOutput {
                            path: req.output_path.clone(),
                            provider: self.name().into(),
                            model: "kokoro-82m".into(),
                            tier: StudioTier::FreeTier,
                            license: LicenseClass::CommercialSafe,
                            est_cost_usd: 0.0,
                            notes: "Synthesized locally via Kokoro-82M (Apache-2.0, $0)".into(),
                        });
                    }
                }
                if let Some(edge) = crate::runtime::find_in_path("edge-tts") {
                    let voice = req.voice.as_deref().unwrap_or("en-US-AndrewNeural");
                    let out = tokio::process::Command::new(edge)
                        .args([
                            "--voice",
                            voice,
                            "--text",
                            &req.prompt,
                            "--write-media",
                            &req.output_path.to_string_lossy(),
                        ])
                        .output()
                        .await
                        .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
                    if out.status.success() {
                        return Ok(MediaOutput {
                            path: req.output_path.clone(),
                            provider: self.name().into(),
                            model: "edge-tts".into(),
                            tier: StudioTier::FreeTier,
                            license: LicenseClass::CommercialSafe,
                            est_cost_usd: 0.0,
                            notes: "Synthesized via edge-tts fallback ($0)".into(),
                        });
                    }
                }
                Err(MediaBackendError::ProviderFailure(format!(
                    "No local TTS binary available (detected engine: {engine:?})"
                )))
            }
            MediaKind::AvatarLipSync | MediaKind::Captions => {
                Err(MediaBackendError::UnsupportedCapability {
                    provider: self.name().into(),
                    kind: req.kind,
                })
            }
        }
    }
}
