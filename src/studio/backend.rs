use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

/// Single canonical commercial-safety blocklist shared by `StudioRouter` and all Studio drivers:
/// forbids non-commercial (NC) weights, geo-restricted video weights, InsightFace-NC face adapters,
/// and ToS-violating browser DOM scrapers.
pub const COMMERCIAL_BLOCKED_MODEL_PATTERNS: &[&str] = &[
    "flux.2-klein-9b",
    "flux-2-klein-9b",
    "flux.2 [klein] 9b",
    "flux.2-dev",
    "flux-2-dev",
    "flux.1-dev",
    "flux-1-dev",
    "insightface",
    "pulid",
    "instantid",
    "ip-adapter-faceid",
    "f5-tts",
    "coqui",
    "xtts-v2",
    "xtts_v2",
    "wav2lip",
    "sonic",
    "hunyuanvideo-1.5",
    "hunyuanvideo",
    "gemini.google.com",
    "chatgpt.com",
    "dom-scraper",
];

/// Models requiring explicit `ConditionalCommercial` opt-in.
pub const CONDITIONAL_COMMERCIAL_PATTERNS: &[&str] = &["ltx-2.5", "ltx2.5", "ltx_2.5"];

/// Routing tier for `/dev-studio` media generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StudioTier {
    /// Strict $0 commercial-safe stack (Cloudflare -> Colab CLI -> Local).
    FreeTier,
    /// Official BYO-key / OAuth Pro APIs (Higgsfield, Gemini Nano Banana 3).
    PaidPro,
    /// Try PaidPro first when configured, then auto-cascade to Cloudflare -> Colab CLI -> Local.
    #[default]
    AutoFallback,
}

/// Commercial license classification enforced by `StudioRouter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LicenseClass {
    /// Apache-2.0, MIT, OpenRAIL++, or commercial paid API output.
    CommercialSafe,
    /// Requires explicit user opt-in (e.g. `LTX-2.5` revenue/attribution threshold).
    ConditionalCommercial,
    /// Strictly non-commercial weights (blocked by default in `FreeTier` / `AutoFallback`).
    NonCommercialOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaKind {
    Image,
    CharacterConsistentImage,
    Video,
    AvatarLipSync,
    VoiceoverTts,
    Captions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ResolutionPreset {
    #[default]
    Res1K,
    Res2K,
    Res4K,
}

impl ResolutionPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Res1K => "1K",
            Self::Res2K => "2K",
            Self::Res4K => "4K",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaRequest {
    pub kind: MediaKind,
    pub prompt: String,
    pub model: Option<String>,
    pub width: u32,
    pub height: u32,
    pub resolution: ResolutionPreset,
    pub alpha_transparency: bool,
    pub layer_decomposition: bool,
    pub reference_images: Vec<PathBuf>,
    pub seed: Option<u64>,
    pub voice: Option<String>,
    pub audio_path: Option<PathBuf>,
    pub output_path: PathBuf,
}

impl MediaRequest {
    pub fn image(prompt: impl Into<String>, output_path: PathBuf) -> Self {
        Self {
            kind: MediaKind::Image,
            prompt: prompt.into(),
            model: None,
            width: 1280,
            height: 720,
            resolution: ResolutionPreset::Res1K,
            alpha_transparency: false,
            layer_decomposition: false,
            reference_images: Vec::new(),
            seed: None,
            voice: None,
            audio_path: None,
            output_path,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaOutput {
    pub path: PathBuf,
    pub provider: String,
    pub model: String,
    pub tier: StudioTier,
    pub license: LicenseClass,
    pub est_cost_usd: f64,
    pub notes: String,
}

#[derive(Debug, Clone, Copy)]
pub struct StudioModelEntry {
    pub id: &'static str,
    pub provider: &'static str,
    pub kind: MediaKind,
    pub tier: StudioTier,
    pub license: LicenseClass,
    pub license_spdx: &'static str,
    pub quota_note: &'static str,
}

#[derive(Debug, Error)]
pub enum MediaBackendError {
    #[error("quota exhausted on `{provider}` (HTTP {status}): {detail}")]
    QuotaExhausted {
        provider: String,
        status: u16,
        detail: String,
    },
    #[error("authentication missing for `{provider}`: {hint}")]
    AuthMissing { provider: String, hint: String },
    #[error("blocked non-commercial model `{model}` ({class:?}): {reason}")]
    LicenseBlocked {
        model: String,
        class: LicenseClass,
        reason: String,
    },
    #[error("conditional commercial opt-in required for `{model}`: {reason}")]
    ConditionalOptInRequired { model: String, reason: String },
    #[error("provider `{provider}` does not support `{kind:?}`")]
    UnsupportedCapability { provider: String, kind: MediaKind },
    #[error("media provider failure: {0}")]
    ProviderFailure(String),
}

impl MediaBackendError {
    /// Returns true if `StudioRouter` should auto-cascade to the next backend.
    pub fn should_cascade(&self) -> bool {
        matches!(
            self,
            Self::QuotaExhausted { .. }
                | Self::AuthMissing { .. }
                | Self::UnsupportedCapability { .. }
        )
    }
}

#[async_trait]
pub trait MediaBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn tier(&self) -> StudioTier;
    fn supported_kinds(&self) -> &'static [MediaKind];
    fn catalog(&self) -> &'static [StudioModelEntry];
    async fn generate(&self, req: &MediaRequest) -> Result<MediaOutput, MediaBackendError>;
}
