pub mod capture;
pub mod gemini_image;
pub mod http_image;
pub mod manual_web;
pub mod svg_render;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailSpec {
    pub title: String,
    pub subtitle: String,
    pub badge: String,
    pub width: u32,
    pub height: u32,
}

/// Generate a crisp Graphite Dark (#141518) + Warm Amber (#FFBD4E) SVG thumbnail in pure Rust.
pub fn generate_brand_svg(spec: &ThumbnailSpec) -> String {
    let title = xml_escape(&spec.title);
    let subtitle = xml_escape(&spec.subtitle);
    let badge = xml_escape(&spec.badge);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">
  <rect width="100%" height="100%" fill="#141518"/>
  <rect x="48" y="48" width="{iw}" height="{ih}" fill="#1C1E23" stroke="#2B2E36" stroke-width="2"/>
  <rect x="88" y="92" width="220" height="44" fill="#FFBD4E"/>
  <text x="108" y="122" font-family="monospace" font-size="24" font-weight="bold" fill="#141518">{badge}</text>
  <text x="88" y="260" font-family="monospace" font-size="56" font-weight="bold" fill="#E6E8EC">{title}</text>
  <text x="88" y="330" font-family="monospace" font-size="28" fill="#7C828E">{subtitle}</text>
</svg>"##,
        w = spec.width,
        h = spec.height,
        iw = spec.width.saturating_sub(96),
        ih = spec.height.saturating_sub(96),
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[derive(Debug, Clone)]
pub struct NanoBananaResult {
    pub path: PathBuf,
    pub model: String,
    pub caption: Option<String>,
    pub bytes_written: usize,
    pub review: Option<StudioReview>,
}

/// Result of the built-in visual/text review pass. For vector templates it
/// checks layout bounds, text overlap, truncation, and prompt content coverage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioReview {
    pub template: String,
    pub width: u32,
    pub height: u32,
    pub passed: bool,
    pub attempts: u32,
    pub prompt_coverage: u8,
    pub checks: Vec<String>,
    pub warnings: Vec<String>,
}

/// Clean, pluggable image provider list. Every remote provider is BYOK and
/// fails with a clear setup error when its key is missing. There is no silent
/// fallback to any third-party provider.
///
/// Free/local:
/// - `LocalSvg` (offline resvg)
/// - `CloudflareWorkersAi` (BYOK free-tier account + token)
/// - `HuggingFaceInference` (BYOK HF token)
/// - `ManualShots` ($0 clipboard prompt bridge + `shots/` drop folder)
///
/// BYOK:
/// - `GeminiNanoBanana3` (`gemini-nano-banana-3`)
/// - `OpenAiGptImage` (`gpt-image-2.6`)
/// - `FalAi` (optional)
/// - `OpenRouterImage` (optional)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageGenProvider {
    LocalSvg,
    CloudflareWorkersAi,
    HuggingFaceInference,
    GeminiNanoBanana3,
    OpenAiGptImage,
    FalAi,
    OpenRouterImage,
    ManualShots,
}

pub const GEMINI_NANO_BANANA_3_MODEL: &str = "gemini-nano-banana-3";
pub const OPENAI_GPT_IMAGE_MODEL: &str = "gpt-image-2.6";

impl ImageGenProvider {
    pub const ALL: &'static [ImageGenProvider] = &[
        ImageGenProvider::LocalSvg,
        ImageGenProvider::CloudflareWorkersAi,
        ImageGenProvider::HuggingFaceInference,
        ImageGenProvider::GeminiNanoBanana3,
        ImageGenProvider::OpenAiGptImage,
        ImageGenProvider::FalAi,
        ImageGenProvider::OpenRouterImage,
        ImageGenProvider::ManualShots,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::CloudflareWorkersAi => "Cloudflare Workers AI FLUX ($0 free · BYOK account + token)",
            Self::HuggingFaceInference => "Hugging Face Inference FLUX (BYOK HF token)",
            Self::LocalSvg => "Local SVG ($0 offline · pure Rust resvg)",
            Self::GeminiNanoBanana3 => {
                "Google Nano Banana 3 (gemini-nano-banana-3 · BYOK Gemini key)"
            }
            Self::OpenAiGptImage => "OpenAI GPT Image (gpt-image-2.6 · BYOK OpenAI key)",
            Self::FalAi => "fal.ai FLUX (BYOK fal key)",
            Self::OpenRouterImage => "OpenRouter Image (BYOK OpenRouter key)",
            Self::ManualShots => "Manual Shots Drop ($0 · clipboard prompt + shots/ folder)",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::CloudflareWorkersAi => "cloudflare_workers_ai",
            Self::HuggingFaceInference => "huggingface_inference",
            Self::LocalSvg => "local_svg",
            Self::GeminiNanoBanana3 => "gemini_nano_banana_3",
            Self::OpenAiGptImage => "openai_gpt_image",
            Self::FalAi => "fal_ai",
            Self::OpenRouterImage => "openrouter_image",
            Self::ManualShots => "manual_shots",
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        let low = s.trim().to_lowercase();
        // Backwards-compatible aliases for saved settings and storyboards.
        let alias = match low.as_str() {
            "local_brand_svg" | "localbrandsvg" => Some(Self::LocalSvg),
            "cloudflare_flux" | "cloudflarefluxfree" => Some(Self::CloudflareWorkersAi),
            "huggingface_flux" | "huggingfaceflux" => Some(Self::HuggingFaceInference),
            "manual_web_pack" | "manualwebpack" => Some(Self::ManualShots),
            _ => None,
        };
        alias.or_else(|| {
            Self::ALL
                .iter()
                .copied()
                .find(|p| p.key() == low || p.label().eq_ignore_ascii_case(s.trim()))
        })
    }

    pub fn next(self) -> Self {
        let all = Self::ALL;
        let idx = all.iter().position(|p| *p == self).unwrap_or(0);
        all[(idx + 1) % all.len()]
    }

    /// Environment variables / keychain aliases this provider needs.
    pub fn required_credentials(self) -> &'static [&'static str] {
        match self {
            Self::LocalSvg | Self::ManualShots => &[],
            Self::CloudflareWorkersAi => &[
                "CLOUDFLARE_ACCOUNT_ID (keychain: cloudflare_account_id)",
                "CLOUDFLARE_API_TOKEN (keychain: cloudflare_api_token)",
            ],
            Self::HuggingFaceInference => &["HUGGINGFACE_API_TOKEN or HF_TOKEN (keychain: hf_token)"],
            Self::GeminiNanoBanana3 => &["GEMINI_API_KEY or GOOGLE_API_KEY (keychain: gemini_api_key)"],
            Self::OpenAiGptImage => &["OPENAI_API_KEY (keychain: openai_api_key)"],
            Self::FalAi => &["FAL_API_KEY (keychain: fal_api_key)"],
            Self::OpenRouterImage => &["OPENROUTER_API_KEY (keychain: openrouter_api_key)"],
        }
    }

    pub fn is_remote(self) -> bool {
        !matches!(self, Self::LocalSvg | Self::ManualShots)
    }
}

/// BYOK credentials for every image adapter. Missing values are errors, not
/// silent substitutions.
#[derive(Debug, Clone, Default)]
pub struct ImageCredentials {
    pub cloudflare_account_id: Option<String>,
    pub cloudflare_api_token: Option<String>,
    pub hf_token: Option<String>,
    pub gemini_api_key: Option<String>,
    pub openai_api_key: Option<String>,
    pub fal_api_key: Option<String>,
    pub openrouter_api_key: Option<String>,
}

fn env_nonempty(names: &[&str]) -> Option<String> {
    for name in names {
        if let Ok(v) = std::env::var(name) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

impl ImageCredentials {
    pub fn from_env() -> Self {
        Self {
            cloudflare_account_id: env_nonempty(&["CLOUDFLARE_ACCOUNT_ID", "CF_ACCOUNT_ID"]),
            cloudflare_api_token: env_nonempty(&["CLOUDFLARE_API_TOKEN", "CF_API_TOKEN"]),
            hf_token: env_nonempty(&["HUGGINGFACE_API_TOKEN", "HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"]),
            gemini_api_key: env_nonempty(&["GEMINI_API_KEY", "GOOGLE_API_KEY"]),
            openai_api_key: env_nonempty(&["OPENAI_API_KEY"]),
            fal_api_key: env_nonempty(&["FAL_API_KEY", "FAL_KEY"]),
            openrouter_api_key: env_nonempty(&["OPENROUTER_API_KEY"]),
        }
    }

    pub fn overlay(&mut self, other: &ImageCredentials) {
        fn merge(dst: &mut Option<String>, src: &Option<String>) {
            if dst.as_deref().map(str::trim).unwrap_or("").is_empty()
                && let Some(v) = src.as_deref().map(str::trim)
                && !v.is_empty()
            {
                *dst = Some(v.to_string());
            }
        }
        merge(&mut self.cloudflare_account_id, &other.cloudflare_account_id);
        merge(&mut self.cloudflare_api_token, &other.cloudflare_api_token);
        merge(&mut self.hf_token, &other.hf_token);
        merge(&mut self.gemini_api_key, &other.gemini_api_key);
        merge(&mut self.openai_api_key, &other.openai_api_key);
        merge(&mut self.fal_api_key, &other.fal_api_key);
        merge(&mut self.openrouter_api_key, &other.openrouter_api_key);
    }
}

fn nonempty(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

/// Extra controls shared by remote image adapters.
#[derive(Debug, Clone, Default)]
pub struct ImageGenOptions {
    pub aspect_ratio: Option<String>,
    /// Transparent background (Gemini Nano Banana 3, OpenAI GPT Image).
    pub transparent_background: bool,
    /// Ask the provider for layered asset output (Nano Banana 3).
    pub layered: bool,
    /// Ask the provider for SVG output (Nano Banana 3; rasterized locally).
    pub svg_output: bool,
    /// Ask for a flare/sunburst light treatment (OpenAI GPT Image).
    pub flare_sunburst: bool,
    pub reference_images: Vec<PathBuf>,
    pub project_dir: Option<PathBuf>,
    /// Optional URL to open for the Manual Shots Drop fallback.
    pub web_pack_open_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImageGenRequest {
    pub prompt: String,
    pub out_dir: PathBuf,
    /// Target pixel width (0 = derive from aspect ratio).
    pub width: u32,
    /// Target pixel height (0 = derive from aspect ratio).
    pub height: u32,
    pub options: ImageGenOptions,
}

impl ImageGenRequest {
    pub fn new(prompt: impl Into<String>, out_dir: impl Into<PathBuf>) -> Self {
        Self {
            prompt: prompt.into(),
            out_dir: out_dir.into(),
            width: 0,
            height: 0,
            options: ImageGenOptions::default(),
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        if self.width > 0 && self.height > 0 {
            (self.width, self.height)
        } else {
            image_dimensions_for_aspect(self.options.aspect_ratio.as_deref())
        }
    }
}

/// Standard output sizes for the aspect hints used across Studio.
pub fn image_dimensions_for_aspect(aspect: Option<&str>) -> (u32, u32) {
    match aspect.map(str::trim) {
        Some("1:1") | Some("square") => (1024, 1024),
        Some("4:5") | Some("portrait") => (896, 1120),
        Some("9:16") | Some("vertical") => (720, 1280),
        Some("2:1") => (1280, 640),
        Some("3:2") => (1200, 800),
        Some("3:1") => (1536, 512),
        Some("4:3") => (1024, 768),
        Some("16:10") => (1280, 800),
        _ => (1280, 720),
    }
}

fn missing_key_error(provider: ImageGenProvider) -> anyhow::Error {
    anyhow::anyhow!(
        "{} is not configured. Set {} (or save it in the Quel keychain) and try again. No fallback provider is used.",
        provider.label(),
        provider.required_credentials().join(" and ")
    )
}

/// Single router entry point used by the TUI and by the video pipeline.
/// Local providers work offline. Remote providers require explicit BYOK
/// credentials and return a clear error when unconfigured.
pub async fn generate_image(
    provider: ImageGenProvider,
    req: &ImageGenRequest,
    creds: &ImageCredentials,
) -> Result<NanoBananaResult> {
    let (width, height) = req.dimensions();
    let aspect = req.options.aspect_ratio.as_deref();
    match provider {
        ImageGenProvider::LocalSvg => {
            svg_render::generate_local_brand_svg_image_with_aspect(
                &req.prompt,
                &req.out_dir,
                aspect,
            )
        }
        ImageGenProvider::ManualShots => {
            let project_dir = req.options.project_dir.clone().unwrap_or_else(|| {
                infer_project_dir(&req.out_dir)
            });
            manual_web::create_manual_web_pack(
                &req.prompt,
                &req.options.reference_images,
                &project_dir,
                &req.out_dir,
                req.options.web_pack_open_url.as_deref(),
            )
        }
        ImageGenProvider::CloudflareWorkersAi => {
            let account = nonempty(&creds.cloudflare_account_id)
                .ok_or_else(|| missing_key_error(provider))?;
            let token = nonempty(&creds.cloudflare_api_token)
                .ok_or_else(|| missing_key_error(provider))?;
            http_image::generate_cloudflare_flux_image_with_creds(
                &req.prompt,
                account,
                token,
                &req.out_dir,
            )
            .await
        }
        ImageGenProvider::HuggingFaceInference => {
            let token = nonempty(&creds.hf_token).ok_or_else(|| missing_key_error(provider))?;
            http_image::generate_huggingface_flux_image(&req.prompt, token, &req.out_dir).await
        }
        ImageGenProvider::GeminiNanoBanana3 => {
            let key = nonempty(&creds.gemini_api_key)
                .ok_or_else(|| missing_key_error(provider))?;
            http_image::generate_gemini_nano_banana_3_image(
                &req.prompt,
                key,
                aspect,
                req.options.transparent_background,
                req.options.layered,
                req.options.svg_output,
                &req.out_dir,
            )
            .await
        }
        ImageGenProvider::OpenAiGptImage => {
            let key = nonempty(&creds.openai_api_key)
                .ok_or_else(|| missing_key_error(provider))?;
            http_image::generate_openai_gpt_image(
                &req.prompt,
                key,
                width,
                height,
                req.options.transparent_background,
                req.options.flare_sunburst,
                &req.out_dir,
            )
            .await
        }
        ImageGenProvider::FalAi => {
            let key = nonempty(&creds.fal_api_key).ok_or_else(|| missing_key_error(provider))?;
            http_image::generate_fal_flux_image(&req.prompt, key, width, height, &req.out_dir).await
        }
        ImageGenProvider::OpenRouterImage => {
            let key = nonempty(&creds.openrouter_api_key)
                .ok_or_else(|| missing_key_error(provider))?;
            http_image::generate_openrouter_image(&req.prompt, key, aspect, &req.out_dir).await
        }
    }
}

fn infer_project_dir(out_dir: &Path) -> PathBuf {
    // Typical out_dir: <project>/.quel/media/images
    let mut cur = out_dir.to_path_buf();
    for _ in 0..4 {
        if cur.file_name().and_then(|n| n.to_str()) == Some(".quel") {
            return cur.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
        }
        if let Some(parent) = cur.parent() {
            cur = parent.to_path_buf();
        } else {
            break;
        }
    }
    out_dir.to_path_buf()
}

pub use http_image::{
    generate_cloudflare_flux_image_with_creds, generate_huggingface_flux_image,
    generate_gemini_nano_banana_3_image, generate_openai_gpt_image,
};
pub use gemini_image::{
    ExtractedGeminiImage, NanoBananaModel, build_nano_banana_request_body,
    extract_image_from_gemini_response, generate_agnes_image_with_key,
    generate_cloudflare_flux_image, generate_huggingface_flux_image_with_token,
    generate_nano_banana_image, generate_pollinations_flux_image, resolve_gemini_api_key,
};
pub use manual_web::{
    MediaInboxImport, create_manual_web_pack, import_media_inbox, manual_web_pack_text,
};
pub use svg_render::{
    generate_local_brand_svg_image, generate_local_brand_svg_image_with_aspect,
    prompt_prefers_vector_template, render_svg_string_to_png, render_svg_string_to_png_exact,
    render_svg_to_png_file,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!("quel-img-router-{label}-{}", uuid::Uuid::new_v4()))
    }

    #[tokio::test]
    async fn every_remote_provider_without_keys_returns_clear_error() {
        let tmp = temp_dir("missing-keys");
        let creds = ImageCredentials::default();
        for provider in ImageGenProvider::ALL.iter().copied() {
            if !provider.is_remote() {
                continue;
            }
            let req = ImageGenRequest::new("a clean product hero", &tmp);
            let err = generate_image(provider, &req, &creds)
                .await
                .expect_err("missing key must error");
            let msg = format!("{err:#}");
            assert!(
                msg.contains("not configured"),
                "provider {provider:?} error should explain setup, got: {msg}"
            );
            assert!(
                msg.contains("No fallback provider"),
                "provider {provider:?} must not claim a silent fallback: {msg}"
            );
            for needed in provider.required_credentials() {
                let first = needed.split_whitespace().next().unwrap_or(needed);
                assert!(
                    msg.contains(first),
                    "provider {provider:?} error should name {first}, got: {msg}"
                );
            }
            assert!(!tmp.exists(), "no files should be written on missing key");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn local_svg_provider_renders_clean_png_offline() {
        let tmp = temp_dir("local-svg");
        let mut req = ImageGenRequest::new(
            "Benchmark card: Rust daemon = 0.47 MB, Python = 10.89 MB",
            &tmp,
        );
        req.options.aspect_ratio = Some("16:9".into());
        let res = generate_image(ImageGenProvider::LocalSvg, &req, &ImageCredentials::default())
            .await
            .expect("local svg renders offline");
        assert!(res.path.exists());
        let bytes = std::fs::read(&res.path).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(res.model.contains("resvg"));
        assert!(res.path.with_extension("svg").exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn provider_keys_round_trip_and_cycle() {
        for p in ImageGenProvider::ALL {
            assert_eq!(ImageGenProvider::from_str_loose(p.key()), Some(*p));
            assert_eq!(ImageGenProvider::from_str_loose(p.label()), Some(*p));
            assert_ne!(p.next(), *p);
        }
        assert_eq!(ImageGenProvider::ALL.len(), 8);
        assert_eq!(ImageGenProvider::from_str_loose("cloudflare_flux"), Some(ImageGenProvider::CloudflareWorkersAi));
        assert_eq!(ImageGenProvider::from_str_loose("local_brand_svg"), Some(ImageGenProvider::LocalSvg));
        assert!(
            !ImageGenProvider::ALL
                .iter()
                .any(|p| p.key().to_lowercase().contains("pollin"))
        );
    }

    #[tokio::test]
    async fn manual_web_pack_copies_prompt_and_watches_inbox() {
        let tmp = temp_dir("web-pack");
        let project = tmp.join("project");
        let out_dir = project.join(".quel/media/images");
        let inbox = project.join(".quel/media_inbox");
        std::fs::create_dir_all(&inbox).unwrap();
        // Drop a 1x1 PNG into the inbox before the pack runs.
        let tiny_png: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I',
            b'H', b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06,
            0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, b'I', b'D',
            b'A', b'T', 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d,
            0x0a, 0x2d, b'b', 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xae, 0x42,
            0x60, 0x82,
        ];
        std::fs::write(inbox.join("hero.png"), tiny_png).unwrap();
        let req = ImageGenRequest {
            prompt: "Studio hero shot of a brass bot".into(),
            out_dir: out_dir.clone(),
            width: 0,
            height: 0,
            options: ImageGenOptions {
                aspect_ratio: Some("16:9".into()),
                reference_images: vec![project.join("refs/one.png")],
                project_dir: Some(project.clone()),
                ..Default::default()
            },
        };
        let res = generate_image(
            ImageGenProvider::ManualShots,
            &req,
            &ImageCredentials::default(),
        )
        .await
        .expect("manual web pack runs");
        assert!(res.path.exists(), "pack file exists: {:?}", res.path);
        let pack = std::fs::read_to_string(&res.path).unwrap();
        assert!(pack.contains("Studio hero shot of a brass bot"));
        assert!(pack.contains("refs/one.png"));
        assert!(pack.contains(".quel/media_inbox"));
        assert!(res.caption.unwrap_or_default().contains("Manual Shots"));
        // Inbox image was auto-imported into the project media folder.
        let imported: Vec<_> = std::fs::read_dir(project.join(".quel/media/images"))
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("png"))
            .collect();
        assert_eq!(imported.len(), 1, "inbox png should be imported");
        assert!(!inbox.join("hero.png").exists(), "inbox file moves out");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
