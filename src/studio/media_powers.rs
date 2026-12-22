use crate::studio::{ThumbnailSpec, build_reel_ffmpeg_args, generate_brand_svg};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageGenProvider {
    PollinationsFluxFree,
    NanoBananaFlash,
    NanoBananaLite,
    NanoBananaPro,
    AgnesImage21Flash,
    AgnesImage20Flash,
    HuggingFaceFluxFree,
    CloudflareFluxFree,
    FluxKontext,
    LocalBrandSvg,
}

impl ImageGenProvider {
    pub const ALL: &'static [ImageGenProvider] = &[
        ImageGenProvider::PollinationsFluxFree,
        ImageGenProvider::NanoBananaFlash,
        ImageGenProvider::NanoBananaLite,
        ImageGenProvider::NanoBananaPro,
        ImageGenProvider::AgnesImage21Flash,
        ImageGenProvider::AgnesImage20Flash,
        ImageGenProvider::HuggingFaceFluxFree,
        ImageGenProvider::CloudflareFluxFree,
        ImageGenProvider::FluxKontext,
        ImageGenProvider::LocalBrandSvg,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PollinationsFluxFree => "Pollinations FLUX ($0 · No API Key!)",
            Self::NanoBananaFlash => "Nano Banana 3 Flash (gemini-3.1-flash-image)",
            Self::NanoBananaLite => "Nano Banana 2 Lite (gemini-3.1-flash-lite-image)",
            Self::NanoBananaPro => "Nano Banana Pro (gemini-3-pro-image)",
            Self::AgnesImage21Flash => "Agnes AI 2.1 Flash (agnes-image-2.1-flash)",
            Self::AgnesImage20Flash => "Agnes AI 2.0 Flash (agnes-image-2.0-flash)",
            Self::HuggingFaceFluxFree => "Hugging Face FLUX.1-schnell ($0 Free)",
            Self::CloudflareFluxFree => "Cloudflare Workers AI FLUX ($0 Free)",
            Self::FluxKontext => "FLUX.2 / Kontext (fal.ai / Colab GPU)",
            Self::LocalBrandSvg => "Local Brand SVG ($0 Offline · Pure Rust)",
        }
    }

    pub fn est_cost_usd(self) -> f64 {
        match self {
            Self::PollinationsFluxFree
            | Self::HuggingFaceFluxFree
            | Self::CloudflareFluxFree
            | Self::LocalBrandSvg => 0.0,
            Self::AgnesImage20Flash => 0.02,
            Self::AgnesImage21Flash => 0.03,
            Self::NanoBananaLite => 0.034,
            Self::NanoBananaFlash => 0.067,
            Self::NanoBananaPro => 0.134,
            Self::FluxKontext => 0.025,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::PollinationsFluxFree => Self::NanoBananaFlash,
            Self::NanoBananaFlash => Self::NanoBananaLite,
            Self::NanoBananaLite => Self::NanoBananaPro,
            Self::NanoBananaPro => Self::AgnesImage21Flash,
            Self::AgnesImage21Flash => Self::AgnesImage20Flash,
            Self::AgnesImage20Flash => Self::HuggingFaceFluxFree,
            Self::HuggingFaceFluxFree => Self::CloudflareFluxFree,
            Self::CloudflareFluxFree => Self::FluxKontext,
            Self::FluxKontext => Self::LocalBrandSvg,
            Self::LocalBrandSvg => Self::PollinationsFluxFree,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::PollinationsFluxFree => "pollinations",
            Self::NanoBananaFlash => "nano_banana_flash",
            Self::NanoBananaLite => "nano_banana_lite",
            Self::NanoBananaPro => "nano_banana_pro",
            Self::AgnesImage21Flash => "agnes_21_flash",
            Self::AgnesImage20Flash => "agnes_20_flash",
            Self::HuggingFaceFluxFree => "huggingface_flux",
            Self::CloudflareFluxFree => "cloudflare_flux",
            Self::FluxKontext => "flux_kontext",
            Self::LocalBrandSvg => "local_svg",
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        let low = s.trim().to_lowercase();
        Self::ALL
            .iter()
            .copied()
            .find(|p| p.key() == low || p.label().eq_ignore_ascii_case(s.trim()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoGenProvider {
    HyperFrames,
    Remotion,
    SeedanceWan,
    Kling,
    GoogleVeo,
}

impl VideoGenProvider {
    pub const ALL: &'static [VideoGenProvider] = &[
        VideoGenProvider::HyperFrames,
        VideoGenProvider::Remotion,
        VideoGenProvider::SeedanceWan,
        VideoGenProvider::Kling,
        VideoGenProvider::GoogleVeo,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::HyperFrames => "HyperFrames ($0 · Apache-2.0 HTML/CSS/GSAP · npx hyperframes)",
            Self::Remotion => "Remotion ($0 local · React/TS composition)",
            Self::SeedanceWan => "Seedance / Wan (Fast I2V/T2V via fal.ai)",
            Self::Kling => "Kling 3.0/4.0 (Motion & Physics)",
            Self::GoogleVeo => "Google Veo (Vertex AI)",
        }
    }

    pub fn est_cost_per_5s_usd(self) -> f64 {
        match self {
            Self::HyperFrames | Self::Remotion => 0.0,
            Self::SeedanceWan => 0.12,
            Self::Kling => 0.28,
            Self::GoogleVeo => 0.35,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::HyperFrames => Self::Remotion,
            Self::Remotion => Self::SeedanceWan,
            Self::SeedanceWan => Self::Kling,
            Self::Kling => Self::GoogleVeo,
            Self::GoogleVeo => Self::HyperFrames,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::HyperFrames => "hyperframes",
            Self::Remotion => "remotion",
            Self::SeedanceWan => "seedance_wan",
            Self::Kling => "kling",
            Self::GoogleVeo => "google_veo",
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        let low = s.trim().to_lowercase();
        Self::ALL.iter().copied().find(|p| p.key() == low)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImageStyleArchetype {
    Auto,
    Technical,
    Informative,
    Diagram,
    Editorial,
    UiMockup,
    Photo,
    Thumbnail,
}

impl ImageStyleArchetype {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Technical => "technical",
            Self::Informative => "informative",
            Self::Diagram => "diagram",
            Self::Editorial => "editorial",
            Self::UiMockup => "ui-mockup",
            Self::Photo => "photo",
            Self::Thumbnail => "thumbnail",
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "technical" | "tech" | "schematic" | "blueprint" => Some(Self::Technical),
            "informative" | "info" | "infographic" => Some(Self::Informative),
            "diagram" | "flow" | "flowchart" | "architecture" => Some(Self::Diagram),
            "editorial" | "hero" | "poster" | "blog" => Some(Self::Editorial),
            "ui-mockup" | "ui" | "mockup" | "wireframe" | "screen" => Some(Self::UiMockup),
            "photo" | "photorealistic" | "realistic" | "camera" => Some(Self::Photo),
            "thumbnail" | "youtube-thumbnail" | "yt-thumbnail" | "yt" | "cover" | "banner"
            | "vlog" => Some(Self::Thumbnail),
            _ => None,
        }
    }
}

/// Parse `/image [--type <type>] <prompt>` into `(archetype, remaining_prompt)`.
pub fn parse_image_command_args(raw_args: &str) -> (ImageStyleArchetype, String) {
    let tokens: Vec<&str> = raw_args.split_whitespace().collect();
    let mut archetype = ImageStyleArchetype::Auto;
    let mut rest = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i];
        if tok.eq_ignore_ascii_case("--type") {
            if let Some(val) = tokens.get(i + 1)
                && let Some(parsed) = ImageStyleArchetype::from_str_loose(val)
            {
                archetype = parsed;
                i += 2;
                continue;
            }
        } else if let Some(val) = tok
            .strip_prefix("--type=")
            .or_else(|| tok.strip_prefix("--TYPE="))
            && let Some(parsed) = ImageStyleArchetype::from_str_loose(val)
        {
            archetype = parsed;
            i += 1;
            continue;
        }
        rest.push(tok);
        i += 1;
    }
    (archetype, rest.join(" "))
}

/// Classify `Auto` into a concrete `ImageStyleArchetype` from prompt intent.
pub fn classify_image_archetype(
    prompt: &str,
    requested: ImageStyleArchetype,
) -> ImageStyleArchetype {
    if requested != ImageStyleArchetype::Auto {
        return requested;
    }
    let low = prompt.to_lowercase();
    if low.contains("thumbnail")
        || low.contains("youtube")
        || contains_word(&low, "yt")
        || contains_word(&low, "cover")
        || contains_word(&low, "banner")
        || contains_word(&low, "vlog")
        || VERTICAL_WORDS.iter().any(|w| contains_word(&low, w))
    {
        ImageStyleArchetype::Thumbnail
    } else if low.contains("diagram")
        || low.contains("flowchart")
        || low.contains("sequence")
        || low.contains("pipeline")
        || low.contains("state machine")
        || low.contains("architecture")
    {
        ImageStyleArchetype::Diagram
    } else if low.contains("ui")
        || low.contains("mockup")
        || low.contains("dashboard")
        || low.contains("wireframe")
        || low.contains("screen")
        || low.contains("interface")
    {
        ImageStyleArchetype::UiMockup
    } else if low.contains("infographic")
        || low.contains("comparison")
        || low.contains("benchmark")
        || low.contains("cheat sheet")
        || low.contains("breakdown")
        || low.contains("explainer")
    {
        ImageStyleArchetype::Informative
    } else if low.contains("schematic")
        || low.contains("blueprint")
        || low.contains("kernel")
        || low.contains("bwrap")
        || low.contains("sandbox")
        || low.contains("hardware")
        || low.contains("circuit")
    {
        ImageStyleArchetype::Technical
    } else if low.contains("photo")
        || low.contains("portrait")
        || low.contains("35mm")
        || low.contains("bokeh")
        || low.contains("camera")
        || low.contains("studio shot")
    {
        ImageStyleArchetype::Photo
    } else {
        ImageStyleArchetype::Editorial
    }
}

fn contains_word(low: &str, word: &str) -> bool {
    low.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok == word)
}

const VERTICAL_WORDS: &[&str] = &[
    "reel", "reels", "short", "shorts", "story", "stories", "vertical",
];

/// Explicit prompt aspect intent, in precedence order: vertical -> square -> landscape.
fn explicit_aspect_ratio(prompt: &str) -> Option<&'static str> {
    let low = prompt.to_lowercase();
    if low.contains("9:16") || VERTICAL_WORDS.iter().any(|w| contains_word(&low, w)) {
        return Some("9:16");
    }
    if low.contains("1:1") || contains_word(&low, "avatar") || contains_word(&low, "square") {
        return Some("1:1");
    }
    if low.contains("16:9") {
        return Some("16:9");
    }
    None
}

/// Resolve an image aspect ratio from prompt intent; Thumbnail defaults to 16:9 only when no explicit ratio is given.
pub fn resolve_image_aspect_ratio(
    prompt: &str,
    requested: ImageStyleArchetype,
) -> Option<&'static str> {
    if let Some(ratio) = explicit_aspect_ratio(prompt) {
        return Some(ratio);
    }
    if classify_image_archetype(prompt, requested) == ImageStyleArchetype::Thumbnail {
        return Some("16:9");
    }
    None
}

pub const REFERENCE_IMAGE_LOCK: &str = "REFERENCE IMAGE LOCK: Use the EXACT person, facial identity, expression, object, logo, or screenshot shown in the attached reference image(s). Do NOT replace the subject with a generic person or stock asset. Cut out / integrate the exact reference subject cleanly with matched lighting, crisp edges, and strong foreground-background separation.";

/// Lightweight prompt-director step: classifies `Auto` and rewrites a raw request into a concrete,
/// non-generic visual prompt with composition, color palette, typography rules, and negative constraints.
pub fn direct_image_prompt(
    raw_prompt: &str,
    requested: ImageStyleArchetype,
) -> (ImageStyleArchetype, String) {
    direct_image_prompt_with_refs(raw_prompt, requested, false)
}

/// Prompt director with an optional strict subject-lock prefix when reference images are attached.
pub fn direct_image_prompt_with_refs(
    raw_prompt: &str,
    requested: ImageStyleArchetype,
    has_refs: bool,
) -> (ImageStyleArchetype, String) {
    let resolved = classify_image_archetype(raw_prompt, requested);
    let clean_raw = raw_prompt.trim();
    if clean_raw.contains("Negative constraints:") {
        let body = clean_raw.to_string();
        let directed = if has_refs && !body.contains("REFERENCE IMAGE LOCK:") {
            format!("{REFERENCE_IMAGE_LOCK}\n{body}")
        } else {
            body
        };
        return (resolved, directed);
    }
    let (composition, palette, typography) = match resolved {
        ImageStyleArchetype::Technical => (
            "Orthographic crisp technical schematic with clean isometric callout lines and generous whitespace",
            "Matte graphite #141518, blueprint slate #3B516B, crisp white #ECEEF2, warm amber #FFBD4E highlights",
            "Monospace sans labels, max 3-4 words per callout, sharp 1px leader lines, zero overlapping text",
        ),
        ImageStyleArchetype::Informative => (
            "Structured 3-zone visual explainer / bento grid with clear hierarchy and numbered focal anchors",
            "Deep slate #121316 background, card surface #191B20, emerald #4ADE80 & amber #FFBD4E accents",
            "Bold geometric sans headline (<=5 words), clean tabular sublabels, high-contrast legibility",
        ),
        ImageStyleArchetype::Diagram => (
            "Clean left-to-right vector architecture diagram with rounded nodes and orthogonal directional arrows",
            "Off-white #F8FAFC or deep charcoal #121316 canvas, cobalt #3B82F6, emerald #10B981, subtle #262932 strokes",
            "Crisp node titles (1-3 words max), clear directional flow labels, zero clutter",
        ),
        ImageStyleArchetype::Editorial => (
            "Minimalist editorial hero composition with 40% clean negative space and strong single focal silhouette",
            "Warm charcoal #141518, muted stone #828A99, signature amber #FFBD4E rim light",
            "No embedded body paragraphs; if title is needed use a single ultra-clean 2-4 word display mark",
        ),
        ImageStyleArchetype::UiMockup => (
            "Flat crisp product UI mockup framed cleanly on a calm studio backdrop with sharp 1px hairlines",
            "Graphite #121316 & #191B20 surfaces, #ECEEF2 text, #60A5FA & #FFBD4E active states",
            "Authentic UI micro-typography, aligned columns, realistic data density, zero lorem ipsum",
        ),
        ImageStyleArchetype::Photo => (
            "Authentic 35mm editorial photography, natural directional key light, subtle shallow depth of field",
            "True-to-life filmic color grading, rich shadows, warm skin/material highlights, zero oversaturation",
            "Zero overlaid text or captions",
        ),
        ImageStyleArchetype::Thumbnail => match explicit_aspect_ratio(clean_raw) {
            Some("9:16") => (
                "High-impact 9:16 vertical Shorts/Reels thumbnail framing with a clear hero foreground subject anchored on the upper or lower third, dramatic rim lighting, and clean background depth separation",
                "Punchy high-contrast color palette with saturated focal accents and deep clean shadows — zero stock-photo flatness",
                "At most 2-4 huge ultra-legible bold words only if text is requested; zero cluttered tiny text",
            ),
            Some("1:1") => (
                "High-impact 1:1 square thumbnail framing with a clear centered or rule-of-thirds foreground subject, dramatic rim lighting and clean background depth separation",
                "Punchy high-contrast color palette with saturated focal accents and deep clean shadows — zero stock-photo flatness",
                "At most 2-4 huge ultra-legible bold words only if text is requested; zero cluttered tiny text",
            ),
            _ => (
                "High-impact 16:9 YouTube thumbnail framing with a clear foreground subject anchored on the left or right third, dramatic rim lighting and clean background depth separation",
                "Punchy high-contrast color palette with saturated focal accents and deep clean shadows — zero stock-photo flatness",
                "At most 2-4 huge ultra-legible bold words only if text is requested; zero cluttered tiny text",
            ),
        },
        ImageStyleArchetype::Auto => unreachable!(),
    };

    let directed = format!(
        "{clean_raw}. Style archetype: {}. Composition: {composition}. Color palette: {palette}. Typography rules: {typography}. Negative constraints: no generic glowing purple/cyan AI brain clichés, no garbled watermark text, no cluttered busy background, no plastic 3D stock look.",
        resolved.label()
    );
    let directed = if has_refs && !directed.contains("REFERENCE IMAGE LOCK:") {
        format!("{REFERENCE_IMAGE_LOCK}\n{directed}")
    } else {
        directed
    };
    (resolved, directed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AspectPreset {
    Landscape16x9,
    Portrait9x16,
    Square1x1,
}

impl AspectPreset {
    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Landscape16x9 => (1280, 720),
            Self::Portrait9x16 => (1080, 1920),
            Self::Square1x1 => (1080, 1080),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Landscape16x9 => "16:9 YouTube (1280x720)",
            Self::Portrait9x16 => "9:16 Reels/Shorts (1080x1920)",
            Self::Square1x1 => "1:1 Carousel (1080x1080)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreativePowerKind {
    ImageGen,
    VideoGen,
    VideoCreator,
}

impl CreativePowerKind {
    pub fn command(self) -> &'static str {
        match self {
            Self::ImageGen => "/imagegen",
            Self::VideoGen => "/videogen",
            Self::VideoCreator => "/videocreator",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoStylePreset {
    Explainer,
    MarketingLaunch,
    YouTubeVideo,
    XShortForm,
    TechnicalDemo,
}

impl VideoStylePreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Explainer => {
                "Explainer / Editorial (Warm Paper #FAF7F2 or Deep Indigo #111827 · Character Art · Clear Diagrams)"
            }
            Self::MarketingLaunch => {
                "Marketing / Launch (Apple/Linear Kinetic Lighting · Rich Brand Gradients · Bold Display Type)"
            }
            Self::YouTubeVideo => {
                "YouTube 16:9 (Chapter Title Cards · Nano Banana B-Roll · Lower-Thirds · 8s Pattern Interrupts)"
            }
            Self::XShortForm => {
                "X / Reels Short-Form (Instant 2s Hook · Bold Bouncy Word-Synced Captions · High-Contrast)"
            }
            Self::TechnicalDemo => {
                "Technical / Code Demo (Clean IDE & Architecture Visuals · Zero Cluttered Gray Grids)"
            }
        }
    }
}

/// Automatically select a rich, tailored visual style preset from the user's prompt
/// (NEVER repeats a boring generic gray-grid template!).
pub fn detect_video_style_preset(user_idea: &str) -> VideoStylePreset {
    let s = user_idea.to_lowercase();
    if s.contains("youtube") || s.contains("yt ") || s.contains("chapter") {
        VideoStylePreset::YouTubeVideo
    } else if s.contains("x video")
        || s.contains("twitter")
        || s.contains("reel")
        || s.contains("short")
        || s.contains("tiktok")
    {
        VideoStylePreset::XShortForm
    } else if s.contains("marketing")
        || s.contains("launch")
        || s.contains("promo")
        || s.contains("ad ")
        || s.contains("product")
    {
        VideoStylePreset::MarketingLaunch
    } else if s.contains("explain")
        || s.contains("character")
        || s.contains("story")
        || s.contains("non-tech")
        || s.contains("tutorial")
    {
        VideoStylePreset::Explainer
    } else {
        VideoStylePreset::TechnicalDemo
    }
}

/// Detect prompts that need exact vector output instead of a generative raster model.
pub fn is_svg_vector_request(prompt: &str) -> bool {
    let low = prompt.to_ascii_lowercase();
    [
        "benchmark",
        "chart",
        "comparison",
        "compare",
        "diagram",
        "architecture",
        "flowchart",
        "flow chart",
        "graph",
        "data card",
        "text card",
        "infographic",
        " vs ",
    ]
    .iter()
    .any(|needle| low.contains(needle))
}

/// Build the 4-Stage Research-First Art-Director prompt so bots NEVER generate generic AI slop
/// or repeat the same gray-grid look. Includes Nano Banana 3 image strategy, automatic TTS voiceover,
/// word-synced captions, and mandatory HyperFrames pre-render visual QA (`lint` + `snapshot`).
pub fn build_creative_director_prompt(
    kind: CreativePowerKind,
    user_idea: &str,
    provider_label: &str,
) -> String {
    let style = detect_video_style_preset(user_idea);
    let tts = crate::studio::tts::detect_best_tts_engine();
    let deliverable = match kind {
        CreativePowerKind::ImageGen => {
            "a studio-grade raster PNG image via Gemini Nano Banana 3 (`agy` subscription $0 first, or `gemini-3.1-flash-image` / `gemini-3-pro-image` API; saved to `.quel/media/images/`)"
        }
        CreativePowerKind::VideoGen => {
            "a deterministic, voiced video clip using HyperFrames (`npx hyperframes`) + Nano Banana 3 raster visuals + auto-TTS voiceover (saved to `.quel/media/clips/`)"
        }
        CreativePowerKind::VideoCreator => {
            "a complete voiced, captioned multi-scene video using HyperFrames (`npx hyperframes`) + Nano Banana 3 visuals + auto-TTS + pre-render QA (saved to `.quel/media/clips/`)"
        }
    };

    let audio_and_qa = if matches!(
        kind,
        CreativePowerKind::VideoGen | CreativePowerKind::VideoCreator
    ) {
        format!(
            "\n5. [AUTO-VOICEOVER & CAPTIONS (MANDATORY — NEVER SILENT)]:\n\
             - Generate natural voiceover audio using `{tts_label}`:\n\
               `{tts_cmd}`\n\
             - Run `npx hyperframes normalize-audio` and `npx hyperframes transcribe` for word-level timestamps.\n\
             - Sync every HyperFrames scene `data-duration` to exact voiceover duration so speech is NEVER cut off, and render synced captions.\n\
             6. [MANDATORY HYPERFRAMES VISUAL QA BEFORE FINAL RENDER]:\n\
             - Run `npx hyperframes lint --json` (fix ALL layout overflow, contrast & timeline errors).\n\
             - Run `npx hyperframes snapshot --range 0,10` and `npx hyperframes measure frames --every 30` to catch overlapping text or clipped frames BEFORE running `npx hyperframes render --quality high --fps 30`.",
            tts_label = tts.label(),
            tts_cmd = tts.cli_recipe(),
        )
    } else {
        String::new()
    };

    let provider_low = provider_label.to_ascii_lowercase();
    let local_svg_provider = provider_low.contains("local brand svg")
        || provider_low.contains("local_svg")
        || provider_low.contains("local svg");
    let data_visual_request = is_svg_vector_request(user_idea);
    let svg_protocol = if kind == CreativePowerKind::ImageGen
        && (local_svg_provider || data_visual_request)
    {
        "\n\n=== EXACT VECTOR SVG PROTOCOL ([[QUEL_RENDER_SVG]]) ===\n\
         When the active provider is LocalBrandSvg OR the user asks for a benchmark, chart, comparison, diagram, architecture visual, or clean text/data card, DO NOT send text-heavy graphics to FLUX.\n\
         Instead, output one self-contained, clean 16:9 (viewBox=\"0 0 1600 900\") SVG inside:\n\
         [[QUEL_RENDER_SVG]]<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1600 900\">...</svg>[[/QUEL_RENDER_SVG]]\n\
         Use the exact real numbers, labels, and units from the user request. Use crisp system sans-serif/monospace fonts (`Inter, DejaVu Sans, sans-serif` and `DejaVu Sans Mono, monospace`). Keep generous whitespace, zero clipped text, and zero gridline clutter.\n\
         Quel extracts the SVG and renders it locally with pure-Rust resvg into `.svg` + 2x `.png` in under 50ms at $0 offline."
    } else {
        ""
    };

    format!(
        "=== QUEL STUDIO CREATIVE DIRECTOR PROTOCOL ({}) ===\n\
         Target Deliverable: {deliverable}\n\
         Selected Engine: {provider_label}\n\
         Auto-Matched Visual Style: {}\n\
         User Request: \"{idea}\"\n\
         CRITICAL RULES:\n\
         - NEVER repeat a boring default gray background with grid lines unless explicitly requested.\n\
         - NEVER jump straight into generic AI slop. Follow these stages strictly:\n\
         1. [UNDERSTAND]: Identify purpose, audience, mood, aspect ratio (16:9 / 9:16 / 1:1), and bespoke palette. Ask 1-2 crisp questions only if critical info is missing.\n\
         2. [RESEARCH]: Research real visual references, motion/typography patterns, and editorial layouts tailored to this exact format.\n\
         3. [ART DIRECTION PLAN]: Write a crisp Creative Brief (Concept, Bespoke Palette hex codes, Visual Assets to generate via Gemini Nano Banana 3, Typography, Negative Constraints).\n\
         4. [GENERATE REAL VISUAL ASSETS]: Generate crisp raster PNG visuals/characters via Gemini Nano Banana 3 (`agy` subscription $0 or `gemini-3.1-flash-image` / `gemini-3-pro-image`) and save to `.quel/media/images/` (embed real PNGs inside HyperFrames HTML — avoid crude placeholder boxes).{audio_and_qa}{svg_protocol}\n\
         Save final output in `.quel/media/` so the user can press `[o]` in `/dev-studio` immediately.",
        kind.command(),
        style.label(),
        idea = user_idea.trim(),
    )
}

/// Mandatory dry-run cost estimate evaluated before spending any paid media API credits.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaCostEstimate {
    pub power: String,
    pub provider: String,
    pub est_usd: f64,
    pub requires_approval: bool,
    pub note: String,
}

pub fn estimate_imagegen_cost(provider: ImageGenProvider, count: u32) -> MediaCostEstimate {
    let est_usd = provider.est_cost_usd() * (count.max(1) as f64);
    MediaCostEstimate {
        power: "imagegen".into(),
        provider: provider.label().into(),
        est_usd,
        requires_approval: est_usd > 0.0,
        note: match provider {
            ImageGenProvider::LocalBrandSvg => "Pure-Rust local SVG ($0.00, 0.00 MiB idle)".into(),
            ImageGenProvider::PollinationsFluxFree => {
                "Free zero-API-key FLUX raster generation ($0.00)".into()
            }
            ImageGenProvider::HuggingFaceFluxFree => {
                "Free tier FLUX.1-schnell via HF_TOKEN ($0.00)".into()
            }
            ImageGenProvider::CloudflareFluxFree => {
                "Free tier FLUX.1-schnell via Cloudflare Workers AI ($0.00)".into()
            }
            _ => "Paid API call — gated by Warden /approve before spending credits".into(),
        },
    }
}

pub fn estimate_videogen_cost(provider: VideoGenProvider, duration_secs: u32) -> MediaCostEstimate {
    let blocks = duration_secs.max(5).div_ceil(5) as f64;
    let est_usd = provider.est_cost_per_5s_usd() * blocks;
    let is_free_local = est_usd == 0.0;
    MediaCostEstimate {
        power: "videogen".into(),
        provider: provider.label().into(),
        est_usd,
        requires_approval: !is_free_local,
        note: if is_free_local {
            "Deterministic local render ($0.00 · 0.00 MiB idle · Apache-2.0 HyperFrames default)"
                .into()
        } else {
            "Async paid clip generation — mandatory /approve cost gate before API dispatch".into()
        },
    }
}

/// Scene step inside a `videocreator` programmatic video storyboard.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoryboardScene {
    pub index: usize,
    pub duration_secs: u32,
    pub visual_prompt: String,
    pub caption: String,
    pub tool: String, // "imagegen" | "videogen" | "remotion" | "typst"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoCreatorPlan {
    pub title: String,
    pub aspect: AspectPreset,
    pub scenes: Vec<StoryboardScene>,
    pub ffmpeg_args: Vec<String>,
    pub total_est_usd: f64,
}

/// Build an end-to-end `videocreator` storyboard + FFmpeg assembly plan from a topic.
pub fn build_videocreator_plan(
    title: &str,
    aspect: AspectPreset,
    image_provider: ImageGenProvider,
    video_provider: VideoGenProvider,
    output_mp4: &Path,
) -> VideoCreatorPlan {
    let scenes = vec![
        StoryboardScene {
            index: 1,
            duration_secs: 3,
            visual_prompt: format!("Crisp title card: {title}"),
            caption: format!("{title} — measured in production"),
            tool: "imagegen".into(),
        },
        StoryboardScene {
            index: 2,
            duration_secs: 5,
            visual_prompt: format!("Animated HTML/CSS/GSAP terminal demo & code diff for {title}"),
            caption: "3.76 MiB idle RAM · 0.0% idle CPU · Warden sandboxed".into(),
            tool: match video_provider {
                VideoGenProvider::HyperFrames => "hyperframes".into(),
                VideoGenProvider::Remotion => "remotion".into(),
                _ => "videogen".into(),
            },
        },
        StoryboardScene {
            index: 3,
            duration_secs: 5,
            visual_prompt: format!("Cinematic B-roll motion clip illustrating {title}"),
            caption: "Local + VPS + Colab GPU burst in one binary".into(),
            tool: "videogen".into(),
        },
        StoryboardScene {
            index: 4,
            duration_secs: 2,
            visual_prompt: "Clean CTA slide with repo link".into(),
            caption: "Try Quel today — MIT/Apache-2.0".into(),
            tool: "typst".into(),
        },
    ];

    let total_est_usd = image_provider.est_cost_usd() + video_provider.est_cost_per_5s_usd();
    let ffmpeg_args = build_reel_ffmpeg_args(Path::new("stitched_raw.mp4"), output_mp4, false);

    VideoCreatorPlan {
        title: title.trim().to_string(),
        aspect,
        scenes,
        ffmpeg_args,
        total_est_usd,
    }
}

/// Scan `.quel/media/images/`, `.quel/media/clips/`, `.quel/media/`, and `studio/**` on disk
/// so `/dev-studio` always shows real generated SVGs, PNGs, JPGs, WebPs, and MP4s!
pub fn scan_local_media_assets(workspace_root: &Path) -> Vec<crate::models::StudioAsset> {
    let dirs = [
        workspace_root.join(".quel/media/images"),
        workspace_root.join(".quel/media/clips"),
        workspace_root.join(".quel/media"),
        workspace_root.join("studio"),
    ];
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for dir in dirs {
        scan_media_dir_bounded(&dir, 4, &mut seen, &mut found);
    }

    // Newest first
    found.sort_by_key(|a| std::cmp::Reverse(a.0));

    found
        .into_iter()
        .enumerate()
        .map(|(idx, (_, path))| studio_asset_from_path(idx, path))
        .collect()
}

fn scan_media_dir_bounded(
    dir: &Path,
    depth: u8,
    seen: &mut std::collections::HashSet<PathBuf>,
    found: &mut Vec<(std::time::SystemTime, PathBuf)>,
) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if depth > 0 {
                scan_media_dir_bounded(&p, depth - 1, seen, found);
            }
            continue;
        }
        if !p.is_file() {
            continue;
        }
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .unwrap_or_default();
        if !matches!(
            ext.as_str(),
            "svg" | "png" | "jpg" | "jpeg" | "webp" | "mp4" | "webm" | "mov"
        ) {
            continue;
        }
        let dedup_key = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if seen.insert(dedup_key) {
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            found.push((mtime, p));
        }
    }
}

pub fn studio_asset_from_path(idx: usize, path: PathBuf) -> crate::models::StudioAsset {
    let fname = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "asset".into());
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("file")
        .to_uppercase();
    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let kb = (bytes as f64) / 1024.0;
    let rel_or_abs = path.to_string_lossy().to_string();

    let mut preview = vec![
        "┏━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┓".into(),
        format!(
            "┃  [{}]  {:<41}┃",
            ext,
            fname.chars().take(41).collect::<String>()
        ),
        format!("┃  Size: {:<8.1} KiB                              ┃", kb),
        "┃  Press [o] to open in system viewer (xdg-open)   ┃".into(),
        "┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛".into(),
    ];
    if ext == "SVG"
        && let Ok(raw) = std::fs::read_to_string(&path)
    {
        preview.push(String::new());
        preview.push("SVG Source Preview:".into());
        for line in raw.lines().take(8) {
            preview.push(line.chars().take(72).collect());
        }
    }

    crate::models::StudioAsset {
        id: format!("M-{:02}", idx + 1),
        title: fname,
        kind: format!("{ext} ({kb:.1} KiB)"),
        resolution: if matches!(ext.as_str(), "MP4" | "WEBM" | "MOV") {
            "Video".into()
        } else {
            "Image".into()
        },
        protocol: format!("Press [o] -> xdg-open {rel_or_abs}"),
        preview_art: preview,
        metadata: rel_or_abs.clone(),
        path: Some(std::path::PathBuf::from(rel_or_abs)),
    }
}

/// Execute `$0` local `imagegen` (pure-Rust SVG) and save to `<out_dir>/<slug>.svg`.
pub fn render_local_imagegen_svg(
    title: &str,
    subtitle: &str,
    aspect: AspectPreset,
    out_dir: &Path,
) -> Result<PathBuf> {
    let (width, height) = aspect.dimensions();
    let svg = generate_brand_svg(&ThumbnailSpec {
        title: title.to_string(),
        subtitle: subtitle.to_string(),
        badge: "QUEL STUDIO".into(),
        width,
        height,
    });
    std::fs::create_dir_all(out_dir)
        .with_context(|| format!("failed creating media dir {}", out_dir.display()))?;
    let slug = crate::skills::slugify_skill_name(title);
    let path = out_dir.join(format!("{slug}.svg"));
    std::fs::write(&path, svg).with_context(|| format!("failed writing {}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paid_media_requires_approval_and_local_svg_is_zero_cost() {
        let free = estimate_imagegen_cost(ImageGenProvider::LocalBrandSvg, 1);
        assert_eq!(free.est_usd, 0.0);
        assert!(!free.requires_approval);

        let paid_img = estimate_imagegen_cost(ImageGenProvider::FluxKontext, 2);
        assert!(paid_img.requires_approval);
        assert!(paid_img.est_usd > 0.0);

        let paid_vid = estimate_videogen_cost(VideoGenProvider::GoogleVeo, 10);
        assert!(paid_vid.requires_approval);
        assert!(paid_vid.est_usd >= 0.70);
    }

    #[test]
    fn thumbnail_classification_aspect_ratio_and_reference_lock() {
        let prompt = "add my pic and create a youtube thumbnail";
        assert_eq!(
            classify_image_archetype(prompt, ImageStyleArchetype::Auto),
            ImageStyleArchetype::Thumbnail
        );
        assert_eq!(
            resolve_image_aspect_ratio(prompt, ImageStyleArchetype::Auto),
            Some("16:9")
        );
        assert_eq!(
            resolve_image_aspect_ratio(
                "make a youtube short vertical cover",
                ImageStyleArchetype::Auto
            ),
            Some("9:16")
        );
        assert_eq!(
            resolve_image_aspect_ratio("square 1:1 YouTube thumbnail", ImageStyleArchetype::Auto),
            Some("1:1")
        );
        assert_eq!(
            resolve_image_aspect_ratio("16:9 product diagram", ImageStyleArchetype::Auto),
            Some("16:9")
        );
        let (_, square_directed) = direct_image_prompt_with_refs(
            "square 1:1 YouTube thumbnail",
            ImageStyleArchetype::Auto,
            true,
        );
        assert!(square_directed.contains("High-impact 1:1 square thumbnail framing"));
        let (resolved, directed) =
            direct_image_prompt_with_refs(prompt, ImageStyleArchetype::Auto, true);
        assert_eq!(resolved, ImageStyleArchetype::Thumbnail);
        assert!(directed.starts_with("REFERENCE IMAGE LOCK:"));
        assert!(directed.contains("Use the EXACT person"));
        assert!(directed.contains("High-impact 16:9 YouTube thumbnail framing"));
        assert!(directed.contains("zero stock-photo flatness"));
        assert!(directed.contains("2-4 huge ultra-legible bold words"));
        let (_, no_refs) = direct_image_prompt_with_refs(
            "technical kernel diagram",
            ImageStyleArchetype::Auto,
            false,
        );
        assert!(!no_refs.contains("REFERENCE IMAGE LOCK"));
    }

    #[test]
    fn builds_videocreator_storyboard_and_writes_local_svg() {
        let plan = build_videocreator_plan(
            "Quel v0.1 Launch",
            AspectPreset::Portrait9x16,
            ImageGenProvider::LocalBrandSvg,
            VideoGenProvider::SeedanceWan,
            Path::new("launch_reel.mp4"),
        );
        assert_eq!(plan.scenes.len(), 4);
        assert!(plan.ffmpeg_args.contains(&"+faststart".to_string()));

        let tmp = std::env::temp_dir().join(format!("quel-media-test-{}", uuid::Uuid::new_v4()));
        let svg_path = render_local_imagegen_svg(
            "Quel Launch",
            "3.76 MiB Idle RAM",
            AspectPreset::Landscape16x9,
            &tmp,
        )
        .unwrap();
        assert!(svg_path.exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
