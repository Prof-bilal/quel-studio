use crate::studio::backend::{
    LicenseClass, MediaBackend, MediaBackendError, MediaKind, MediaOutput, MediaRequest,
    StudioModelEntry, StudioTier,
};
use crate::studio::drivers::{CloudflareModel, CloudflareWorkersAiDriver};
use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{Value, json};
use std::time::Duration;

pub const CLOUDFLARE_STUDIO_CATALOG: &[StudioModelEntry] = &[
    StudioModelEntry {
        id: "@cf/black-forest-labs/flux-2-klein-4b",
        provider: "cloudflare",
        kind: MediaKind::CharacterConsistentImage,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Apache-2.0",
        quota_note: "~95 images/day free (10k Neurons/day, multi-ref editing)",
    },
    StudioModelEntry {
        id: "@cf/black-forest-labs/flux-1-schnell",
        provider: "cloudflare",
        kind: MediaKind::Image,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Apache-2.0",
        quota_note: "~173 images/day free (10k Neurons/day)",
    },
    StudioModelEntry {
        id: "@cf/myshell-ai/melotts",
        provider: "cloudflare",
        kind: MediaKind::VoiceoverTts,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "MIT",
        quota_note: "~536 min/day free TTS",
    },
    StudioModelEntry {
        id: "@cf/openai/whisper-large-v3-turbo",
        provider: "cloudflare",
        kind: MediaKind::Captions,
        tier: StudioTier::FreeTier,
        license: LicenseClass::CommercialSafe,
        license_spdx: "MIT",
        quota_note: "Free daily Whisper transcription for captions",
    },
];

pub struct CloudflareStudioBackend {
    pub account_id: Option<String>,
    pub api_token: Option<String>,
}

impl Default for CloudflareStudioBackend {
    fn default() -> Self {
        Self::from_env()
    }
}

impl CloudflareStudioBackend {
    pub fn from_env() -> Self {
        Self {
            account_id: std::env::var("CLOUDFLARE_ACCOUNT_ID")
                .or_else(|_| std::env::var("CF_ACCOUNT_ID"))
                .ok()
                .filter(|s| !s.trim().is_empty()),
            api_token: std::env::var("CLOUDFLARE_API_TOKEN")
                .or_else(|_| std::env::var("CF_API_TOKEN"))
                .ok()
                .filter(|s| !s.trim().is_empty()),
        }
    }

    pub fn default_model_for_kind(kind: MediaKind) -> &'static str {
        match kind {
            MediaKind::CharacterConsistentImage => "@cf/black-forest-labs/flux-2-klein-4b",
            MediaKind::Image => "@cf/black-forest-labs/flux-2-klein-4b",
            MediaKind::VoiceoverTts => "@cf/myshell-ai/melotts",
            MediaKind::Captions => "@cf/openai/whisper-large-v3-turbo",
            _ => "@cf/black-forest-labs/flux-1-schnell",
        }
    }

    pub(crate) fn resolve_driver_model(model: &str, kind: MediaKind) -> CloudflareModel {
        if model.contains("flux-1-schnell") {
            CloudflareModel::Flux1Schnell
        } else if model.contains("flux-2-klein")
            || matches!(kind, MediaKind::CharacterConsistentImage)
        {
            CloudflareModel::Flux2Klein4B
        } else {
            CloudflareModel::Flux1Schnell
        }
    }

    pub(crate) fn decode_cloudflare_image_json(
        payload: &Value,
    ) -> Result<Vec<u8>, MediaBackendError> {
        let img_b64 = payload
            .pointer("/result/image")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                MediaBackendError::ProviderFailure(
                    "Cloudflare Workers AI response missing `/result/image` base64".into(),
                )
            })?;
        base64::engine::general_purpose::STANDARD
            .decode(img_b64)
            .map_err(|e| {
                MediaBackendError::ProviderFailure(format!(
                    "failed decoding Cloudflare `/result/image` base64: {e}"
                ))
            })
    }
}

#[async_trait]
impl MediaBackend for CloudflareStudioBackend {
    fn name(&self) -> &'static str {
        "cloudflare"
    }

    fn tier(&self) -> StudioTier {
        StudioTier::FreeTier
    }

    fn supported_kinds(&self) -> &'static [MediaKind] {
        &[
            MediaKind::Image,
            MediaKind::CharacterConsistentImage,
            MediaKind::VoiceoverTts,
            MediaKind::Captions,
        ]
    }

    fn catalog(&self) -> &'static [StudioModelEntry] {
        CLOUDFLARE_STUDIO_CATALOG
    }

    async fn generate(&self, req: &MediaRequest) -> Result<MediaOutput, MediaBackendError> {
        if !self.supported_kinds().contains(&req.kind) {
            return Err(MediaBackendError::UnsupportedCapability {
                provider: self.name().into(),
                kind: req.kind,
            });
        }
        let (Some(acct), Some(tok)) = (&self.account_id, &self.api_token) else {
            return Err(MediaBackendError::AuthMissing {
                provider: self.name().into(),
                hint: "Connect Cloudflare Workers AI in `/providers` (10k free Neurons/day)".into(),
            });
        };

        let model = req
            .model
            .clone()
            .unwrap_or_else(|| Self::default_model_for_kind(req.kind).to_string());

        let is_image_kind = matches!(
            req.kind,
            MediaKind::Image | MediaKind::CharacterConsistentImage
        );

        let (url, body_bytes, content_type) = if is_image_kind {
            let cf_model = Self::resolve_driver_model(&model, req.kind);
            let url = CloudflareWorkersAiDriver::endpoint_url(acct, cf_model);
            if cf_model.supports_multi_ref() {
                let (bytes, ct) = CloudflareWorkersAiDriver::build_multipart_request(
                    cf_model,
                    &req.prompt,
                    &req.reference_images,
                    req.width,
                    req.height,
                )
                .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
                (url, bytes, ct)
            } else {
                let payload = CloudflareWorkersAiDriver::build_payload(cf_model, &req.prompt, &[])
                    .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
                let bytes = serde_json::to_vec(&payload)
                    .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
                (url, bytes, "application/json".to_string())
            }
        } else {
            let url =
                format!("https://api.cloudflare.com/client/v4/accounts/{acct}/ai/run/{model}");
            let payload = match req.kind {
                MediaKind::VoiceoverTts => json!({
                    "prompt": req.prompt,
                    "lang": req.voice.as_deref().unwrap_or("en"),
                }),
                _ => json!({
                    "prompt": req.prompt,
                }),
            };
            let bytes = serde_json::to_vec(&payload)
                .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
            (url, bytes, "application/json".to_string())
        };

        let client = crate::http::shared_http_client();
        let resp = crate::http::send_with_transient_retry(|| {
            client
                .post(&url)
                .timeout(Duration::from_secs(90))
                .bearer_auth(tok)
                .header(reqwest::header::CONTENT_TYPE, content_type.clone())
                .body(body_bytes.clone())
        })
        .await
        .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
        let status = resp.status().as_u16();
        if status == 402 || status == 429 {
            return Err(MediaBackendError::QuotaExhausted {
                provider: self.name().into(),
                status,
                detail: "Cloudflare daily free Neuron quota exhausted".into(),
            });
        }
        if status == 401 || status == 403 {
            return Err(MediaBackendError::AuthMissing {
                provider: self.name().into(),
                hint: "Cloudflare token rejected".into(),
            });
        }
        if !resp.status().is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(MediaBackendError::ProviderFailure(format!(
                "HTTP {status}: {text}"
            )));
        }
        let bytes = if is_image_kind {
            let payload: Value = resp
                .json()
                .await
                .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
            Self::decode_cloudflare_image_json(&payload)?
        } else {
            resp.bytes()
                .await
                .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?
                .to_vec()
        };
        if let Some(parent) = req.output_path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        tokio::fs::write(&req.output_path, &bytes)
            .await
            .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;

        Ok(MediaOutput {
            path: req.output_path.clone(),
            provider: self.name().into(),
            model,
            tier: StudioTier::FreeTier,
            license: LicenseClass::CommercialSafe,
            est_cost_usd: 0.0,
            notes: "Generated at $0 via Cloudflare Workers AI".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloudflare_backend_decodes_base64_result_image_and_sends_steps() {
        let cf_model = CloudflareStudioBackend::resolve_driver_model(
            "@cf/black-forest-labs/flux-1-schnell",
            MediaKind::Image,
        );
        let payload = CloudflareWorkersAiDriver::build_payload(cf_model, "dark hero", &[]).unwrap();
        assert_eq!(payload["steps"], 4);

        let resp_json = json!({
            "success": true,
            "result": { "image": "iVBORw0KGgpPSw==" }
        });
        let bytes = CloudflareStudioBackend::decode_cloudflare_image_json(&resp_json).unwrap();
        assert_eq!(bytes, b"\x89PNG\r\n\x1a\nOK");

        let bad_json = json!({ "success": true, "result": {} });
        assert!(CloudflareStudioBackend::decode_cloudflare_image_json(&bad_json).is_err());
    }
}
