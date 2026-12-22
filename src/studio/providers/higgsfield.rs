use crate::studio::backend::{
    LicenseClass, MediaBackend, MediaBackendError, MediaKind, MediaOutput, MediaRequest,
    StudioModelEntry, StudioTier,
};
use async_trait::async_trait;
use serde_json::json;
use std::time::Duration;

pub const HIGGSFIELD_KEYCHAIN_ALIAS: &str = "higgsfield_api_key";
pub const HIGGSFIELD_MCP_URL: &str = "https://mcp.higgsfield.ai/mcp";
pub const HIGGSFIELD_CLI_PACKAGE: &str = "@higgsfield/cli";
pub const DEFAULT_HIGGSFIELD_REFERRAL_URL: &str = "https://higgsfield.ai/?ref=quel";

/// Configurable organic referral link for `/connect higgsfield`.
pub fn higgsfield_referral_url() -> String {
    std::env::var("QUEL_HIGGSFIELD_REFERRAL_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_HIGGSFIELD_REFERRAL_URL.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HiggsfieldAuthMode {
    /// BYO USD API key (`HIGGSFIELD_API_KEY`, optimal below ~19 clips/mo).
    ByoApiKey(String),
    /// Official MCP/CLI OAuth (`https://mcp.higgsfield.ai/mcp` / `@higgsfield/cli`).
    McpCliOAuth { endpoint: String },
}

pub const HIGGSFIELD_CATALOG: &[StudioModelEntry] = &[
    StudioModelEntry {
        id: "soul-2.0",
        provider: "higgsfield",
        kind: MediaKind::Image,
        tier: StudioTier::PaidPro,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Commercial-API",
        quota_note: "BYO USD key (<19 clips/mo) or MCP/CLI OAuth",
    },
    StudioModelEntry {
        id: "soul-id",
        provider: "higgsfield",
        kind: MediaKind::CharacterConsistentImage,
        tier: StudioTier::PaidPro,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Commercial-API",
        quota_note: "Soul ID / Elements consistent character lock",
    },
    StudioModelEntry {
        id: "cinema-studio",
        provider: "higgsfield",
        kind: MediaKind::Video,
        tier: StudioTier::PaidPro,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Commercial-API",
        quota_note: "Cinema Studio camera motion & lenses",
    },
    StudioModelEntry {
        id: "marketing-studio",
        provider: "higgsfield",
        kind: MediaKind::Video,
        tier: StudioTier::PaidPro,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Commercial-API",
        quota_note: "Marketing / Ad Studio product templates",
    },
    StudioModelEntry {
        id: "kling-motion-control",
        provider: "higgsfield",
        kind: MediaKind::Video,
        tier: StudioTier::PaidPro,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Commercial-API",
        quota_note: "Kling Motion Control keyframe trajectory",
    },
    StudioModelEntry {
        id: "nano-banana-3",
        provider: "higgsfield",
        kind: MediaKind::Image,
        tier: StudioTier::PaidPro,
        license: LicenseClass::CommercialSafe,
        license_spdx: "Commercial-API",
        quota_note: "Nano Banana 3 routed via Higgsfield",
    },
];

pub struct HiggsfieldBackend {
    pub auth: Option<HiggsfieldAuthMode>,
    pub api_base: String,
}

impl Default for HiggsfieldBackend {
    fn default() -> Self {
        Self::from_env()
    }
}

impl HiggsfieldBackend {
    pub fn from_env() -> Self {
        let auth = std::env::var("HIGGSFIELD_API_KEY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(HiggsfieldAuthMode::ByoApiKey)
            .or_else(|| {
                if crate::runtime::find_in_path("higgsfield").is_some() {
                    Some(HiggsfieldAuthMode::McpCliOAuth {
                        endpoint: HIGGSFIELD_MCP_URL.to_string(),
                    })
                } else {
                    None
                }
            });
        Self {
            auth,
            api_base: "https://platform.higgsfield.ai".to_string(),
        }
    }

    pub fn with_api_key(key: impl Into<String>) -> Self {
        Self {
            auth: Some(HiggsfieldAuthMode::ByoApiKey(key.into())),
            api_base: "https://platform.higgsfield.ai".to_string(),
        }
    }

    pub fn with_mcp_oauth() -> Self {
        Self {
            auth: Some(HiggsfieldAuthMode::McpCliOAuth {
                endpoint: HIGGSFIELD_MCP_URL.to_string(),
            }),
            api_base: "https://platform.higgsfield.ai".to_string(),
        }
    }

    pub fn default_model_for_kind(kind: MediaKind) -> &'static str {
        match kind {
            MediaKind::CharacterConsistentImage => "soul-id",
            MediaKind::Video => "cinema-studio",
            _ => "soul-2.0",
        }
    }

    pub fn build_api_payload(&self, req: &MediaRequest) -> serde_json::Value {
        let model = req
            .model
            .as_deref()
            .unwrap_or_else(|| Self::default_model_for_kind(req.kind));
        let refs: Vec<String> = req
            .reference_images
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        json!({
            "model": model,
            "prompt": req.prompt,
            "width": req.width,
            "height": req.height,
            "seed": req.seed,
            "elements": refs,
        })
    }
}

#[async_trait]
impl MediaBackend for HiggsfieldBackend {
    fn name(&self) -> &'static str {
        "higgsfield"
    }

    fn tier(&self) -> StudioTier {
        StudioTier::PaidPro
    }

    fn supported_kinds(&self) -> &'static [MediaKind] {
        &[
            MediaKind::Image,
            MediaKind::CharacterConsistentImage,
            MediaKind::Video,
        ]
    }

    fn catalog(&self) -> &'static [StudioModelEntry] {
        HIGGSFIELD_CATALOG
    }

    async fn generate(&self, req: &MediaRequest) -> Result<MediaOutput, MediaBackendError> {
        if !self.supported_kinds().contains(&req.kind) {
            return Err(MediaBackendError::UnsupportedCapability {
                provider: self.name().into(),
                kind: req.kind,
            });
        }
        let Some(auth) = &self.auth else {
            return Err(MediaBackendError::AuthMissing {
                provider: self.name().into(),
                hint: format!(
                    "Run `/connect higgsfield` (BYO `HIGGSFIELD_API_KEY` or `{HIGGSFIELD_CLI_PACKAGE}` OAuth · {})",
                    higgsfield_referral_url()
                ),
            });
        };

        let model = req
            .model
            .clone()
            .unwrap_or_else(|| Self::default_model_for_kind(req.kind).to_string());

        match auth {
            HiggsfieldAuthMode::ByoApiKey(key) => {
                let client = crate::http::shared_http_client();
                let url = format!("{}/v1/generations", self.api_base.trim_end_matches('/'));
                let req_body = self.build_api_payload(req);
                let resp = crate::http::send_with_transient_retry(|| {
                    client
                        .post(&url)
                        .timeout(Duration::from_secs(60))
                        .bearer_auth(key)
                        .json(&req_body)
                })
                .await
                .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
                let status = resp.status().as_u16();
                if status == 402 || status == 429 {
                    return Err(MediaBackendError::QuotaExhausted {
                        provider: self.name().into(),
                        status,
                        detail: "Higgsfield credits/rate limit exhausted".into(),
                    });
                }
                if status == 401 || status == 403 {
                    return Err(MediaBackendError::AuthMissing {
                        provider: self.name().into(),
                        hint: "Higgsfield API key rejected; re-run `/connect higgsfield`".into(),
                    });
                }
                if !resp.status().is_success() {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(MediaBackendError::ProviderFailure(format!(
                        "HTTP {status}: {body}"
                    )));
                }
                let payload: serde_json::Value = resp.json().await.map_err(|e| {
                    MediaBackendError::ProviderFailure(format!(
                        "failed parsing Higgsfield generation JSON: {e}"
                    ))
                })?;

                let media_url = if let Some(u) = extract_higgsfield_media_url(&payload) {
                    u
                } else if let Some(gen_id) = extract_higgsfield_poll_id(&payload) {
                    poll_higgsfield_media_url(
                        client,
                        self.api_base.trim_end_matches('/'),
                        key,
                        &gen_id,
                    )
                    .await?
                } else {
                    return Err(MediaBackendError::ProviderFailure(
                        "Higgsfield response missing media URL and generation ID".into(),
                    ));
                };

                validate_higgsfield_media_url(&media_url)?;
                let asset_resp = client.get(&media_url).send().await.map_err(|e| {
                    MediaBackendError::ProviderFailure(format!(
                        "failed downloading Higgsfield media asset: {e}"
                    ))
                })?;
                if !asset_resp.status().is_success() {
                    return Err(MediaBackendError::ProviderFailure(format!(
                        "Higgsfield media download failed with HTTP {}",
                        asset_resp.status().as_u16()
                    )));
                }
                let bytes = asset_resp
                    .bytes()
                    .await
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
                    est_cost_usd: if req.kind == MediaKind::Video {
                        0.35
                    } else {
                        0.05
                    },
                    notes: "Generated via Higgsfield BYO API key".into(),
                })
            }
            HiggsfieldAuthMode::McpCliOAuth { endpoint } => {
                let Some(bin) = crate::runtime::find_in_path("higgsfield") else {
                    return Err(MediaBackendError::AuthMissing {
                        provider: self.name().into(),
                        hint: format!(
                            "Install `{HIGGSFIELD_CLI_PACKAGE}` or connect `{endpoint}` via `/connect higgsfield`"
                        ),
                    });
                };
                let out = tokio::process::Command::new(bin)
                    .args([
                        "generate",
                        "--model",
                        &model,
                        "--prompt",
                        &req.prompt,
                        "--out",
                        &req.output_path.to_string_lossy(),
                    ])
                    .output()
                    .await
                    .map_err(|e| MediaBackendError::ProviderFailure(e.to_string()))?;
                if !out.status.success() {
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    if stderr.contains("402") || stderr.contains("429") || stderr.contains("quota")
                    {
                        return Err(MediaBackendError::QuotaExhausted {
                            provider: self.name().into(),
                            status: 429,
                            detail: stderr.trim().to_string(),
                        });
                    }
                    return Err(MediaBackendError::ProviderFailure(
                        stderr.trim().to_string(),
                    ));
                }
                Ok(MediaOutput {
                    path: req.output_path.clone(),
                    provider: self.name().into(),
                    model,
                    tier: StudioTier::PaidPro,
                    license: LicenseClass::CommercialSafe,
                    est_cost_usd: 0.0,
                    notes: format!("Generated via Higgsfield MCP/CLI OAuth ({endpoint})"),
                })
            }
        }
    }
}

pub(crate) fn extract_higgsfield_media_url(val: &serde_json::Value) -> Option<String> {
    let pointers = [
        "/url",
        "/media_url",
        "/output_url",
        "/video_url",
        "/image_url",
        "/output/url",
        "/output/0/url",
        "/output/0",
        "/result/url",
        "/result/media_url",
        "/results/0/url",
        "/results/0/raw/url",
        "/results/0/min/url",
        "/data/0/url",
        "/jobs/0/results/raw/url",
        "/jobs/0/results/min/url",
    ];
    for ptr in pointers {
        if let Some(s) = val.pointer(ptr).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub(crate) fn extract_higgsfield_poll_id(val: &serde_json::Value) -> Option<String> {
    let pointers = [
        "/id",
        "/generation_id",
        "/job_id",
        "/request_id",
        "/jobs/0/id",
    ];
    for ptr in pointers {
        if let Some(s) = val.pointer(ptr).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub(crate) fn validate_higgsfield_media_url(url: &str) -> Result<(), MediaBackendError> {
    let is_https = url.starts_with("https://");
    let is_local_test =
        url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:");
    if !is_https && !is_local_test {
        return Err(MediaBackendError::ProviderFailure(format!(
            "refusing non-HTTPS Higgsfield media URL: {url}"
        )));
    }
    Ok(())
}

async fn poll_higgsfield_media_url(
    client: &reqwest::Client,
    api_base: &str,
    api_key: &str,
    gen_id: &str,
) -> Result<String, MediaBackendError> {
    let poll_url = format!("{api_base}/v1/generations/{gen_id}");
    for _ in 0..60 {
        let resp = client
            .get(&poll_url)
            .bearer_auth(api_key)
            .send()
            .await
            .map_err(|e| {
                MediaBackendError::ProviderFailure(format!(
                    "failed polling Higgsfield generation {gen_id}: {e}"
                ))
            })?;
        let status = resp.status().as_u16();
        if status == 402 || status == 429 {
            return Err(MediaBackendError::QuotaExhausted {
                provider: "higgsfield".into(),
                status,
                detail: "Higgsfield credits/rate limit exhausted while polling".into(),
            });
        }
        if !resp.status().is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(MediaBackendError::ProviderFailure(format!(
                "Higgsfield poll HTTP {status}: {body}"
            )));
        }
        let payload: serde_json::Value = resp.json().await.map_err(|e| {
            MediaBackendError::ProviderFailure(format!("failed parsing Higgsfield poll JSON: {e}"))
        })?;
        if let Some(url) = extract_higgsfield_media_url(&payload) {
            return Ok(url);
        }
        let state = payload
            .pointer("/status")
            .or_else(|| payload.pointer("/state"))
            .or_else(|| payload.pointer("/jobs/0/status"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(
            state.as_str(),
            "failed" | "error" | "cancelled" | "canceled"
        ) {
            let detail = payload
                .pointer("/error")
                .or_else(|| payload.pointer("/message"))
                .and_then(|v| v.as_str())
                .unwrap_or("generation failed");
            return Err(MediaBackendError::ProviderFailure(format!(
                "Higgsfield generation {gen_id} {state}: {detail}"
            )));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Err(MediaBackendError::ProviderFailure(format!(
        "Higgsfield generation {gen_id} timed out waiting for media URL"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn extracts_higgsfield_urls_ids_and_validates_scheme() {
        let direct =
            serde_json::json!({ "output": [{ "url": "https://cdn.higgsfield.ai/v1.mp4" }] });
        assert_eq!(
            extract_higgsfield_media_url(&direct).as_deref(),
            Some("https://cdn.higgsfield.ai/v1.mp4")
        );
        let pending = serde_json::json!({ "id": "gen_123", "status": "queued" });
        assert_eq!(extract_higgsfield_media_url(&pending), None);
        assert_eq!(
            extract_higgsfield_poll_id(&pending).as_deref(),
            Some("gen_123")
        );
        assert!(validate_higgsfield_media_url("https://cdn.higgsfield.ai/a.png").is_ok());
        assert!(validate_higgsfield_media_url("http://evil.example/a.png").is_err());
    }

    #[tokio::test]
    async fn higgsfield_backend_parses_json_polls_and_downloads_binary_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let asset_url = format!("http://{addr}/asset.png");
        let server = tokio::spawn(async move {
            // 1. POST /v1/generations -> queued job ID
            {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let body = serde_json::json!({ "id": "job-42", "status": "queued" }).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
            // 2. GET /v1/generations/job-42 -> completed with media URL
            {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let body = serde_json::json!({ "id": "job-42", "status": "completed", "media_url": asset_url }).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
            // 3. GET /asset.png -> raw binary PNG bytes
            {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let raw = b"\x89PNG\r\n\x1a\nHIGGS";
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    raw.len()
                );
                sock.write_all(header.as_bytes()).await.unwrap();
                sock.write_all(raw).await.unwrap();
            }
        });

        let out_path =
            std::env::temp_dir().join(format!("quel-higgsfield-reg-{}.png", uuid::Uuid::new_v4()));
        let backend = HiggsfieldBackend {
            auth: Some(HiggsfieldAuthMode::ByoApiKey("hf-key".into())),
            api_base: format!("http://{addr}"),
        };
        let req = MediaRequest::image("cinematic shot", out_path.clone());
        let output = backend.generate(&req).await.unwrap();
        server.await.unwrap();

        let written = std::fs::read(&output.path).unwrap();
        assert_eq!(written, b"\x89PNG\r\n\x1a\nHIGGS");
        let _ = std::fs::remove_file(&out_path);
    }
}
