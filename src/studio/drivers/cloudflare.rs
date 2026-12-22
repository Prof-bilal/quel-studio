use crate::studio::drivers::assert_commercial_safe_model;
use crate::traits::SecretStore;
use anyhow::{Context, Result};
use base64::Engine as _;
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

/// Free Edge Tier daily allowance on Cloudflare Workers AI.
pub const CLOUDFLARE_FREE_NEURONS_PER_DAY: u32 = 10_000;

/// Map an image aspect ratio to Cloudflare FLUX.2 pixel dimensions (safe 256-1920 range).
pub fn dimensions_for_aspect_ratio(aspect_ratio: Option<&str>) -> (u32, u32) {
    match aspect_ratio
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("9:16") => (720, 1280),
        Some("1:1") => (1024, 1024),
        _ => (1280, 720),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudflareModel {
    Flux1Schnell,
    Flux2Klein4B,
}

impl CloudflareModel {
    pub fn model_id(self) -> &'static str {
        match self {
            Self::Flux1Schnell => "@cf/black-forest-labs/flux-1-schnell",
            Self::Flux2Klein4B => "@cf/black-forest-labs/flux-2-klein-4b",
        }
    }

    pub fn supports_multi_ref(self) -> bool {
        matches!(self, Self::Flux2Klein4B)
    }
}

/// Free Edge Tier (0 GPU) driver for Cloudflare Workers AI (`10,000` free Neurons/day).
pub struct CloudflareWorkersAiDriver {
    http: reqwest::Client,
}

impl Default for CloudflareWorkersAiDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl CloudflareWorkersAiDriver {
    pub fn new() -> Self {
        Self {
            http: crate::http::shared_http_client().clone(),
        }
    }

    pub fn endpoint_url(account_id: &str, model: CloudflareModel) -> String {
        format!(
            "https://api.cloudflare.com/client/v4/accounts/{}/ai/run/{}",
            account_id.trim(),
            model.model_id()
        )
    }

    /// Build the legacy Workers AI JSON payload for `flux-1-schnell` (FLUX.2 requires multipart).
    pub fn build_payload(
        model: CloudflareModel,
        prompt: &str,
        _reference_images_b64: &[String],
    ) -> Result<serde_json::Value> {
        assert_commercial_safe_model(model.model_id())?;
        Ok(serde_json::json!({
            "prompt": crate::studio::gemini_image::clamp_cloudflare_prompt(prompt),
            "steps": 4,
        }))
    }

    /// Build the multipart/form-data request body required by Workers AI FLUX.2 models.
    /// Reference images are sent as binary `input_image_0` .. `input_image_3` fields.
    pub fn build_multipart_request(
        model: CloudflareModel,
        prompt: &str,
        reference_paths: &[PathBuf],
        width: u32,
        height: u32,
    ) -> Result<(Vec<u8>, String)> {
        assert_commercial_safe_model(model.model_id())?;
        let boundary = format!("quel-{}", uuid::Uuid::new_v4().simple());
        let clamped = crate::studio::gemini_image::clamp_cloudflare_prompt(prompt);
        let mut body = Vec::new();
        push_multipart_text(&mut body, &boundary, "prompt", &clamped);
        push_multipart_text(
            &mut body,
            &boundary,
            "width",
            &width.clamp(256, 1920).to_string(),
        );
        push_multipart_text(
            &mut body,
            &boundary,
            "height",
            &height.clamp(256, 1920).to_string(),
        );
        let mut idx = 0usize;
        for path in reference_paths {
            if idx >= 4 {
                break;
            }
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            if bytes.is_empty() {
                continue;
            }
            let mime = sniff_image_mime(&bytes, path);
            let filename = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("reference.jpg")
                .replace(['"', '\r', '\n'], "_");
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"input_image_{idx}\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n"
                )
                .as_bytes(),
            );
            body.extend_from_slice(&bytes);
            body.extend_from_slice(b"\r\n");
            idx += 1;
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        Ok((body, format!("multipart/form-data; boundary={boundary}")))
    }

    /// Generate an image using Cloudflare Workers AI credentials stored strictly in the OS keychain.
    pub async fn generate_image(
        &self,
        model: CloudflareModel,
        prompt: &str,
        reference_paths: &[PathBuf],
        output_path: &Path,
        store: &dyn SecretStore,
        cancel: CancellationToken,
    ) -> Result<PathBuf> {
        assert_commercial_safe_model(model.model_id())?;

        let token = store
            .get("cloudflare_api_token")
            .await
            .map_err(|e| anyhow::anyhow!("keychain error: {e}"))?
            .context("Cloudflare API token not found in OS keychain — configure in /providers")?;
        let account_id = store
            .get("cloudflare_account_id")
            .await
            .map_err(|e| anyhow::anyhow!("keychain error: {e}"))?
            .context("Cloudflare Account ID not found in OS keychain — configure in /providers")?;

        let url = Self::endpoint_url(&account_id, model);
        let (body_bytes, content_type) = if model.supports_multi_ref() {
            let (width, height) = dimensions_for_aspect_ratio(None);
            Self::build_multipart_request(model, prompt, reference_paths, width, height)?
        } else {
            let payload = Self::build_payload(model, prompt, &[])?;
            (
                serde_json::to_vec(&payload)?,
                "application/json".to_string(),
            )
        };

        let send_fut = self
            .http
            .post(&url)
            .bearer_auth(token.as_str())
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(body_bytes)
            .send();

        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => anyhow::bail!("Cloudflare Workers AI generation cancelled"),
            res = send_fut => res?.error_for_status()?,
        };

        let body: serde_json::Value = tokio::select! {
            biased;
            _ = cancel.cancelled() => anyhow::bail!("Cloudflare Workers AI generation cancelled"),
            res = resp.json() => res?,
        };

        let img_b64 = body
            .pointer("/result/image")
            .and_then(|v| v.as_str())
            .context("Cloudflare Workers AI response missing `/result/image` base64")?;
        let raw_bytes = base64::engine::general_purpose::STANDARD.decode(img_b64)?;
        if let Some(parent) = output_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(output_path, raw_bytes)?;
        Ok(output_path.to_path_buf())
    }
}

fn push_multipart_text(body: &mut Vec<u8>, boundary: &str, name: &str, value: &str) {
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        )
        .as_bytes(),
    );
}

fn sniff_image_mime(bytes: &[u8], path: &Path) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return "image/png";
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg";
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp";
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        _ => "image/jpeg",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_cloudflare_edge_endpoints_and_multi_ref_payload() {
        let url = CloudflareWorkersAiDriver::endpoint_url(
            "0123456789abcdef0123456789abcdef",
            CloudflareModel::Flux2Klein4B,
        );
        assert!(url.ends_with("/ai/run/@cf/black-forest-labs/flux-2-klein-4b"));

        let tmp = std::env::temp_dir().join(format!("quel-cf-ref-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let img = tmp.join("ref.jpg");
        std::fs::write(&img, b"\xff\xd8\xff\xe0fake-jpeg").unwrap();
        let (body, content_type) = CloudflareWorkersAiDriver::build_multipart_request(
            CloudflareModel::Flux2Klein4B,
            "Founder at terminal desk",
            std::slice::from_ref(&img),
            1280,
            720,
        )
        .unwrap();
        assert!(content_type.starts_with("multipart/form-data; boundary="));
        let body_str = String::from_utf8_lossy(&body);
        assert!(body_str.contains("name=\"prompt\""));
        assert!(body_str.contains("name=\"width\""));
        assert!(body_str.contains("name=\"height\""));
        assert!(body_str.contains("name=\"input_image_0\"; filename=\"ref.jpg\""));
        assert!(body_str.contains("Content-Type: image/jpeg"));
        assert!(body_str.contains("fake-jpeg"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn flux2_multipart_honors_vertical_and_square_aspect_ratios() {
        for (aspect, expected_w, expected_h) in [
            (Some("9:16"), 720, 1280),
            (Some("1:1"), 1024, 1024),
            (Some("16:9"), 1280, 720),
            (None, 1280, 720),
        ] {
            let (width, height) = dimensions_for_aspect_ratio(aspect);
            assert_eq!((width, height), (expected_w, expected_h));
            let (body, _) = CloudflareWorkersAiDriver::build_multipart_request(
                CloudflareModel::Flux2Klein4B,
                "Bold vertical thumbnail",
                &[],
                width,
                height,
            )
            .unwrap();
            let body_str = String::from_utf8_lossy(&body);
            assert!(body_str.contains(&format!("name=\"width\"\r\n\r\n{expected_w}\r\n")));
            assert!(body_str.contains(&format!("name=\"height\"\r\n\r\n{expected_h}\r\n")));
        }
    }
}
