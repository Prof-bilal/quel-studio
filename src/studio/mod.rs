pub mod gemini_image;
pub mod svg_render;

pub use svg_render::{
    generate_local_brand_svg_image, render_svg_string_to_png, render_svg_string_to_png_exact,
};

pub use gemini_image::{
    ExtractedGeminiImage, NanoBananaModel, NanoBananaResult, build_nano_banana_request_body,
    extract_image_from_gemini_response, generate_agnes_image_with_key,
    generate_cloudflare_flux_image, generate_cloudflare_flux_image_with_creds,
    generate_huggingface_flux_image, generate_huggingface_flux_image_with_token,
    generate_nano_banana_image, generate_pollinations_flux_image, resolve_gemini_api_key,
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailSpec {
    pub title: String,
    pub subtitle: String,
    pub badge: String,
    pub width: u32,
    pub height: u32,
}

/// Generate a crisp Graphite Dark (#141518) + Warm Amber (#FFBD4E) SVG thumbnail
/// in pure Rust.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_svg_with_requested_size() {
        let svg = generate_brand_svg(&ThumbnailSpec {
            title: "Quel TUI".into(),
            subtitle: "0.0% Idle CPU".into(),
            badge: "QUEL".into(),
            width: 640,
            height: 360,
        });
        assert!(svg.contains("width=\"640\" height=\"360\""));
        assert!(svg.contains("#141518"));
        assert!(svg.contains("#FFBD4E"));
    }
}
