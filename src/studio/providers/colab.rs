use crate::studio::backend::{
    LicenseClass, MediaBackend, MediaBackendError, MediaKind, MediaOutput, MediaRequest,
    StudioModelEntry, StudioTier,
};
use crate::studio::drivers::{ColabGpuDriver, ColabGpuModel, ColabJobSpec};
use async_trait::async_trait;
use std::path::Path;
use tokio_util::sync::CancellationToken;

pub const COLAB_STUDIO_CATALOG: &[StudioModelEntry] = &[
    StudioModelEntry {
        id: "black-forest-labs/FLUX.2-klein-4B",
        provider: "colab-cli",
        kind: MediaKind::CharacterConsistentImage,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Apache-2.0",
        quota_note: "Free Colab T4 · multi-reference character consistency",
    },
    StudioModelEntry {
        id: "Tongyi-MAI/Z-Image-Turbo",
        provider: "colab-cli",
        kind: MediaKind::Image,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Apache-2.0",
        quota_note: "Free Colab T4 · fast photorealistic imagegen",
    },
    StudioModelEntry {
        id: "Wan-AI/Wan2.1-T2V-1.3B",
        provider: "colab-cli",
        kind: MediaKind::Video,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Apache-2.0",
        quota_note: "Free Colab T4 · text-to-video",
    },
    StudioModelEntry {
        id: "Wan-AI/Wan2.2-TI2V-5B",
        provider: "colab-cli",
        kind: MediaKind::Video,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Apache-2.0",
        quota_note: "Colab L4 · text+image-to-video",
    },
    StudioModelEntry {
        id: "MuseTalk-1.5",
        provider: "colab-cli",
        kind: MediaKind::AvatarLipSync,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "MIT",
        quota_note: "Free Colab T4 · 30fps+ real-time lip-sync",
    },
    StudioModelEntry {
        id: "LatentSync-1.5",
        provider: "colab-cli",
        kind: MediaKind::AvatarLipSync,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Apache-2.0/OpenRAIL++",
        quota_note: "Free Colab T4 · diffusion avatar lip-sync",
    },
    StudioModelEntry {
        id: "Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice",
        provider: "colab-cli",
        kind: MediaKind::VoiceoverTts,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Apache-2.0",
        quota_note: "Free Colab T4 · 3s voice cloning",
    },
    StudioModelEntry {
        id: "Lightricks/LTX-2.5",
        provider: "colab-cli",
        kind: MediaKind::Video,
        tier: StudioTier::FreeTier,
        license: LicenseClass::ConditionalCommercial,
        license_spdx: "LTX-Community-Conditional",
        quota_note: "Gated behind explicit ConditionalCommercial opt-in",
    },
];

#[derive(Default)]
pub struct ColabCliStudioBackend;

impl ColabCliStudioBackend {
    pub fn default_model_for_kind(kind: MediaKind) -> &'static str {
        match kind {
            MediaKind::CharacterConsistentImage => "black-forest-labs/FLUX.2-klein-4B",
            MediaKind::Image => "Tongyi-MAI/Z-Image-Turbo",
            MediaKind::Video => "Wan-AI/Wan2.1-T2V-1.3B",
            MediaKind::AvatarLipSync => "MuseTalk-1.5",
            MediaKind::VoiceoverTts => "Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice",
            MediaKind::Captions => "openai/whisper-large-v3-turbo",
        }
    }

    pub(crate) fn resolve_colab_gpu_model(model: Option<&str>, kind: MediaKind) -> ColabGpuModel {
        let target = model
            .unwrap_or_else(|| Self::default_model_for_kind(kind))
            .to_ascii_lowercase();
        if target.contains("flux") {
            ColabGpuModel::Flux2Klein4B
        } else if target.contains("z-image") {
            ColabGpuModel::ZImageTurbo
        } else if target.contains("omnigen") {
            ColabGpuModel::OmniGen2
        } else if target.contains("qwen-image-edit") {
            ColabGpuModel::QwenImageEdit2511
        } else if target.contains("wan2.2") {
            ColabGpuModel::Wan22Ti2v5B
        } else if target.contains("wan2.1") || target.contains("wan") {
            ColabGpuModel::Wan21T2v1_3B
        } else if target.contains("ltx") {
            ColabGpuModel::Ltx25
        } else if target.contains("kokoro") {
            ColabGpuModel::Kokoro82M
        } else if target.contains("qwen3-tts") || target.contains("tts") {
            ColabGpuModel::Qwen3Tts
        } else if target.contains("latentsync") {
            ColabGpuModel::LatentSync16
        } else if target.contains("echomimic") {
            ColabGpuModel::EchoMimicV2
        } else if target.contains("musetalk") {
            ColabGpuModel::MuseTalk15
        } else {
            match kind {
                MediaKind::CharacterConsistentImage => ColabGpuModel::Flux2Klein4B,
                MediaKind::Image => ColabGpuModel::ZImageTurbo,
                MediaKind::Video => ColabGpuModel::Wan21T2v1_3B,
                MediaKind::AvatarLipSync => ColabGpuModel::MuseTalk15,
                MediaKind::VoiceoverTts => ColabGpuModel::Qwen3Tts,
                MediaKind::Captions => ColabGpuModel::ZImageTurbo,
            }
        }
    }
}

#[async_trait]
impl MediaBackend for ColabCliStudioBackend {
    fn name(&self) -> &'static str {
        "colab-cli"
    }

    fn tier(&self) -> StudioTier {
        StudioTier::FreeTier
    }

    fn supported_kinds(&self) -> &'static [MediaKind] {
        &[
            MediaKind::Image,
            MediaKind::CharacterConsistentImage,
            MediaKind::Video,
            MediaKind::AvatarLipSync,
            MediaKind::VoiceoverTts,
        ]
    }

    fn catalog(&self) -> &'static [StudioModelEntry] {
        COLAB_STUDIO_CATALOG
    }

    async fn generate(&self, req: &MediaRequest) -> Result<MediaOutput, MediaBackendError> {
        if !self.supported_kinds().contains(&req.kind) {
            return Err(MediaBackendError::UnsupportedCapability {
                provider: self.name().into(),
                kind: req.kind,
            });
        }
        if crate::runtime::find_in_path("colab").is_none() {
            return Err(MediaBackendError::AuthMissing {
                provider: self.name().into(),
                hint: "Install `google-colab-cli` & run `colab login` in `/connect`".into(),
            });
        }
        let gpu_model = Self::resolve_colab_gpu_model(req.model.as_deref(), req.kind);
        let model = req
            .model
            .clone()
            .unwrap_or_else(|| gpu_model.repo_id().to_string());
        let spec = ColabJobSpec {
            model: gpu_model,
            prompt: req.prompt.clone(),
            reference_paths: req.reference_images.clone(),
            voice_ref_wav: req.audio_path.clone(),
            output_path: req.output_path.clone(),
        };
        let work_dir = req
            .output_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".colab-jobs");

        let driver = ColabGpuDriver::default();
        if let Err(err) = driver
            .run_job(&spec, &work_dir, CancellationToken::new())
            .await
        {
            let msg = err.to_string();
            if msg.contains("429")
                || msg.contains("quota")
                || msg.contains("GPU limit")
                || msg.contains("Semaphore")
            {
                return Err(MediaBackendError::QuotaExhausted {
                    provider: self.name().into(),
                    status: 429,
                    detail: msg,
                });
            }
            return Err(MediaBackendError::ProviderFailure(msg));
        }

        Ok(MediaOutput {
            path: req.output_path.clone(),
            provider: self.name().into(),
            model,
            tier: StudioTier::FreeTier,
            license: LicenseClass::CommercialSafe,
            est_cost_usd: 0.0,
            notes: "Generated at $0 via BYO Colab CLI GPU".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn colab_studio_backend_maps_models_and_delegates_to_colab_gpu_driver_script() {
        assert_eq!(
            ColabCliStudioBackend::resolve_colab_gpu_model(None, MediaKind::Image),
            ColabGpuModel::ZImageTurbo
        );
        assert_eq!(
            ColabCliStudioBackend::resolve_colab_gpu_model(
                Some("Wan-AI/Wan2.2-TI2V-5B"),
                MediaKind::Video
            ),
            ColabGpuModel::Wan22Ti2v5B
        );
        let spec = ColabJobSpec {
            model: ColabCliStudioBackend::resolve_colab_gpu_model(
                Some("black-forest-labs/FLUX.2-klein-4B"),
                MediaKind::CharacterConsistentImage,
            ),
            prompt: "studio portrait".into(),
            reference_paths: vec![],
            voice_ref_wav: None,
            output_path: PathBuf::from("out.png"),
        };
        let script = ColabGpuDriver::generate_runner_script(&spec).unwrap();
        assert!(script.contains("black-forest-labs/FLUX.2-klein-4B"));
        assert!(script.contains("studio portrait"));
    }
}
