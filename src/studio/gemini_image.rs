use anyhow::{Context, Result, bail};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NanoBananaModel {
    FlashImage,     // gemini-3.1-flash-image (Nano Banana 3)
    FlashLiteImage, // gemini-3.1-flash-lite-image (Nano Banana 2 Lite)
    ProImage,       // gemini-3-pro-image (Nano Banana Pro)
}

impl NanoBananaModel {
    pub fn api_id(self) -> &'static str {
        match self {
            Self::FlashImage => "gemini-3.1-flash-image",
            Self::FlashLiteImage => "gemini-3.1-flash-lite-image",
            Self::ProImage => "gemini-3-pro-image",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FlashImage => "Nano Banana 3 (gemini-3.1-flash-image)",
            Self::FlashLiteImage => "Nano Banana Lite (gemini-3.1-flash-lite-image)",
            Self::ProImage => "Nano Banana Pro (gemini-3-pro-image)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct NanoBananaResult {
    pub path: PathBuf,
    pub model: String,
    pub caption: Option<String>,
    pub bytes_written: usize,
}

/// Resolve a Gemini API key from env (`GEMINI_API_KEY` or `GOOGLE_API_KEY`).
pub fn resolve_gemini_api_key() -> Option<String> {
    std::env::var("GEMINI_API_KEY")
        .or_else(|_| std::env::var("GOOGLE_API_KEY"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Build the official Gemini `generateContent` JSON payload for Nano Banana image generation.
/// Reference images are sent as `inlineData` parts before the text prompt so the model edits/composites
/// the exact attached subject instead of generating a generic stock image.
pub fn build_nano_banana_request_body(
    prompt: &str,
    reference_images: &[PathBuf],
    aspect_ratio: Option<&str>,
) -> Result<Value> {
    let mut parts = Vec::new();
    for path in reference_images.iter().take(4) {
        let Some(mime) = image_mime_for_path(path) else {
            continue;
        };
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        parts.push(json!({
            "inlineData": {
                "mimeType": mime,
                "data": data
            }
        }));
    }
    parts.push(json!({ "text": prompt }));

    let mut generation_config = json!({ "responseModalities": ["IMAGE", "TEXT"] });
    if let Some(ar) = aspect_ratio.map(str::trim).filter(|ar| !ar.is_empty()) {
        generation_config["imageConfig"] = json!({ "aspectRatio": ar });
    }

    Ok(json!({
        "contents": [{ "parts": parts }],
        "generationConfig": generation_config
    }))
}

fn image_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())?;
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedGeminiImage {
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub caption: Option<String>,
}

/// Extract image MIME type, raw bytes, and optional caption from a Gemini `generateContent` JSON response.
pub fn extract_image_from_gemini_response(resp: &Value) -> Result<ExtractedGeminiImage> {
    let parts = resp
        .pointer("/candidates/0/content/parts")
        .and_then(|p| p.as_array())
        .context("Gemini Nano Banana response missing candidates[0].content.parts")?;

    let mut caption = None;
    let mut img_mime = None;
    let mut img_b64 = None;

    for part in parts {
        if let Some(t) = part.get("text").and_then(|v| v.as_str())
            && !t.trim().is_empty()
        {
            caption = Some(t.trim().to_string());
        }
        if let Some(inline) = part.get("inlineData").or_else(|| part.get("inline_data")) {
            let mime = inline
                .get("mimeType")
                .or_else(|| inline.get("mime_type"))
                .and_then(|v| v.as_str())
                .unwrap_or("image/png");
            if let Some(data) = inline.get("data").and_then(|v| v.as_str()) {
                img_mime = Some(mime.to_string());
                img_b64 = Some(data.to_string());
            }
        }
    }

    let Some(b64) = img_b64 else {
        let msg = caption.unwrap_or_else(|| "Model returned no inline image data".into());
        bail!("Nano Banana returned no image: {msg}");
    };
    let bytes = decode_base64(&b64)?;
    Ok(ExtractedGeminiImage {
        mime_type: img_mime.unwrap_or_else(|| "image/png".into()),
        bytes,
        caption,
    })
}

/// Generate a real raster PNG/JPEG image using Gemini Nano Banana 3 REST API and save to `out_dir`.
pub async fn generate_nano_banana_image(
    prompt: &str,
    model: NanoBananaModel,
    api_key: &str,
    out_dir: &Path,
    reference_images: &[PathBuf],
    aspect_ratio: Option<&str>,
) -> Result<NanoBananaResult> {
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
        model.api_id()
    );
    let client = crate::http::shared_http_client();
    let req_body = build_nano_banana_request_body(prompt, reference_images, aspect_ratio)?;
    let resp = send_nano_banana_request(client, &url, api_key, &req_body).await?;

    let mut status = resp.status();
    let mut body_text = resp.text().await.unwrap_or_default();
    // Some models reject imageConfig; retry cleanly without aspectRatio on HTTP 400.
    if status == reqwest::StatusCode::BAD_REQUEST && aspect_ratio.is_some() {
        let fallback_body = build_nano_banana_request_body(prompt, reference_images, None)?;
        let resp = send_nano_banana_request(client, &url, api_key, &fallback_body).await?;
        status = resp.status();
        body_text = resp.text().await.unwrap_or_default();
    }
    if !status.is_success() {
        bail!(
            "Gemini Nano Banana API error ({status}): {}",
            body_text.chars().take(240).collect::<String>()
        );
    }

    let json_val: Value = serde_json::from_str(&body_text)
        .context("failed parsing Gemini Nano Banana JSON response")?;
    let ExtractedGeminiImage {
        mime_type: mime,
        bytes,
        caption,
    } = extract_image_from_gemini_response(&json_val)?;

    let ext = if mime.contains("jpeg") || mime.contains("jpg") {
        "jpg"
    } else if mime.contains("webp") {
        "webp"
    } else {
        "png"
    };

    std::fs::create_dir_all(out_dir)
        .with_context(|| format!("failed creating image dir {}", out_dir.display()))?;
    let slug_base = crate::skills::slugify_skill_name(&prompt.chars().take(36).collect::<String>());
    let suffix = &uuid::Uuid::new_v4().to_string()[..6];
    let path = out_dir.join(format!("{slug_base}-{suffix}.{ext}"));
    std::fs::write(&path, &bytes).with_context(|| format!("failed writing {}", path.display()))?;

    Ok(NanoBananaResult {
        path,
        model: model.api_id().to_string(),
        caption,
        bytes_written: bytes.len(),
    })
}

async fn send_nano_banana_request(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    body: &Value,
) -> Result<reqwest::Response> {
    crate::http::send_with_transient_retry(|| {
        client
            .post(url)
            .timeout(Duration::from_secs(90))
            .header("x-goog-api-key", api_key)
            .json(body)
    })
    .await
    .context("failed calling Gemini Nano Banana API")
}

/// Minimal pure-Rust URL percent-encoder for prompt query paths.
fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Generate a FREE, zero-API-key FLUX raster image via Pollinations.ai and save to `out_dir`.
pub async fn generate_pollinations_flux_image(
    prompt: &str,
    width: u32,
    height: u32,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let encoded = percent_encode(prompt.trim());
    let raw_seed = u32::from_le_bytes(
        uuid::Uuid::new_v4().as_bytes()[..4]
            .try_into()
            .unwrap_or([1, 2, 3, 4]),
    );
    let seed = (raw_seed % 999_999) + 1;
    let url = format!(
        "https://image.pollinations.ai/prompt/{encoded}?model=flux&width={width}&height={height}&seed={seed}&nologo=true"
    );
    let client = crate::http::shared_http_client();
    let resp = crate::http::send_with_transient_retry(|| {
        client.get(&url).timeout(Duration::from_secs(90))
    })
    .await
    .context("failed calling Pollinations FLUX endpoint")?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        bail!(
            "Pollinations FLUX error ({status}): {}",
            body.chars().take(160).collect::<String>()
        );
    }
    let bytes = resp.bytes().await?.to_vec();
    if bytes.len() < 256 {
        bail!("Pollinations returned empty or invalid image payload");
    }

    std::fs::create_dir_all(out_dir)?;
    let slug_base = crate::skills::slugify_skill_name(&prompt.chars().take(36).collect::<String>());
    let suffix = &uuid::Uuid::new_v4().to_string()[..6];
    let path = out_dir.join(format!("{slug_base}-{suffix}.jpg"));
    std::fs::write(&path, &bytes)?;

    Ok(NanoBananaResult {
        path,
        model: "pollinations/flux ($0 no-key)".into(),
        caption: Some("Generated via Pollinations.ai FLUX ($0, zero API key)".into()),
        bytes_written: bytes.len(),
    })
}

/// Generate a FREE FLUX.1-schnell raster image via Hugging Face Serverless Inference API.
/// Accepts an explicit token (e.g. from OS Keychain) or falls back to `HF_TOKEN` / `HUGGINGFACE_TOKEN`.
pub async fn generate_huggingface_flux_image(
    prompt: &str,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let token = std::env::var("HF_TOKEN")
        .or_else(|_| std::env::var("HUGGINGFACE_TOKEN"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Hugging Face token not saved yet. Press [k] in /dev-studio or open https://huggingface.co/settings/tokens/new?preset=inference&displayName=quel-dev-studio"
            )
        })?;
    generate_huggingface_flux_image_with_token(prompt, &token, out_dir).await
}

pub async fn generate_huggingface_flux_image_with_token(
    prompt: &str,
    token: &str,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let url = "https://router.huggingface.co/hf-inference/models/black-forest-labs/FLUX.1-schnell";
    let client = crate::http::shared_http_client();
    let req_body = json!({ "inputs": prompt.trim() });
    let resp = crate::http::send_with_transient_retry(|| {
        client
            .post(url)
            .timeout(Duration::from_secs(90))
            .bearer_auth(token.trim())
            .json(&req_body)
    })
    .await
    .context("failed calling Hugging Face FLUX.1-schnell")?;
    let status = resp.status();
    if !status.is_success() {
        let err = resp.text().await.unwrap_or_default();
        let clean = if err.trim_start().starts_with('<') {
            "Check that your HF_TOKEN has 'Make calls to Inference Providers' permission."
                .to_string()
        } else {
            err.chars().take(200).collect::<String>()
        };
        bail!("Hugging Face FLUX error ({status}): {clean}");
    }
    let bytes = resp.bytes().await?.to_vec();
    std::fs::create_dir_all(out_dir)?;
    let slug_base = crate::skills::slugify_skill_name(&prompt.chars().take(36).collect::<String>());
    let suffix = &uuid::Uuid::new_v4().to_string()[..6];
    let path = out_dir.join(format!("{slug_base}-{suffix}.png"));
    std::fs::write(&path, &bytes)?;

    Ok(NanoBananaResult {
        path,
        model: "huggingface/FLUX.1-schnell ($0 free)".into(),
        caption: Some("Generated via Hugging Face FLUX.1-schnell".into()),
        bytes_written: bytes.len(),
    })
}

/// Cloudflare Workers AI FLUX enforces `maxLength: 2048` on `/prompt` (HTTP 400 code 5006).
pub const CLOUDFLARE_MAX_PROMPT_CHARS: usize = 2048;

/// Clamp a prompt to Cloudflare's 2048-character limit, breaking cleanly at a word boundary
/// when possible so UTF-8 boundaries and prompt readability are preserved.
pub fn clamp_cloudflare_prompt(prompt: &str) -> String {
    let trimmed = prompt.trim();
    if trimmed.chars().count() <= CLOUDFLARE_MAX_PROMPT_CHARS {
        return trimmed.to_string();
    }
    let truncated: String = trimmed.chars().take(CLOUDFLARE_MAX_PROMPT_CHARS).collect();
    if let Some(pos) = truncated.rfind(char::is_whitespace)
        && pos >= truncated.len() / 2
    {
        return truncated[..pos].trim_end().to_string();
    }
    truncated.trim_end().to_string()
}

/// Build the Cloudflare Workers AI `@cf/black-forest-labs/flux-1-schnell` JSON payload.
/// Uses `"steps": 4` (Cloudflare rejects `"num_steps"` with HTTP 400 code 5006) and clamps
/// `prompt` to `<= 2048` chars.
pub fn build_cloudflare_flux_request_body(prompt: &str) -> Value {
    json!({
        "prompt": clamp_cloudflare_prompt(prompt),
        "steps": 4
    })
}

/// Generate a FREE FLUX.1-schnell raster image via Cloudflare Workers AI.
pub async fn generate_cloudflare_flux_image(
    prompt: &str,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let account = std::env::var("CF_ACCOUNT_ID")
        .or_else(|_| std::env::var("CLOUDFLARE_ACCOUNT_ID"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .context(
            "Cloudflare Account ID & API Token not saved yet. Press [k] in /dev-studio or open https://dash.cloudflare.com/profile/api-tokens",
        )?;
    let token = std::env::var("CF_API_TOKEN")
        .or_else(|_| std::env::var("CLOUDFLARE_API_TOKEN"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .context(
            "Cloudflare API Token not saved yet. Press [k] in /dev-studio or open https://dash.cloudflare.com/profile/api-tokens",
        )?;
    generate_cloudflare_flux_image_with_creds(prompt, &account, &token, out_dir).await
}

pub async fn generate_cloudflare_flux_image_with_creds(
    prompt: &str,
    account: &str,
    token: &str,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let url = format!(
        "https://api.cloudflare.com/client/v4/accounts/{}/ai/run/@cf/black-forest-labs/flux-1-schnell",
        account.trim()
    );
    let client = crate::http::shared_http_client();
    let req_body = build_cloudflare_flux_request_body(prompt);
    let resp = crate::http::send_with_transient_retry(|| {
        client
            .post(&url)
            .timeout(Duration::from_secs(90))
            .bearer_auth(token.trim())
            .json(&req_body)
    })
    .await
    .context("failed calling Cloudflare Workers AI FLUX")?;
    let status = resp.status();
    let val: Value = resp
        .json()
        .await
        .context("failed parsing Cloudflare response")?;
    if !status.is_success() {
        bail!("Cloudflare Workers AI error ({status}): {val}");
    }
    let b64 = val
        .pointer("/result/image")
        .and_then(|v| v.as_str())
        .context("Cloudflare response missing result.image base64")?;
    let bytes = decode_base64(b64)?;

    std::fs::create_dir_all(out_dir)?;
    let slug_base = crate::skills::slugify_skill_name(&prompt.chars().take(36).collect::<String>());
    let suffix = &uuid::Uuid::new_v4().to_string()[..6];
    let path = out_dir.join(format!("{slug_base}-{suffix}.png"));
    std::fs::write(&path, &bytes)?;

    Ok(NanoBananaResult {
        path,
        model: "cloudflare/flux-1-schnell ($0 free)".into(),
        caption: Some("Generated via Cloudflare Workers AI FLUX.1-schnell".into()),
        bytes_written: bytes.len(),
    })
}

/// Generate a raster image via Agnes AI (`https://apihub.agnes-ai.com/v1/images/generations`)
/// using `agnes-image-2.1-flash` or `agnes-image-2.0-flash`.
pub async fn generate_agnes_image_with_key(
    prompt: &str,
    model_id: &str,
    api_key: &str,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let url = "https://apihub.agnes-ai.com/v1/images/generations";
    let client = crate::http::shared_http_client();
    let req_body = json!({
        "model": model_id,
        "prompt": prompt.trim(),
        "size": "1024x1024",
    });
    let resp = crate::http::send_with_transient_retry(|| {
        client
            .post(url)
            .timeout(Duration::from_secs(180))
            .bearer_auth(api_key.trim())
            .json(&req_body)
    })
    .await
    .context("failed calling Agnes AI image generation API")?;
    let status = resp.status();
    let val: Value = resp
        .json()
        .await
        .context("failed parsing Agnes AI response JSON")?;
    if !status.is_success() {
        bail!("Agnes AI error ({status}): {val}");
    }

    let bytes = if let Some(b64) = val.pointer("/data/0/b64_json").and_then(|v| v.as_str()) {
        decode_base64(b64)?
    } else if let Some(img_url) = val.pointer("/data/0/url").and_then(|v| v.as_str()) {
        client
            .get(img_url)
            .send()
            .await
            .context("failed downloading Agnes AI output image URL")?
            .error_for_status()?
            .bytes()
            .await?
            .to_vec()
    } else {
        bail!("Agnes AI response missing `data[0].b64_json` or `data[0].url`");
    };

    std::fs::create_dir_all(out_dir)?;
    let slug_base = crate::skills::slugify_skill_name(&prompt.chars().take(36).collect::<String>());
    let suffix = &uuid::Uuid::new_v4().to_string()[..6];
    let path = out_dir.join(format!("{slug_base}-{suffix}.png"));
    std::fs::write(&path, &bytes)?;

    Ok(NanoBananaResult {
        path,
        model: format!("agnes-ai/{model_id}"),
        caption: Some(format!("Generated via Agnes AI ({model_id})")),
        bytes_written: bytes.len(),
    })
}

/// Minimal pure-Rust RFC 4648 base64 decoder (zero extra crate dependencies).
fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;

    for b in input.bytes() {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => bail!("invalid base64 byte: {b}"),
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_payload_and_decodes_inline_png() {
        let req = build_nano_banana_request_body(
            "A warm editorial illustration of a solo founder",
            &[],
            None,
        )
        .unwrap();
        assert_eq!(
            req.pointer("/generationConfig/responseModalities/0")
                .and_then(|v| v.as_str()),
            Some("IMAGE")
        );

        // Minimal base64 for "PNGDATA" -> "UE5HREFUQQ=="
        let fake_resp = json!({
            "candidates": [{
                "content": {
                    "parts": [
                        { "text": "Generated editorial hero" },
                        { "inlineData": { "mimeType": "image/png", "data": "UE5HREFUQQ==" } }
                    ]
                }
            }]
        });
        let extracted = extract_image_from_gemini_response(&fake_resp).unwrap();
        assert_eq!(extracted.mime_type, "image/png");
        assert_eq!(extracted.bytes, b"PNGDATA");
        assert_eq!(
            extracted.caption.as_deref(),
            Some("Generated editorial hero")
        );
    }

    #[test]
    fn embeds_reference_inline_data_before_text_and_sets_aspect_ratio() {
        let tmp = std::env::temp_dir().join(format!("quel-gemini-ref-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let png = tmp.join("subject.png");
        std::fs::write(&png, b"PNGDATA").unwrap();
        let missing = tmp.join("missing.jpg");
        let body = build_nano_banana_request_body(
            "Create a bold YouTube thumbnail with this person",
            &[png.clone(), missing],
            Some("16:9"),
        )
        .unwrap();
        let parts = body
            .pointer("/contents/0/parts")
            .and_then(|v| v.as_array())
            .unwrap();
        assert_eq!(parts.len(), 2, "missing files must be skipped cleanly");
        assert_eq!(parts[0]["inlineData"]["mimeType"], "image/png");
        assert_eq!(parts[0]["inlineData"]["data"], "UE5HREFUQQ==");
        assert_eq!(
            parts[1]["text"].as_str(),
            Some("Create a bold YouTube thumbnail with this person")
        );
        assert_eq!(
            body.pointer("/generationConfig/imageConfig/aspectRatio")
                .and_then(|v| v.as_str()),
            Some("16:9")
        );
        let no_ar = build_nano_banana_request_body("plain", &[], None).unwrap();
        assert!(no_ar.pointer("/generationConfig/imageConfig").is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cloudflare_flux_request_body_uses_steps_never_num_steps() {
        let body = build_cloudflare_flux_request_body("  minimalist dark graphite hero card  ");
        assert_eq!(
            body.get("prompt").and_then(|v| v.as_str()),
            Some("minimalist dark graphite hero card")
        );
        assert_eq!(body.get("steps").and_then(|v| v.as_u64()), Some(4));
        assert!(body.get("num_steps").is_none());
        let raw = serde_json::to_string(&body).unwrap();
        assert!(raw.contains("\"steps\":4"));
        assert!(!raw.contains("num_steps"));

        // Prompts exceeding Cloudflare's 2048-char limit must be clamped cleanly
        let long_prompt = "editorial swiss typography ".repeat(120);
        assert!(long_prompt.chars().count() > CLOUDFLARE_MAX_PROMPT_CHARS);
        let clamped_body = build_cloudflare_flux_request_body(&long_prompt);
        let clamped_prompt = clamped_body.get("prompt").and_then(|v| v.as_str()).unwrap();
        assert!(clamped_prompt.chars().count() <= CLOUDFLARE_MAX_PROMPT_CHARS);
        assert!(!clamped_prompt.is_empty());
    }
}
