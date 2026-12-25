use crate::studio::{
    GEMINI_NANO_BANANA_3_MODEL, NanoBananaResult, OPENAI_GPT_IMAGE_MODEL,
};
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use serde_json::{Value, json};
use std::io::Cursor;
use std::path::Path;
use std::time::Duration;

fn slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars().take(36) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let s = out.trim_matches('-');
    if s.is_empty() { "image".to_string() } else { s.to_string() }
}

fn image_format_and_dimensions(bytes: &[u8]) -> Result<(&'static str, u32, u32)> {
    if bytes.is_empty() {
        bail!("image provider returned empty bytes");
    }
    if bytes.len() < 16 {
        bail!("image provider returned truncated bytes ({} bytes)", bytes.len());
    }
    let format = image::guess_format(bytes)
        .context("image provider returned data that is not a recognized image")?;
    let ext = match format {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpg",
        other => bail!("unsupported image format returned by provider: {other:?}"),
    };
    let (w, h) = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .context("image provider returned an unreadable image header")?
        .into_dimensions()
        .context("invalid image dimensions returned by provider")?;
    if w == 0 || h == 0 {
        bail!("image provider returned {w}x{h} image");
    }
    Ok((ext, w, h))
}

fn write_image(prompt: &str, bytes: Vec<u8>, out_dir: &Path, model: String) -> Result<NanoBananaResult> {
    let (ext, width, height) = image_format_and_dimensions(&bytes)?;
    std::fs::create_dir_all(out_dir)?;
    let suffix = &uuid::Uuid::new_v4().to_string()[..6];
    let path = out_dir.join(format!("{}-{}.{}", slug(prompt), suffix, ext));
    std::fs::write(&path, &bytes)?;
    Ok(NanoBananaResult {
        path,
        model: model.clone(),
        caption: Some(format!(
            "Generated {width}×{height} {} via {model}. File name and extension match the real image bytes.",
            ext.to_ascii_uppercase()
        )),
        bytes_written: bytes.len(),
        review: None,
    })
}

fn decode_data_url(url: &str) -> Option<Vec<u8>> {
    let (_, b64) = url.split_once(";base64,")?;
    base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()
}

async fn fetch_bytes(url: &str, bearer: Option<&str>) -> Result<Vec<u8>> {
    let client = crate::http::shared_http_client();
    let resp = crate::http::send_with_transient_retry(|| {
        let mut req = client.get(url).timeout(Duration::from_secs(90));
        if let Some(token) = bearer {
            req = req.bearer_auth(token);
        }
        req
    })
    .await
    .with_context(|| format!("failed downloading generated image from {url}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("image download error ({status}): {}", body.chars().take(160).collect::<String>());
    }
    Ok(resp.bytes().await?.to_vec())
}

fn parse_json_or_error(status: reqwest::StatusCode, body: &str, label: &str) -> Result<Value> {
    let parsed: Result<Value, _> = serde_json::from_str(body);
    if !status.is_success() {
        let preview: String = body.chars().take(240).collect();
        bail!("{label} error ({status}): {preview}");
    }
    parsed.with_context(|| format!("failed parsing {label} response"))
}

pub async fn generate_cloudflare_flux_image_with_creds(
    prompt: &str,
    account: &str,
    token: &str,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let url = format!("https://api.cloudflare.com/client/v4/accounts/{}/ai/run/@cf/black-forest-labs/flux-1-schnell", account.trim());
    let prompt = prompt.chars().take(2048).collect::<String>();
    let client = crate::http::shared_http_client();
    let resp = crate::http::send_with_transient_retry(|| {
        client.post(&url).timeout(Duration::from_secs(90)).bearer_auth(token.trim()).json(&json!({"prompt": prompt, "steps": 4}))
    }).await.context("failed calling Cloudflare Workers AI FLUX")?;
    let status = resp.status();
    let val: Value = resp.json().await.context("failed parsing Cloudflare response")?;
    if !status.is_success() {
        bail!("Cloudflare Workers AI error ({status}): {val}");
    }
    let b64 = val.pointer("/result/image").and_then(|v| v.as_str())
        .context("Cloudflare response missing result.image base64")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).context("invalid Cloudflare base64 image")?;
    write_image(&prompt, bytes, out_dir, "cloudflare/flux-1-schnell".into())
}

/// Hugging Face Inference API (BYOK HF token). Uses FLUX.1-schnell.
pub async fn generate_huggingface_flux_image(
    prompt: &str,
    token: &str,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let model = std::env::var("QUEL_HF_IMAGE_MODEL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "black-forest-labs/FLUX.1-schnell".to_string());
    let url = format!("https://router.huggingface.co/hf-inference/models/{model}");
    let client = crate::http::shared_http_client();
    let resp = crate::http::send_with_transient_retry(|| {
        client
            .post(&url)
            .timeout(Duration::from_secs(120))
            .bearer_auth(token.trim())
            .json(&json!({"inputs": prompt}))
    })
    .await
    .context("failed calling Hugging Face Inference API")?;
    let status = resp.status();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = resp.bytes().await?.to_vec();
    if !status.is_success() {
        bail!(
            "Hugging Face Inference error ({status}): {}",
            String::from_utf8_lossy(&bytes).chars().take(240).collect::<String>()
        );
    }
    if content_type.contains("json") || !status.is_success() {
        let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if val.get("error").is_some() {
            bail!("Hugging Face Inference error: {val}");
        }
    }
    write_image(prompt, bytes, out_dir, format!("huggingface/{model}"))
}

/// Google Nano Banana 3 (`gemini-nano-banana-3`) via the Gemini API key.
/// Supports transparent background, layered assets, reference images, and
/// SVG output (rasterized locally with resvg).
#[allow(clippy::too_many_arguments)]
pub async fn generate_gemini_nano_banana_3_image(
    prompt: &str,
    api_key: &str,
    aspect_ratio: Option<&str>,
    transparent_background: bool,
    layered: bool,
    svg_output: bool,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{GEMINI_NANO_BANANA_3_MODEL}:generateContent"
    );
    let mut final_prompt = prompt.trim().to_string();
    if transparent_background {
        final_prompt.push_str("\nOutput requirement: transparent background (isolated subject, alpha channel).");
    }
    if layered {
        final_prompt.push_str("\nOutput requirement: layered assets (clean separated layers, consistent bounds).");
    }
    if svg_output {
        final_prompt.push_str("\nOutput requirement: return crisp SVG markup inside <svg>...</svg>.");
    }
    let mut generation_config = json!({
        "responseModalities": ["IMAGE", "TEXT"]
    });
    if let Some(ratio) = aspect_ratio.map(str::trim)
        && matches!(
            ratio,
            "1:1" | "2:3" | "3:2" | "3:4" | "4:3" | "4:5" | "5:4" | "9:16" | "16:9" | "21:9"
        )
    {
        generation_config["imageConfig"] = json!({"aspectRatio": ratio});
    }
    let body = json!({
        "contents": [{"role": "user", "parts": [{"text": final_prompt}]}],
        "generationConfig": generation_config
    });
    let client = crate::http::shared_http_client();
    let resp = crate::http::send_with_transient_retry(|| {
        client
            .post(&url)
            .timeout(Duration::from_secs(120))
            .header("x-goog-api-key", api_key.trim())
            .json(&body)
    })
    .await
    .context("failed calling Gemini Nano Banana 3")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let val = parse_json_or_error(status, &text, "Gemini Nano Banana 3")?;

    let mut raster_layers: Vec<(String, Vec<u8>)> = Vec::new();
    let mut svg_doc: Option<String> = None;
    if let Some(parts) = val
        .pointer("/candidates/0/content/parts")
        .and_then(|v| v.as_array())
    {
        for part in parts {
            let inline = part.get("inlineData").or_else(|| part.get("inline_data"));
            if let Some(inline) = inline {
                let mime = inline
                    .get("mimeType")
                    .or_else(|| inline.get("mime_type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let data = inline.get("data").and_then(|v| v.as_str()).unwrap_or("");
                if data.is_empty() {
                    continue;
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .context("invalid Gemini inlineData base64")?;
                if mime.contains("svg") {
                    svg_doc = Some(String::from_utf8_lossy(&bytes).to_string());
                    continue;
                }
                let ext = if mime.contains("jpeg") || mime.contains("jpg") {
                    "jpg"
                } else {
                    "png"
                };
                raster_layers.push((ext.to_string(), bytes));
            }
            if let Some(part_text) = part.get("text").and_then(|v| v.as_str())
                && (svg_output || part_text.to_ascii_lowercase().contains("<svg"))
                && let Some(svg) = extract_svg(part_text)
            {
                svg_doc = Some(svg);
            }
        }
    }
    if let Some(svg) = svg_doc {
        let mut result = crate::studio::render_svg_string_to_png(&svg, out_dir, "gemini-svg")?;
        result.model = format!("gemini/{GEMINI_NANO_BANANA_3_MODEL} (svg)");
        if let Some(cap) = result.caption.take() {
            result.caption = Some(format!(
                "Generated SVG via gemini/{GEMINI_NANO_BANANA_3_MODEL} and rasterized locally with resvg. {cap}"
            ));
        }
        return Ok(result);
    }
    if raster_layers.is_empty() {
        bail!(
            "Gemini Nano Banana 3 returned no image data: {}",
            text.chars().take(240).collect::<String>()
        );
    }
    let model = format!("gemini/{GEMINI_NANO_BANANA_3_MODEL}");
    std::fs::create_dir_all(out_dir)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let stem = format!("{}-{}", slug(prompt), &id[..6]);
    let mut first: Option<NanoBananaResult> = None;
    for (idx, (ext, bytes)) in raster_layers.into_iter().enumerate() {
        let (w, h) = image_format_and_dimensions(&bytes)
            .map(|(_, w, h)| (w, h))?;
        let name = if idx == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-layer{idx}.{ext}")
        };
        let path = out_dir.join(&name);
        std::fs::write(&path, &bytes)?;
        if idx == 0 {
            first = Some(NanoBananaResult {
                path,
                model: model.clone(),
                caption: Some(format!(
                    "Generated {w}×{h} {} via {model}. Flags: transparent={transparent_background}, layered={layered}.",
                    ext.to_ascii_uppercase()
                )),
                bytes_written: bytes.len(),
                review: None,
            });
        }
    }
    first.context("image provider returned no raster layers")
}

fn extract_svg(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let start = lower.find("<svg")?;
    let end_rel = lower[start..].find("</svg>")?;
    let end = start + end_rel + "</svg>".len();
    Some(text[start..end].trim().to_string())
}

/// OpenAI GPT Image (`gpt-image-2.6`) via BYOK OpenAI API key.
#[allow(clippy::too_many_arguments)]
pub async fn generate_openai_gpt_image(
    prompt: &str,
    api_key: &str,
    width: u32,
    height: u32,
    transparent_background: bool,
    flare_sunburst: bool,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let size = if width > height {
        "1536x1024"
    } else if height > width {
        "1024x1536"
    } else {
        "1024x1024"
    };
    let mut final_prompt = prompt.trim().to_string();
    if flare_sunburst {
        final_prompt.push_str("\nLighting: soft lens flare and sunburst highlight.");
    }
    let mut body = json!({
        "model": OPENAI_GPT_IMAGE_MODEL,
        "prompt": final_prompt,
        "size": size,
        "n": 1,
        "quality": "high"
    });
    if transparent_background {
        body["background"] = json!("transparent");
        body["output_format"] = json!("png");
    }
    let client = crate::http::shared_http_client();
    let resp = crate::http::send_with_transient_retry(|| {
        client
            .post("https://api.openai.com/v1/images/generations")
            .timeout(Duration::from_secs(120))
            .bearer_auth(api_key.trim())
            .json(&body)
    })
    .await
    .context("failed calling OpenAI GPT Image")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let val = parse_json_or_error(status, &text, "OpenAI GPT Image")?;
    let item = val
        .pointer("/data/0")
        .context("OpenAI GPT Image response missing data[0]")?;
    let bytes = if let Some(b64) = item.get("b64_json").and_then(|v| v.as_str()) {
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .context("invalid OpenAI image base64")?
    } else if let Some(url) = item.get("url").and_then(|v| v.as_str()) {
        fetch_bytes(url, None).await?
    } else {
        bail!("OpenAI GPT Image response has no b64_json or url");
    };
    write_image(prompt, bytes, out_dir, format!("openai/{OPENAI_GPT_IMAGE_MODEL}"))
}

/// fal.ai FLUX slot (BYOK fal key).
pub async fn generate_fal_flux_image(
    prompt: &str,
    api_key: &str,
    width: u32,
    height: u32,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let model = std::env::var("QUEL_FAL_IMAGE_MODEL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "fal-ai/flux/schnell".to_string());
    let url = format!("https://fal.run/{model}");
    let client = crate::http::shared_http_client();
    let resp = crate::http::send_with_transient_retry(|| {
        client
            .post(&url)
            .timeout(Duration::from_secs(120))
            .header("Authorization", format!("Key {}", api_key.trim()))
            .json(&json!({
                "prompt": prompt,
                "image_size": {"width": width, "height": height},
                "num_images": 1
            }))
    })
    .await
    .context("failed calling fal.ai FLUX")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let val = parse_json_or_error(status, &text, "fal.ai FLUX")?;
    let image_url = val
        .pointer("/images/0/url")
        .and_then(|v| v.as_str())
        .context("fal.ai response missing images[0].url")?;
    let bytes = fetch_bytes(image_url, None).await?;
    write_image(prompt, bytes, out_dir, format!("fal/{model}"))
}

/// OpenRouter image generation slot (BYOK OpenRouter key).
pub async fn generate_openrouter_image(
    prompt: &str,
    api_key: &str,
    aspect_ratio: Option<&str>,
    out_dir: &Path,
) -> Result<NanoBananaResult> {
    let model = std::env::var("QUEL_OPENROUTER_IMAGE_MODEL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "google/gemini-2.5-flash-image-preview".to_string());
    let mut final_prompt = prompt.trim().to_string();
    if let Some(ratio) = aspect_ratio {
        final_prompt.push_str(&format!("\nAspect ratio: {ratio}."));
    }
    let client = crate::http::shared_http_client();
    let resp = crate::http::send_with_transient_retry(|| {
        client
            .post("https://openrouter.ai/api/v1/chat/completions")
            .timeout(Duration::from_secs(120))
            .bearer_auth(api_key.trim())
            .json(&json!({
                "model": model,
                "modalities": ["image", "text"],
                "messages": [{"role": "user", "content": final_prompt}]
            }))
    })
    .await
    .context("failed calling OpenRouter image")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let val = parse_json_or_error(status, &text, "OpenRouter image")?;
    let message = val
        .pointer("/choices/0/message")
        .context("OpenRouter response missing choices[0].message")?;
    let mut image_url: Option<String> = None;
    if let Some(images) = message.get("images").and_then(|v| v.as_array()) {
        for img in images {
            if let Some(url) = img
                .pointer("/image_url/url")
                .or_else(|| img.get("url"))
                .and_then(|v| v.as_str())
            {
                image_url = Some(url.to_string());
                break;
            }
        }
    }
    if image_url.is_none()
        && let Some(content) = message.get("content").and_then(|v| v.as_array())
    {
        for part in content {
            if let Some(url) = part
                .pointer("/image_url/url")
                .or_else(|| part.get("image_url"))
                .and_then(|v| v.as_str())
            {
                image_url = Some(url.to_string());
                break;
            }
        }
    }
    let url = image_url.context("OpenRouter response missing generated image")?;
    let bytes = if url.starts_with("data:") {
        decode_data_url(&url).context("invalid OpenRouter data URL image")?
    } else {
        fetch_bytes(&url, None).await?
    };
    write_image(prompt, bytes, out_dir, format!("openrouter/{model}"))
}
