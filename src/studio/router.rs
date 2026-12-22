pub use crate::studio::backend::CONDITIONAL_COMMERCIAL_PATTERNS;
use crate::studio::backend::{
    COMMERCIAL_BLOCKED_MODEL_PATTERNS, LicenseClass, MediaBackend, MediaBackendError, MediaOutput,
    MediaRequest, StudioTier,
};
use crate::studio::providers::{
    CloudflareStudioBackend, ColabCliStudioBackend, GeminiStudioBackend, HiggsfieldBackend,
    LocalStudioBackend,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Canonical non-commercial weight trap patterns (re-exported from `studio::backend`).
pub const NON_COMMERCIAL_WEIGHT_TRAPS: &[&str] = COMMERCIAL_BLOCKED_MODEL_PATTERNS;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioRouterConfig {
    pub tier: StudioTier,
    /// Must be explicitly enabled by the user to allow `ConditionalCommercial` models (e.g. `LTX-2.5`).
    pub allow_conditional_commercial: bool,
}

impl Default for StudioRouterConfig {
    fn default() -> Self {
        Self {
            tier: StudioTier::AutoFallback,
            allow_conditional_commercial: false,
        }
    }
}

/// Classify a model identifier into `CommercialSafe`, `ConditionalCommercial`, or `NonCommercialOnly`.
pub fn classify_model_license(model_id: &str) -> LicenseClass {
    let lower = model_id.to_lowercase();
    if NON_COMMERCIAL_WEIGHT_TRAPS
        .iter()
        .any(|pat| lower.contains(pat))
    {
        return LicenseClass::NonCommercialOnly;
    }
    if CONDITIONAL_COMMERCIAL_PATTERNS
        .iter()
        .any(|pat| lower.contains(pat))
    {
        return LicenseClass::ConditionalCommercial;
    }
    LicenseClass::CommercialSafe
}

/// Unified `/dev-studio` media router enforcing commercial-safe license guardrails and
/// automatic `PaidPro -> Cloudflare -> ColabCLI -> LocalBackend` cascading.
pub struct StudioRouter {
    pub config: StudioRouterConfig,
    backends: Vec<Arc<dyn MediaBackend>>,
}

impl StudioRouter {
    /// Build the default production router ordered:
    /// `PaidPro (Higgsfield, Gemini)` -> `Cloudflare` -> `ColabCLI` -> `LocalBackend`.
    pub fn new(config: StudioRouterConfig) -> Self {
        let backends: Vec<Arc<dyn MediaBackend>> = vec![
            Arc::new(HiggsfieldBackend::from_env()),
            Arc::new(GeminiStudioBackend::from_env()),
            Arc::new(CloudflareStudioBackend::from_env()),
            Arc::new(ColabCliStudioBackend),
            Arc::new(LocalStudioBackend),
        ];
        Self { config, backends }
    }

    /// Build a router with custom injected backends (used in unit tests or custom deployments).
    pub fn with_backends(config: StudioRouterConfig, backends: Vec<Arc<dyn MediaBackend>>) -> Self {
        Self { config, backends }
    }

    /// Enforce hard commercial-safe guardrails before dispatching any media request.
    pub fn check_model_license(&self, model_id: &str) -> Result<LicenseClass, MediaBackendError> {
        let class = classify_model_license(model_id);
        match class {
            LicenseClass::NonCommercialOnly => Err(MediaBackendError::LicenseBlocked {
                model: model_id.to_string(),
                class,
                reason: "Blocked non-commercial weight trap (use Apache-2.0/MIT alternatives such as FLUX.2-klein-4B, Kokoro-82M, Qwen3-TTS, or MuseTalk 1.5)".into(),
            }),
            LicenseClass::ConditionalCommercial => {
                if self.config.allow_conditional_commercial {
                    Ok(class)
                } else {
                    Err(MediaBackendError::ConditionalOptInRequired {
                        model: model_id.to_string(),
                        reason: "Model requires explicit ConditionalCommercial opt-in in StudioRouterConfig".into(),
                    })
                }
            }
            LicenseClass::CommercialSafe => Ok(class),
        }
    }

    fn backend_allowed_for_tier(&self, backend_tier: StudioTier) -> bool {
        match self.config.tier {
            StudioTier::FreeTier => backend_tier == StudioTier::FreeTier,
            StudioTier::PaidPro => backend_tier == StudioTier::PaidPro,
            StudioTier::AutoFallback => true,
        }
    }

    /// Dispatch a media request with hard license checks and automatic fallback cascade:
    /// `PaidPro` -> `Cloudflare` -> `ColabCLI` -> `LocalBackend` on `QuotaExhausted` (402/429)
    /// or `AuthMissing`.
    pub async fn generate(&self, req: &MediaRequest) -> Result<MediaOutput, MediaBackendError> {
        if let Some(model_id) = &req.model {
            self.check_model_license(model_id)?;
        }

        let mut last_err: Option<MediaBackendError> = None;
        for backend in &self.backends {
            if !self.backend_allowed_for_tier(backend.tier()) {
                continue;
            }
            if !backend.supported_kinds().contains(&req.kind) {
                continue;
            }
            match backend.generate(req).await {
                Ok(output) => return Ok(output),
                Err(err) if err.should_cascade() => {
                    last_err = Some(err);
                    continue;
                }
                Err(err) => return Err(err),
            }
        }

        Err(last_err.unwrap_or_else(|| {
            MediaBackendError::ProviderFailure(format!(
                "No eligible media backend available for {:?} in tier {:?}",
                req.kind, self.config.tier
            ))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::backend::{MediaKind, StudioModelEntry};
    use async_trait::async_trait;
    use std::path::PathBuf;

    struct MockBackend {
        name: &'static str,
        tier: StudioTier,
        fail_with: Option<u16>,
    }

    #[async_trait]
    impl MediaBackend for MockBackend {
        fn name(&self) -> &'static str {
            self.name
        }

        fn tier(&self) -> StudioTier {
            self.tier
        }

        fn supported_kinds(&self) -> &'static [MediaKind] {
            &[MediaKind::Image, MediaKind::Video]
        }

        fn catalog(&self) -> &'static [StudioModelEntry] {
            &[]
        }

        async fn generate(&self, req: &MediaRequest) -> Result<MediaOutput, MediaBackendError> {
            match self.fail_with {
                Some(status @ (402 | 429)) => Err(MediaBackendError::QuotaExhausted {
                    provider: self.name.into(),
                    status,
                    detail: "mock quota exhausted".into(),
                }),
                Some(401) => Err(MediaBackendError::AuthMissing {
                    provider: self.name.into(),
                    hint: "mock missing auth".into(),
                }),
                _ => Ok(MediaOutput {
                    path: req.output_path.clone(),
                    provider: self.name.into(),
                    model: format!("{}-default", self.name),
                    tier: self.tier,
                    license: LicenseClass::CommercialSafe,
                    est_cost_usd: if self.tier == StudioTier::PaidPro {
                        0.05
                    } else {
                        0.0
                    },
                    notes: "mock ok".into(),
                }),
            }
        }
    }

    #[tokio::test]
    async fn blocks_non_commercial_weight_traps_and_gates_ltx_2_5() {
        let router = StudioRouter::with_backends(
            StudioRouterConfig {
                tier: StudioTier::FreeTier,
                allow_conditional_commercial: false,
            },
            vec![Arc::new(MockBackend {
                name: "local",
                tier: StudioTier::FreeTier,
                fail_with: None,
            })],
        );

        for trap in [
            "black-forest-labs/FLUX.2-klein-9B",
            "black-forest-labs/FLUX.2-dev",
            "InsightFace/buffalo_l",
            "PuLID-FLUX",
            "InstantID",
            "SWivid/F5-TTS",
            "coqui/XTTS-v2",
            "Wav2Lip",
        ] {
            let mut req = MediaRequest::image("test", PathBuf::from("/tmp/out.png"));
            req.model = Some(trap.to_string());
            let err = router.generate(&req).await.expect_err("must block NC trap");
            assert!(
                matches!(
                    err,
                    MediaBackendError::LicenseBlocked {
                        class: LicenseClass::NonCommercialOnly,
                        ..
                    }
                ),
                "expected LicenseBlocked for `{trap}`, got {err:?}"
            );
        }

        // LTX-2.5 is blocked without opt-in
        let mut ltx_req = MediaRequest::image("video shot", PathBuf::from("/tmp/out.mp4"));
        ltx_req.kind = MediaKind::Video;
        ltx_req.model = Some("Lightricks/LTX-2.5".into());
        let err = router
            .generate(&ltx_req)
            .await
            .expect_err("must gate LTX-2.5");
        assert!(matches!(
            err,
            MediaBackendError::ConditionalOptInRequired { .. }
        ));

        // LTX-2.5 succeeds once ConditionalCommercial opt-in is explicitly enabled
        let opt_in_router = StudioRouter::with_backends(
            StudioRouterConfig {
                tier: StudioTier::FreeTier,
                allow_conditional_commercial: true,
            },
            vec![Arc::new(MockBackend {
                name: "colab-cli",
                tier: StudioTier::FreeTier,
                fail_with: None,
            })],
        );
        let out = opt_in_router
            .generate(&ltx_req)
            .await
            .expect("opt-in LTX-2.5 should pass");
        assert_eq!(out.provider, "colab-cli");
    }

    #[tokio::test]
    async fn cascades_from_paid_pro_to_free_tier_on_quota_exhausted_and_auth_missing() {
        let router = StudioRouter::with_backends(
            StudioRouterConfig {
                tier: StudioTier::AutoFallback,
                allow_conditional_commercial: false,
            },
            vec![
                Arc::new(MockBackend {
                    name: "higgsfield",
                    tier: StudioTier::PaidPro,
                    fail_with: Some(402),
                }),
                Arc::new(MockBackend {
                    name: "gemini",
                    tier: StudioTier::PaidPro,
                    fail_with: Some(429),
                }),
                Arc::new(MockBackend {
                    name: "cloudflare",
                    tier: StudioTier::FreeTier,
                    fail_with: Some(401),
                }),
                Arc::new(MockBackend {
                    name: "colab-cli",
                    tier: StudioTier::FreeTier,
                    fail_with: None,
                }),
            ],
        );

        let req = MediaRequest::image("product hero shot", PathBuf::from("/tmp/hero.png"));
        let out = router
            .generate(&req)
            .await
            .expect("should cascade to colab-cli");
        assert_eq!(out.provider, "colab-cli");
        assert_eq!(out.tier, StudioTier::FreeTier);
        assert_eq!(out.est_cost_usd, 0.0);
    }
}
