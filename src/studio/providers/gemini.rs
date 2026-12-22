use crate::studio::backend::{
    LicenseClass, MediaBackend, MediaBackendError, MediaKind, MediaOutput, MediaRequest,
    StudioModelEntry, StudioTier,
};
use crate::studio::gemini_image::{extract_image_from_gemini_response, resolve_gemini_api_key};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::time::Duration;

pub const GEMINI_NANO_BANANA_3_ID: &str = "gemini-nano-banana-3";

pub const GEMINI_STUDIO_CATALOG: &[StudioModelEntry] = &[
    StudioModelEntry {
        id: GEMINI_NANO_BANANA_3_ID,
        provider: "gemini",
        kind: MediaKind::Image,
        tier: StudioTier::PaidPro,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Commercial-API",
        quota_note: "1K/2K/4K, alpha transparency, layer decomposition",
    },
    StudioModelEntry {
        id: "gemini-3.1-flash-image",
        provider: "gemini",
        kind: MediaKind::Image,
        tier: StudioTier::PaidPro,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Commercial-API",
        quota_note: "Fast Gemini image generation",
    },
    StudioModelEntry {
        id: "gemini-3-pro-image",
        provider: "gemini",
        kind: MediaKind::Image,
        tier: StudioTier::PaidPro,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Commercial-API",
        quota_note: "High-detail Gemini Pro image generation",
    },
];

pub struct GeminiStudioBackend {
    pub api_key: Option<String>,
    pub api_base: String,
}

impl Default for GeminiStudioBackend {
    fn default() -> Self {
        Self::from_env()
    }
}

impl GeminiStudioBackend {
    pub fn from_env() -> Self {
        Self {
            api_key: resolve_gemini_api_key(),
            api_base: "https://generativelanguage.googleapis.com".to_string(),
        }
    }

    pub fn with_api_key(key: impl Into<String>) -> Self {
        Self {
            api_key: Some(key.into()),
            api_base: "https://generativelanguage.googleapis.com".to_string(),
        }
    }

    /// Build official Gemini Nano Banana 3 / 3.1 payload including 1K/2K/4K resolution,
    /// alpha transparency, and layer decomposition options.
    pub fn build_request_body(req: &MediaRequest) -> Value {
        let mut image_cfg = json!({
            "imageSize": req.resolution.as_str(),
        });
        if req.alpha_transparency {
            image_cfg["alphaTransparency"] = json!(true);
        }
        if req.layer_decomposition {
            image_cfg["layerDecomposition"] = json!(true);
        }
        json!({
            "contents": [{
                "parts": [{ "text": req.prompt }]
            }],
            "generationConfig": {
                "responseModalities": ["IMAGE", "TEXT"],
                "imageConfig": image_cfg,
            }
        })
    }
}

#[async_trait]
impl MediaBackend for GeminiStudioBackend {
    fn name(&self) -> &'static str {
        "gemini"
    }

    fn tier(&self) -> StudioTier {
        StudioTier::PaidPro
    }

    fn supported_kinds(&self) -> &'static [MediaKind] {
        &[MediaKind::Image, MediaKind::CharacterConsistentImage]
    }

    fn catalog(&self) -> &'static [StudioModelEntry] {
        GEMINI_STUDIO_CATALOG
    }

    async fn generate(&self, req: &MediaRequest) -> Result<MediaOutput, MediaBackendError> {
        if !self.supported_kinds().contains(&req.kind) {
            return Err(MediaBackendError::UnsupportedCapability {
                provider: self.name().into(),
                kind: req.kind,
            });
        }
        let Some(key) = &self.api_key else {
            return Err(MediaBackendError::AuthMissing {
                provider: self.name().into(),
                hint: "Set `GEMINI_API_KEY` or connect Google AI Studio in `/providers`".into(),
            });
        };
        let model = req
            .model
            .clone()
            .unwrap_or_else(|| GEMINI_NANO_BANANA_3_ID.to_string());
        let url = format!(
            "{}/v1beta/models/{model}:generateContent",
            self.api_base.trim_end_matches('/')
        );
        let client = crate::http::shared_http_client();
        let body = Self::build_request_body(req);
        let resp = crate::http::send_with_transient_retry(|| {
            client
                .post(&url)
                .timeout(Duration::from_secs(60))
                .header("x-goog-api-key", key)
                .json(&body)
        })
        .await
        .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
        let status = resp.status().as_u16();
        if status == 402 || status == 429 {
            return Err(MediaBackendError::QuotaExhausted {
                provider: self.name().into(),
                status,
                detail: "Gemini image quota exhausted".into(),
            });
        }
        if status == 401 || status == 403 {
            return Err(MediaBackendError::AuthMissing {
                provider: self.name().into(),
                hint: "Gemini API key rejected".into(),
            });
        }
        if !resp.status().is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(MediaBackendError::ProviderFailure(format!(
                "HTTP {status}: {text}"
            )));
        }
        let payload: Value = resp
            .json()
            .await
            .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
        let crate::studio::gemini_image::ExtractedGeminiImage {
            mime_type: _mime,
            bytes,
            caption,
        } = extract_image_from_gemini_response(&payload)
            .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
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
            tier: StudioTier::PaidPro,
            license: LicenseClass::CommercialSafe,
            est_cost_usd: 0.04,
            notes: caption.unwrap_or_else(|| {
                format!(
                    "Gemini {} (alpha={}, layers={})",
                    req.resolution.as_str(),
                    req.alpha_transparency,
                    req.layer_decomposition
                )
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn gemini_backend_writes_decoded_image_bytes_not_mime_string() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 4096];
            let _ = sock.read(&mut req_buf).await;
            // Base64 for b"\x89PNG\r\n\x1a\nOK" -> "iVBORw0KGgpPSw=="
            let body = serde_json::json!({
                "candidates": [{
                    "content": {
                        "parts": [
                            { "text": "Hero caption" },
                            { "inlineData": { "mimeType": "image/png", "data": "iVBORw0KGgpPSw==" } }
                        ]
                    }
                }]
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let out_path =
            std::env::temp_dir().join(format!("quel-gemini-reg-{}.png", uuid::Uuid::new_v4()));
        let backend = GeminiStudioBackend {
            api_key: Some("test-key".into()),
            api_base: format!("http://{addr}"),
        };
        let req = MediaRequest::image("editorial hero", out_path.clone());
        let output = backend.generate(&req).await.unwrap();
        server.await.unwrap();

        let written = std::fs::read(&output.path).unwrap();
        assert_eq!(written, b"\x89PNG\r\n\x1a\nOK");
        assert_ne!(written, b"image/png");
        assert_eq!(output.notes, "Hero caption");
        let _ = std::fs::remove_file(&out_path);
    }
}
