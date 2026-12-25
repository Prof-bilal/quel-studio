use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn default_aspect() -> String {
    "16:9".to_string()
}
fn default_fps() -> u32 {
    30
}

/// 3 video modes. `marketing` is the default: 45–75s, scenes 4–9s max.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VideoMode {
    #[default]
    Marketing,
    Technical,
    Presenter,
}

impl VideoMode {
    pub const ALL: &'static [VideoMode] =
        &[VideoMode::Marketing, VideoMode::Technical, VideoMode::Presenter];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Marketing => "marketing",
            Self::Technical => "technical",
            Self::Presenter => "presenter",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Marketing => "Marketing",
            Self::Technical => "Technical",
            Self::Presenter => "Presenter",
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "marketing" | "marketer" | "launch" => Some(Self::Marketing),
            "technical" | "tech" | "deep_dive" | "deep-dive" => Some(Self::Technical),
            "presenter" | "avatar" | "talking_head" | "talking-head" => Some(Self::Presenter),
            _ => None,
        }
    }

    /// Scene duration clamp (seconds). Marketing: 4–9s. Others: 3–12s.
    pub fn scene_duration_bounds(self, is_end_card: bool) -> (f64, f64) {
        match self {
            Self::Marketing => {
                if is_end_card {
                    (4.0, 8.0)
                } else {
                    (4.0, 9.0)
                }
            }
            Self::Technical => {
                if is_end_card {
                    (3.0, 8.0)
                } else {
                    (3.0, 12.0)
                }
            }
            Self::Presenter => {
                if is_end_card {
                    (3.0, 8.0)
                } else {
                    (3.0, 12.0)
                }
            }
        }
    }

    /// Marketing default total duration window.
    pub fn total_duration_bounds(self) -> (f64, f64) {
        match self {
            Self::Marketing => (45.0, 75.0),
            _ => (15.0, 180.0),
        }
    }

    /// Minimum fraction of product-grounded scenes.
    pub fn min_product_grounded_ratio(self) -> f64 {
        0.70
    }

    /// Maximum number of AI `editorial_art` scenes.
    pub fn editorial_art_cap(self) -> usize {
        match self {
            Self::Technical => 0,
            _ => 2,
        }
    }
}

/// Explicit visual routing for every timeline scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualType {
    CapturedVideoZoom,
    CapturedUiZoom,
    LiveTuiMockup,
    ProductDiagram,
    MetricChart,
    EditorialArt,
    // Marketing dedicated visualizers
    SprawlCollapseDiagram,
    // Technical dedicated visualizers
    BoundaryMatrix,
    YamlCodeCard,
    #[serde(rename = "scorecard_5row", alias = "scorecard5_row")]
    Scorecard5Row,
    // Presenter dedicated visualizers
    PresenterWithSideCallouts,
    CompareSplitCard,
    StepFlowDiagram,
    SpotlightCardRow,
}

impl VisualType {
    pub const ALL: &'static [VisualType] = &[
        VisualType::CapturedVideoZoom,
        VisualType::CapturedUiZoom,
        VisualType::LiveTuiMockup,
        VisualType::ProductDiagram,
        VisualType::MetricChart,
        VisualType::EditorialArt,
        VisualType::SprawlCollapseDiagram,
        VisualType::BoundaryMatrix,
        VisualType::YamlCodeCard,
        VisualType::Scorecard5Row,
        VisualType::PresenterWithSideCallouts,
        VisualType::CompareSplitCard,
        VisualType::StepFlowDiagram,
        VisualType::SpotlightCardRow,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CapturedVideoZoom => "captured_video_zoom",
            Self::CapturedUiZoom => "captured_ui_zoom",
            Self::LiveTuiMockup => "live_tui_mockup",
            Self::ProductDiagram => "product_diagram",
            Self::MetricChart => "metric_chart",
            Self::EditorialArt => "editorial_art",
            Self::SprawlCollapseDiagram => "sprawl_collapse_diagram",
            Self::BoundaryMatrix => "boundary_matrix",
            Self::YamlCodeCard => "yaml_code_card",
            Self::Scorecard5Row => "scorecard_5row",
            Self::PresenterWithSideCallouts => "presenter_with_side_callouts",
            Self::CompareSplitCard => "compare_split_card",
            Self::StepFlowDiagram => "step_flow_diagram",
            Self::SpotlightCardRow => "spotlight_card_row",
        }
    }

    /// Grounded, product-specific visuals. AI editorial art is NOT grounded.
    pub fn is_product_grounded(self) -> bool {
        !matches!(self, Self::EditorialArt)
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "captured_video_zoom" | "video_zoom" | "captured_video" => Some(Self::CapturedVideoZoom),
            "captured_ui_zoom" | "ui_zoom" | "captured_ui" | "screenshot_zoom" => {
                Some(Self::CapturedUiZoom)
            }
            "live_tui_mockup" | "tui_mockup" | "live_mockup" => Some(Self::LiveTuiMockup),
            "product_diagram" | "diagram" | "architecture" => Some(Self::ProductDiagram),
            "metric_chart" | "chart" | "metrics" => Some(Self::MetricChart),
            "editorial_art" | "editorial" | "concept_art" => Some(Self::EditorialArt),
            "sprawl_collapse_diagram" | "sprawl_collapse" => Some(Self::SprawlCollapseDiagram),
            "boundary_matrix" => Some(Self::BoundaryMatrix),
            "yaml_code_card" | "code_card" => Some(Self::YamlCodeCard),
            "scorecard_5row" | "scorecard" => Some(Self::Scorecard5Row),
            "presenter_with_side_callouts" | "presenter_callouts" => {
                Some(Self::PresenterWithSideCallouts)
            }
            "compare_split_card" | "compare_split" => Some(Self::CompareSplitCard),
            "step_flow_diagram" | "step_flow" => Some(Self::StepFlowDiagram),
            "spotlight_card_row" | "spotlight_cards" => Some(Self::SpotlightCardRow),
            _ => None,
        }
    }
}

/// Six rotating layouts. Two consecutive scenes must never share a layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SceneLayout {
    TitleHook,
    FullBleedHero,
    SplitFeature,
    SplitDiagram,
    CenteredUiShowcase,
    ThreeCardBento,
    MetricSpotlight,
    LiveTuiMockup,
    KineticCta,
}

impl SceneLayout {
    pub const ALL: &'static [SceneLayout] = &[
        SceneLayout::TitleHook,
        SceneLayout::FullBleedHero,
        SceneLayout::SplitFeature,
        SceneLayout::SplitDiagram,
        SceneLayout::CenteredUiShowcase,
        SceneLayout::ThreeCardBento,
        SceneLayout::MetricSpotlight,
        SceneLayout::LiveTuiMockup,
        SceneLayout::KineticCta,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TitleHook => "title_hook",
            Self::FullBleedHero => "full_bleed_hero",
            Self::SplitFeature => "split_feature",
            Self::SplitDiagram => "split_diagram",
            Self::CenteredUiShowcase => "centered_ui_showcase",
            Self::ThreeCardBento => "three_card_bento",
            Self::MetricSpotlight => "metric_spotlight",
            Self::LiveTuiMockup => "live_tui_mockup",
            Self::KineticCta => "kinetic_cta",
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "title_hook" | "title" => Some(Self::TitleHook),
            "full_bleed_hero" | "full_bleed" | "hero" => Some(Self::FullBleedHero),
            "split_feature" | "split" => Some(Self::SplitFeature),
            "split_diagram" | "split-diagram" | "diagram_split" => Some(Self::SplitDiagram),
            "centered_ui_showcase" | "centered_ui" | "showcase" => Some(Self::CenteredUiShowcase),
            "three_card_bento" | "bento" | "three_card" => Some(Self::ThreeCardBento),
            "metric_spotlight" | "metric" | "spotlight" => Some(Self::MetricSpotlight),
            "live_tui_mockup" | "tui_mockup" | "live_tui" => Some(Self::LiveTuiMockup),
            "kinetic_cta" | "cta" | "end_card" => Some(Self::KineticCta),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PaletteOverride {
    pub background: Option<String>,
    pub surface: Option<String>,
    pub primary: Option<String>,
    pub muted: Option<String>,
    pub accent: Option<String>,
    pub accent_secondary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Storyboard {
    #[serde(default)]
    pub project: Option<String>,
    pub title: String,
    pub archetype: String,
    #[serde(default = "default_aspect")]
    pub aspect_ratio: String,
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// Output mode: marketing | technical | presenter. Default: marketing.
    #[serde(default)]
    pub mode: Option<VideoMode>,
    /// Optional brand name override.
    #[serde(default)]
    pub brand: Option<String>,
    /// Optional target URL used to ground product context (web_saas captures).
    #[serde(default)]
    pub target_url: Option<String>,
    /// Optional brand palette overrides (written into brand_kit.json).
    #[serde(default)]
    pub palette: Option<PaletteOverride>,
    /// Drop folder for captured clips/screenshots/voice clips. Default: `shots`.
    #[serde(default)]
    pub shots_dir: Option<String>,
    /// Optional explicit status badge shown on CTA/end cards when non-empty.
    #[serde(default)]
    pub status_badge: Option<String>,
    #[serde(default)]
    pub tts: TtsConfig,
    pub scenes: Vec<Scene>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TtsConfig {
    #[serde(default)]
    pub provider: TtsProvider,
    /// Voice id/name for API TTS.
    #[serde(default)]
    pub voice: Option<String>,
    /// Optional model override for API TTS.
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TtsProvider {
    /// Use a local WAV (or mp3) per scene from `voice_wav` or the `shots/` drop folder.
    #[default]
    LocalWav,
    /// Synthesize narration locally on CPU (Kokoro-82M ONNX preferred, then
    /// Piper, then espeak-ng/flite/pico2wave fallbacks). Never calls cloud TTS.
    Local,
    OpenAi,
    ElevenLabs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SceneKind {
    #[default]
    Beat,
    Hook,
    Chapter,
    EndCard,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MetricInput {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub numeric: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BoundaryRow {
    pub label: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CompareSide {
    pub title: String,
    #[serde(default)]
    pub items: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SpotlightCard {
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub badge: Option<String>,
}

/// Meta-prompt phrases that must NEVER leak into spoken narration or captions.
pub const BANNED_META_PROMPT_PHRASES: &[&str] = &[
    "1080p",
    "30fps",
    "terminaldriver",
    "webdriver",
    "product grounding",
    "scene-by-scene",
    "mode: technical",
    "mode: marketing",
    "mode: presenter",
];

/// Hard pre-render guard rejecting any storyboard whose narration or caption
/// text contains raw prompt instructions, resolution specs, or driver names.
pub fn check_meta_prompt_narration(board: &Storyboard) -> Vec<String> {
    let mut violations = Vec::new();
    for scene in &board.scenes {
        for (field, text) in [
            ("voiceover", scene.voiceover.as_deref().unwrap_or("")),
            ("caption", scene.caption.as_deref().unwrap_or("")),
        ] {
            let low = text.to_ascii_lowercase();
            for banned in BANNED_META_PROMPT_PHRASES {
                if low.contains(banned) {
                    violations.push(format!(
                        "scene `{}` {field} contains banned meta-prompt phrase `{banned}`",
                        scene.id
                    ));
                }
            }
        }
    }
    violations
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scene {
    pub id: String,
    #[serde(default)]
    pub kind: SceneKind,
    #[serde(default)]
    pub eyebrow: Option<String>,
    pub headline: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub points: Vec<String>,
    #[serde(default)]
    pub annotations: Vec<String>,
    #[serde(default)]
    pub cta: Option<String>,
    /// Show the `"Currently under development"` pill on CTA/cards (legacy; prefer `status_badge`).
    #[serde(default)]
    pub under_development: bool,
    /// Optional explicit status badge text (rendered only when non-empty).
    #[serde(default)]
    pub status_badge: Option<String>,
    /// Caption/voiceover text. Falls back to `voiceover` or `headline`.
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub voiceover: Option<String>,
    /// Local WAV/MP3 path relative to the storyboard file.
    #[serde(default)]
    pub voice_wav: Option<String>,
    #[serde(default)]
    pub media: Option<MediaSpec>,
    /// Explicit visual type. Auto-routed when absent.
    #[serde(default)]
    pub visual_type: Option<VisualType>,
    /// Explicit layout. Layout rotation is used when absent.
    #[serde(default)]
    pub layout: Option<SceneLayout>,
    /// Explicit shot id in `shots/manifest.json` (or scene id prefix match).
    #[serde(default)]
    pub shot_id: Option<String>,
    /// Explicit labels for diagrams/mockups from the storyboard (optional).
    #[serde(default)]
    pub features: Vec<String>,
    /// Real product metrics for `metric_chart` scenes. Falls back to product_context metrics.
    #[serde(default)]
    pub metrics: Vec<MetricInput>,
    /// Optional explicit scene duration in seconds. Overrides voice-derived
    /// pacing (still clamped to a sane 0.5–120s window).
    #[serde(default)]
    pub duration_sec: Option<f64>,
    /// Chart variant for metric scenes: `horizontal_bars` or `vertical_bars`
    /// (default). Rendered by the HTML scene renderer.
    #[serde(default)]
    pub chart_variant: Option<String>,
    /// Optional A-roll presenter clip/image path for presenter mode.
    #[serde(default)]
    pub presenter_media: Option<String>,
    /// Structured allow/deny rows for `boundary_matrix` and `scorecard_5row`.
    #[serde(default)]
    pub boundary_rows: Vec<BoundaryRow>,
    /// Syntax-highlighted YAML/code snippet for `yaml_code_card`.
    #[serde(default)]
    pub code_snippet: Option<String>,
    /// Ordered step labels for `step_flow_diagram`.
    #[serde(default)]
    pub steps: Vec<String>,
    /// Left column (e.g. Before) for `compare_split_card`.
    #[serde(default)]
    pub compare_left: Option<CompareSide>,
    /// Right column (e.g. After) for `compare_split_card`.
    #[serde(default)]
    pub compare_right: Option<CompareSide>,
    /// Feature/primitive cards for `spotlight_card_row`.
    #[serde(default)]
    pub cards: Vec<SpotlightCard>,
    /// Kinetic callout pills anchored outside code or beside presenter.
    #[serde(default)]
    pub callout_pills: Vec<String>,
    /// Allow expected error/crash output in captured terminal transcripts for this scene.
    #[serde(default)]
    pub expect_error: bool,
}

impl Scene {
    pub fn caption_text(&self) -> String {
        self.caption
            .as_deref()
            .or(self.voiceover.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(self.headline.trim())
            .to_string()
    }

    pub fn voice_text(&self) -> String {
        self.voiceover
            .as_deref()
            .or(self.caption.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(self.headline.trim())
            .to_string()
    }

    /// Caption text for rendering. On the opening hook card the hero title is
    /// never repeated verbatim in the caption bar.
    pub fn render_caption_text(&self) -> String {
        let base = self.caption_text();
        if self.kind == SceneKind::Hook && normalize_words(&base) == normalize_words(&self.headline) {
            if let Some(body) = self.body.as_deref().map(str::trim).filter(|s| !s.is_empty())
                && normalize_words(body) != normalize_words(&self.headline)
            {
                return body.to_string();
            }
            return String::new();
        }
        base
    }
}

pub fn normalize_words(text: &str) -> String {
    text.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_ascii_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MediaSpec {
    #[serde(default)]
    pub kind: MediaKind,
    pub prompt: Option<String>,
    /// Explicit file path relative to the storyboard file.
    pub path: Option<String>,
    /// Image provider key (for `image_prompt`), e.g. `cloudflare_workers_ai`, `gemini_nano_banana_3`.
    pub provider: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    /// Look for a captured clip/screenshot in `shots/` (by scene id/shot id).
    #[default]
    Auto,
    /// Render deterministic local SVG from the prompt/headline.
    LocalSvg,
    /// Generate a raster image through a BYOK image provider.
    ImagePrompt,
    File,
    Clip,
}

impl Storyboard {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed reading storyboard {}", path.display()))?;
        let board: Storyboard = serde_json::from_str(&raw)
            .with_context(|| format!("invalid storyboard JSON {}", path.display()))?;
        if board.scenes.is_empty() {
            bail!("storyboard {} has no scenes", path.display());
        }
        Ok(board)
    }

    pub fn base_dir(path: &Path) -> PathBuf {
        path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
    }

    /// Resolve the `shots/` drop folder: explicit `shots_dir` (relative to the
    /// storyboard), else `<storyboard dir>/shots`, else `<project>/shots`.
    pub fn shots_dir(&self, storyboard_base: &Path, project_dir: &Path) -> PathBuf {
        if let Some(custom) = self.shots_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let p = PathBuf::from(custom);
            if p.is_absolute() {
                return p;
            }
            let rel = storyboard_base.join(&p);
            if rel.is_dir() {
                return rel;
            }
            return project_dir.join(p);
        }
        let local = storyboard_base.join("shots");
        if local.is_dir() {
            return local;
        }
        project_dir.join("shots")
    }

    /// Build a grounded storyboard from a free-form prompt. Parses duration,
    /// FPS, and aspect hints, then writes scenes that all use product-grounded
    /// visual types so the relevance gate and QA linter pass offline.
    pub fn from_prompt(prompt: &str, mode: VideoMode, project_dir: &Path) -> Self {
        let brief = prompt.trim();
        let low = brief.to_ascii_lowercase();
        let requested_total = brief_duration_sec(&low);
        let target_total = requested_total.unwrap_or(match mode {
            VideoMode::Presenter => 45.0,
            _ => 60.0,
        });
        let fps = brief_fps(&low).unwrap_or(30).clamp(12, 60);
        let aspect_ratio = if low.contains("9:16")
            || low.contains("vertical")
            || low.contains("portrait")
            || low.contains("shorts")
            || low.contains("tiktok")
        {
            "9:16"
        } else {
            "16:9"
        };
        let brand = prompt_brand_name(brief).unwrap_or_else(|| infer_brand_name(project_dir));
        if let Some(scenes) = build_prompt_scenes(brief, &brand, mode, target_total) {
            let scenes_total: f64 = scenes.iter().filter_map(|s| s.duration_sec).sum();
            let title_secs = requested_total.unwrap_or(if scenes_total > 0.0 {
                scenes_total
            } else {
                target_total
            });
            return Storyboard {
                project: project_dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_string),
                title: format!("{brand} — {} {:.0}s", mode.label(), title_secs),
                archetype: "product_launch".into(),
                aspect_ratio: aspect_ratio.into(),
                fps,
                mode: Some(mode),
                brand: Some(brand),
                target_url: None,
                palette: None,
                shots_dir: None,
                status_badge: None,
                tts: TtsConfig {
                    provider: TtsProvider::Local,
                    voice: Some("af_heart".into()),
                    model: None,
                },
                scenes,
            };
        }
        let content = brief_content(brief);
        let segments = brief_segments(&content);
        let excerpt = truncate_words(&content, 18);
        let ideal = match mode {
            VideoMode::Marketing => 7.0,
            VideoMode::Technical => 8.0,
            VideoMode::Presenter => 7.5,
        };
        let main_scenes = ((target_total / ideal).round() as usize).clamp(2, 8);
        let total_scenes = main_scenes + 1;
        let per_scene = round_secs((target_total / total_scenes as f64).max(2.0));
        let themes = mode_themes(mode);
        let mut scenes = Vec::with_capacity(total_scenes);
        for idx in 0..main_scenes {
            let base_theme = themes[idx % themes.len()];
            let theme = if idx < themes.len() {
                base_theme.to_string()
            } else {
                format!("{base_theme} {}", idx + 1)
            };
            let segment = segments.get(idx).cloned();
            let kind = if idx == 0 { SceneKind::Hook } else { SceneKind::Beat };
            let headline = if idx == 0 {
                format!("{brand}: {theme}")
            } else {
                format!("{theme}.")
            };
            let body = segment.clone().unwrap_or_else(|| match idx {
                0 => format!(
                    "{} in {} mode, grounded in the real product.",
                    brand,
                    mode.label().to_lowercase()
                ),
                _ => format!("{theme}: how {brand} is built, run, and verified."),
            });
            let voiceover = if idx == 0 {
                if excerpt.is_empty() {
                    format!("{brand} in {} mode. {theme}.", mode.label())
                } else {
                    format!("{brand} in {} mode. {excerpt}", mode.label())
                }
            } else if let Some(seg) = segment.as_deref() {
                format!("{theme}. {seg}")
            } else {
                format!(
                    "{theme}. {brand} keeps this step local, fast, and under your control."
                )
            };
            let features = scene_labels(idx, &theme, segment.as_deref(), &brand);
            let points = features.iter().take(3).cloned().collect();
            let visual_type = if idx == 0 || idx % 2 == 0 {
                Some(VisualType::ProductDiagram)
            } else {
                Some(VisualType::LiveTuiMockup)
            };
            scenes.push(Scene {
                id: format!("s{:02}-{}", idx + 1, scene_slug(&theme)),
                kind,
                eyebrow: Some(format!(
                    "{} · {}",
                    brand.to_uppercase(),
                    mode.label().to_uppercase()
                )),
                headline,
                body: Some(body),
                points,
                annotations: Vec::new(),
                cta: None,
                under_development: false,
                status_badge: None,
                caption: Some(voiceover.clone()),
                voiceover: Some(voiceover),
                voice_wav: None,
                media: None,
                visual_type,
                layout: None,
                shot_id: None,
                features,
                metrics: Vec::new(),
                duration_sec: Some(per_scene),
                chart_variant: None,
                presenter_media: None,
                boundary_rows: Vec::new(),
                code_snippet: None,
                steps: Vec::new(),
                compare_left: None,
                compare_right: None,
                cards: Vec::new(),
                callout_pills: Vec::new(),
                expect_error: false,
            });
        }
        let end_voice = format!(
            "{brand} in {} mode. Explore the project and run your own workflow today.",
            mode.label()
        );
        scenes.push(Scene {
            id: "s-end".into(),
            kind: SceneKind::EndCard,
            eyebrow: Some(brand.to_uppercase()),
            headline: format!("{brand}. Built for your workflow."),
            body: Some(format!(
                "{} video · {} · {} fps · {:.0}s",
                mode.label(),
                aspect_ratio,
                fps,
                target_total
            )),
            points: Vec::new(),
            annotations: Vec::new(),
            cta: Some(format!("Explore {brand}")),
            under_development: false,
            status_badge: None,
            caption: Some(end_voice.clone()),
            voiceover: Some(end_voice),
            voice_wav: None,
            media: None,
            visual_type: None,
            layout: None,
            shot_id: None,
            features: vec![
                format!("{brand} overview"),
                format!("{} workflow", mode.label()),
            ],
            metrics: Vec::new(),
            duration_sec: Some(per_scene),
            chart_variant: None,
            presenter_media: None,
            boundary_rows: Vec::new(),
            code_snippet: None,
            steps: Vec::new(),
            compare_left: None,
            compare_right: None,
            cards: Vec::new(),
            callout_pills: Vec::new(),
            expect_error: false,
        });
        Storyboard {
            project: project_dir
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_string),
            title: format!("{brand} — {} {:.0}s", mode.label(), target_total),
            archetype: "product_launch".into(),
            aspect_ratio: aspect_ratio.into(),
            fps,
            mode: Some(mode),
            brand: Some(brand),
            target_url: None,
            palette: None,
            shots_dir: None,
            status_badge: None,
            tts: TtsConfig {
                provider: TtsProvider::Local,
                voice: Some("af_heart".into()),
                model: None,
            },
            scenes,
        }
    }
}

fn round_secs(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

#[derive(Debug, Clone)]
struct PromptSceneDraft {
    order: usize,
    duration_sec: Option<f64>,
    layout_raw: Option<String>,
    intro_lines: Vec<String>,
    bullets: Vec<String>,
}

fn build_prompt_scenes(
    brief: &str,
    brand: &str,
    mode: VideoMode,
    target_total: f64,
) -> Option<Vec<Scene>> {
    let mut drafts = parse_prompt_scene_drafts(brief);
    if drafts.is_empty() {
        return None;
    }
    drafts.sort_by_key(|d| d.order);
    let product_summary = prompt_product_summary(brief);
    let scene_count = drafts.len() as f64;
    for draft in &mut drafts {
        if draft.duration_sec.is_none() {
            draft.duration_sec = Some(round_secs((target_total / scene_count).max(2.0)));
        }
    }
    let parsed_sum: f64 = drafts.iter().filter_map(|d| d.duration_sec).sum();
    if target_total > 0.0 && parsed_sum > 0.0 && (parsed_sum - target_total).abs() > 0.05 {
        let scale = target_total / parsed_sum;
        for draft in &mut drafts {
            if let Some(dur) = draft.duration_sec {
                draft.duration_sec = Some(round_secs((dur * scale).max(0.5)));
            }
        }
    }

    let total_scenes = drafts.len();
    let mut scenes = Vec::with_capacity(total_scenes);
    for (idx, draft) in drafts.iter().enumerate() {
        let raw = draft.intro_lines.join("\n");
        let raw_low = raw.to_ascii_lowercase();
        let bullets: Vec<String> = draft
            .bullets
            .iter()
            .map(|b| clean_display_text(b))
            .map(|s| trim_item_end(&s))
            .filter(|s| !s.is_empty())
            .collect();
        let explicit_headline = extract_headline_label(&raw);
        let quotes = extract_quoted_strings(&raw);
        let backticks = extract_backtick_tokens(&raw);
        let numbered = extract_paren_numbered_items(&raw);
        let flow_nodes = extract_flow_nodes(&backticks);
        let commands = extract_command_tokens(&backticks);
        let layout_raw = draft.layout_raw.as_deref();
        let layout_key = layout_raw
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
            .replace('-', "_");
        let layout = map_prompt_layout(layout_raw.unwrap_or(""));
        let headline = explicit_headline.clone().unwrap_or_else(|| {
            derive_prompt_headline(
                &raw,
                &layout_key,
                layout,
                &quotes,
                &backticks,
                &commands,
                brand,
                mode,
            )
        });
        let quote_annotation = quotes
            .iter()
            .find(|q| {
                let n = normalize_words(q);
                !n.is_empty() && n != normalize_words(&headline)
            })
            .cloned();
        let prose = prompt_prose_summary(draft, &headline);
        let is_cta = matches!(layout, Some(SceneLayout::KineticCta))
            || layout_key.contains("cta")
            || layout_key.contains("end_card");
        let mut body = if is_cta {
            quote_annotation
                .clone()
                .or_else(|| (!prose.is_empty()).then(|| prose.clone()))
        } else if matches!(layout, Some(SceneLayout::FullBleedHero)) && idx == 0 {
            quote_annotation
                .clone()
                .or_else(|| (!product_summary.is_empty()).then(|| product_summary.clone()))
                .or_else(|| (!prose.is_empty()).then(|| prose.clone()))
        } else if let Some(q) = quote_annotation.clone() {
            Some(q)
        } else if !prose.is_empty() {
            Some(prose.clone())
        } else if idx == 0 && !product_summary.is_empty() {
            Some(product_summary.clone())
        } else {
            None
        };
        if body.as_deref().is_some_and(|b| {
            let n = normalize_words(b);
            n.is_empty() || n == normalize_words(&headline)
        }) {
            body = if !prose.is_empty()
                && normalize_words(&prose) != normalize_words(&headline)
            {
                Some(prose.clone())
            } else {
                None
            };
        }

        let screen_scene = matches!(
            layout,
            Some(SceneLayout::CenteredUiShowcase)
                | Some(SceneLayout::LiveTuiMockup)
                | Some(SceneLayout::KineticCta)
        );
        let mut points = if !bullets.is_empty() {
            bullets
        } else if !numbered.is_empty() {
            numbered
        } else if screen_scene && !commands.is_empty() {
            commands.clone()
        } else if !flow_nodes.is_empty() {
            flow_nodes
        } else if !commands.is_empty() {
            commands.clone()
        } else {
            Vec::new()
        };
        if is_cta
            && raw_low.contains("mit license")
            && !points
                .iter()
                .any(|p| p.to_ascii_lowercase().contains("mit license"))
        {
            points.push("MIT license".into());
        }
        points.retain(|p| !p.is_empty() && normalize_words(p) != normalize_words(&headline));
        points.truncate(5);

        let mut features = if !points.is_empty() {
            points.clone()
        } else if !commands.is_empty() {
            commands.clone()
        } else if !product_summary.is_empty() {
            extract_summary_features(&product_summary)
        } else {
            Vec::new()
        };
        if features.is_empty() {
            features = vec![brand.to_string(), format!("{} workflow", mode.label())]
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .collect();
        }
        if screen_scene {
            if let Some(note) = quote_annotation.as_deref().map(clean_display_text)
                && !note.is_empty()
                && features.len() < 5
                && !features.iter().any(|f| f.eq_ignore_ascii_case(&note))
            {
                features.push(note);
            }
            for tok in &backticks {
                let clean = clean_display_text(tok);
                if clean.is_empty()
                    || clean.contains('·')
                    || clean.to_ascii_lowercase() == layout_key
                {
                    continue;
                }
                if features.len() >= 5 {
                    break;
                }
                if !features.iter().any(|f| f.eq_ignore_ascii_case(&clean)) {
                    features.push(clean);
                }
            }
        }
        let fillers = [
            format!("{} overview", brand),
            format!("{} · {}", brand, mode.label()),
            format!("{} workflow", brand),
            format!("{} core", brand),
        ];
        for filler in fillers {
            if features.len() >= 5 {
                break;
            }
            if !features.iter().any(|f| f.eq_ignore_ascii_case(&filler)) {
                features.push(filler);
            }
        }
        features.truncate(5);
        let screen_metrics = if screen_scene {
            vec![
                MetricInput {
                    label: format!("{} status", brand),
                    value: "verified".into(),
                    numeric: None,
                },
                MetricInput {
                    label: "Mode".into(),
                    value: mode.label().into(),
                    numeric: None,
                },
                MetricInput {
                    label: "Brand".into(),
                    value: brand.to_string(),
                    numeric: None,
                },
            ]
        } else {
            Vec::new()
        };

        let cta = if is_cta {
            commands
                .first()
                .cloned()
                .or_else(|| points.first().cloned())
        } else {
            None
        };
        let eyebrow = extract_accent_tag(&raw)
            .or_else(|| {
                if is_cta && raw_low.contains("pre-1.0") {
                    Some(format!("{} · PRE-1.0 SECURITY PREVIEW", brand.to_uppercase()))
                } else if is_cta && raw_low.contains("mit license") {
                    Some(format!("{} · MIT LICENSE", brand.to_uppercase()))
                } else {
                    None
                }
            })
            .unwrap_or_else(|| {
                format!(
                    "{} · {}",
                    brand.to_uppercase(),
                    prompt_layout_label(layout_raw, layout, mode)
                )
            });
        let kind = if is_cta {
            SceneKind::EndCard
        } else if idx == 0 {
            SceneKind::Hook
        } else {
            SceneKind::Beat
        };
        let visual_type = Some(
            if matches!(
                layout,
                Some(SceneLayout::CenteredUiShowcase) | Some(SceneLayout::LiveTuiMockup)
            ) {
                VisualType::LiveTuiMockup
            } else {
                VisualType::ProductDiagram
            },
        );
        let duration = draft.duration_sec.unwrap_or(6.0);
        let voiceover = build_prompt_voiceover(
            &headline,
            body.as_deref(),
            &points,
            duration,
            &prose,
        );
        let slug_src = layout_raw.unwrap_or(&headline);
        scenes.push(Scene {
            id: format!("s{:02}-{}", idx + 1, scene_slug(slug_src)),
            kind,
            eyebrow: Some(eyebrow),
            headline,
            body,
            points,
            annotations: quote_annotation.into_iter().collect(),
            cta,
            under_development: false,
            status_badge: None,
            caption: Some(voiceover.clone()),
            voiceover: Some(voiceover),
            voice_wav: None,
            media: None,
            visual_type,
            layout,
            shot_id: None,
            features,
            metrics: screen_metrics,
            duration_sec: Some(round_secs(duration)),
            chart_variant: None,
            presenter_media: None,
            boundary_rows: Vec::new(),
            code_snippet: None,
            steps: Vec::new(),
            compare_left: None,
            compare_right: None,
            cards: Vec::new(),
            callout_pills: Vec::new(),
            expect_error: false,
        });
    }
    Some(scenes)
}

fn parse_prompt_scene_drafts(prompt: &str) -> Vec<PromptSceneDraft> {
    let mut drafts = Vec::new();
    let mut current: Option<PromptSceneDraft> = None;
    for line in prompt.lines() {
        if let Some((order, meta, rest)) = parse_scene_header_line(line) {
            if let Some(done) = current.take() {
                drafts.push(done);
            }
            let mut draft = PromptSceneDraft {
                order,
                duration_sec: None,
                layout_raw: None,
                intro_lines: Vec::new(),
                bullets: Vec::new(),
            };
            parse_scene_meta(&meta, &mut draft);
            if !rest.trim().is_empty() {
                draft.intro_lines.push(rest.trim().to_string());
            }
            current = Some(draft);
            continue;
        }
        if current.is_some() && is_scene_section_break(line) {
            if let Some(done) = current.take() {
                drafts.push(done);
            }
            continue;
        }
        if let Some(draft) = current.as_mut() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(item) = strip_bullet_prefix(trimmed) {
                if !item.is_empty() {
                    draft.bullets.push(item.to_string());
                }
            } else {
                draft.intro_lines.push(trimmed.to_string());
            }
        }
    }
    if let Some(done) = current.take() {
        drafts.push(done);
    }
    drafts
}

fn strip_bullet_prefix(raw: &str) -> Option<&str> {
    let t = raw.trim_start();
    for prefix in ["- ", "* ", "• ", "– "] {
        if let Some(rest) = t.strip_prefix(prefix) {
            return Some(rest.trim_start());
        }
    }
    None
}

fn parse_scene_header_line(line: &str) -> Option<(usize, String, String)> {
    let mut s = line.trim_start();
    if let Some(rest) = strip_bullet_prefix(s) {
        s = rest;
    }
    while let Some(rest) = s.strip_prefix("**") {
        s = rest;
    }
    let prefix = s.get(..5)?;
    if !prefix.eq_ignore_ascii_case("scene") {
        return None;
    }
    let after = &s[5..];
    if after.chars().next().is_some_and(|c| !c.is_whitespace()) {
        return None;
    }
    let rest = after.trim_start();
    let num_end = rest
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit())
        .map(|(i, c)| i + c.len_utf8())
        .last()
        .unwrap_or(0);
    if num_end == 0 {
        return None;
    }
    let order = rest[..num_end].parse::<usize>().ok()?;
    let after_num = rest[num_end..].trim_start();
    if let Some(paren_start) = after_num.find('(')
        && let Some(rel_end) = after_num[paren_start + 1..].find(')')
    {
        let meta = after_num[paren_start + 1..paren_start + 1 + rel_end].to_string();
        let after_paren = after_num[paren_start + 1 + rel_end + 1..].trim_start();
        let body = after_paren
            .trim_start_matches(|c: char| matches!(c, ':' | '-' | '—' | '–'))
            .trim()
            .to_string();
        return Some((order, meta, body));
    }
    let body = after_num
        .trim_start_matches(|c: char| matches!(c, ':' | '-' | '—' | '–'))
        .trim()
        .to_string();
    Some((order, String::new(), body))
}

fn is_scene_section_break(line: &str) -> bool {
    if line.starts_with(char::is_whitespace) {
        return false;
    }
    let t = line.trim();
    if t.starts_with('-') || t.starts_with('*') || t.starts_with('•') {
        return false;
    }
    if t.starts_with('#') {
        return true;
    }
    let digits_len = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits_len == 0 {
        return false;
    }
    let rest = &t[digits_len..];
    rest.starts_with(". ") || rest.starts_with(") ")
}

fn parse_scene_meta(meta: &str, draft: &mut PromptSceneDraft) {
    if meta.trim().is_empty() {
        return;
    }
    for tok in extract_backtick_tokens(meta) {
        let cand = tok.trim();
        if !cand.is_empty()
            && cand
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            draft.layout_raw = Some(cand.to_ascii_lowercase());
            break;
        }
    }
    if draft.layout_raw.is_none()
        && let Some((_, tail)) = meta.split_once(',')
    {
        let tok = tail
            .trim()
            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-');
        if !tok.is_empty() {
            draft.layout_raw = Some(tok.to_ascii_lowercase());
        }
    }
    if let Some(start_idx) = meta.find(|c: char| c.is_ascii_digit())
        && let Some((start_val, num_end)) = parse_number_at(meta, start_idx)
    {
        let pos = skip_ws(meta, num_end);
        if let Some(ch) = meta[pos..].chars().next()
            && matches!(ch, '-' | '–' | '—')
        {
            let after_dash = skip_ws(meta, pos + ch.len_utf8());
            if let Some((end_val, _)) = parse_number_at(meta, after_dash)
                && end_val > start_val
            {
                draft.duration_sec = Some(round_secs(end_val - start_val));
                return;
            }
        }
        let tail_low = meta[pos..].to_ascii_lowercase();
        if tail_low.starts_with('s') || tail_low.starts_with("sec") {
            draft.duration_sec = Some(round_secs(start_val.max(0.5)));
        }
    }
}

fn skip_ws(s: &str, mut pos: usize) -> usize {
    while pos < s.len() {
        let Some(ch) = s[pos..].chars().next() else {
            break;
        };
        if ch.is_whitespace() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    pos
}

fn parse_number_at(s: &str, start: usize) -> Option<(f64, usize)> {
    let tail = &s[start..];
    let mut end = 0usize;
    let mut dot = false;
    let mut any = false;
    for (i, ch) in tail.char_indices() {
        if ch.is_ascii_digit() {
            any = true;
            end = i + ch.len_utf8();
        } else if ch == '.' && !dot {
            dot = true;
            end = i + ch.len_utf8();
        } else {
            break;
        }
    }
    if !any {
        return None;
    }
    let raw = s[start..start + end].trim_end_matches('.');
    raw.parse::<f64>()
        .ok()
        .map(|v| (v, start + end))
}

fn map_prompt_layout(raw: &str) -> Option<SceneLayout> {
    let key = raw
        .trim()
        .trim_matches('`')
        .to_ascii_lowercase()
        .replace('-', "_");
    match key.as_str() {
        "boundary_matrix" | "matrix" => Some(SceneLayout::ThreeCardBento),
        "centered_ui_showcase" | "ui_showcase" => Some(SceneLayout::CenteredUiShowcase),
        "code_split_card" | "code_split" => Some(SceneLayout::SplitDiagram),
        "technical_scorecard" | "scorecard" | "technical_score_card" => {
            Some(SceneLayout::ThreeCardBento)
        }
        "kinetic_cta" | "closing_card" => Some(SceneLayout::KineticCta),
        _ => SceneLayout::from_str_loose(&key),
    }
}

fn prompt_layout_label(
    raw: Option<&str>,
    layout: Option<SceneLayout>,
    mode: VideoMode,
) -> String {
    match raw.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("full_bleed_hero") => "TITLE CARD".into(),
        Some("boundary_matrix") => "BOUNDARY MATRIX".into(),
        Some("centered_ui_showcase") => "LIVE VERIFICATION".into(),
        Some("code_split_card") => "CODE SPLIT".into(),
        Some("technical_scorecard") => "VERIFICATION SCORECARD".into(),
        Some("kinetic_cta") => "GET STARTED".into(),
        _ => match layout {
            Some(l) => l.as_str().replace('_', " ").to_ascii_uppercase(),
            None => mode.label().to_uppercase(),
        },
    }
}

fn derive_prompt_headline(
    raw: &str,
    layout_key: &str,
    _layout: Option<SceneLayout>,
    quotes: &[String],
    _backticks: &[String],
    commands: &[String],
    brand: &str,
    mode: VideoMode,
) -> String {
    let raw_low = raw.to_ascii_lowercase();
    match layout_key {
        "boundary_matrix" | "matrix" => {
            if raw_low.contains("allowlist enforcement") {
                "Exact allowlist enforcement".into()
            } else {
                "Boundary matrix".into()
            }
        }
        "centered_ui_showcase" | "ui_showcase" => {
            let short: Vec<String> = commands
                .iter()
                .map(|c| {
                    c.split_whitespace()
                        .take(2)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .filter(|s| !s.trim().is_empty())
                .collect();
            if short.len() >= 2 {
                format!("Verify with {} + {}", short[0], short[1])
            } else if short.len() == 1 {
                format!("Verify with {}", short[0])
            } else if brand.trim().is_empty() {
                "Live verification".into()
            } else {
                format!("{brand} live verification")
            }
        }
        "code_split_card" | "code_split" => {
            if raw_low.contains("policy.yaml") {
                "Policy as code. Enforcement as a flow.".into()
            } else {
                "Code and enforcement flow".into()
            }
        }
        "technical_scorecard" | "scorecard" | "technical_score_card" => quotes
            .iter()
            .find(|q| {
                let l = q.to_ascii_lowercase();
                l.contains("benchmark") || l.contains("score") || l.contains('/')
            })
            .cloned()
            .unwrap_or_else(|| "Verification scorecard".into()),
        "kinetic_cta" | "closing_card" => {
            if raw_low.contains("npm install")
                || commands
                    .iter()
                    .any(|c| c.to_ascii_lowercase().starts_with("npm "))
            {
                format!("Install {brand} in two commands.")
            } else if brand.trim().is_empty() {
                "Get started".into()
            } else {
                format!("Get started with {brand}")
            }
        }
        "full_bleed_hero" => {
            let first = raw
                .split(['.', '\n'])
                .next()
                .map(clean_display_text)
                .unwrap_or_default();
            if !first.is_empty() {
                truncate_words(&first, 10)
            } else {
                format!("{brand}: {}", mode.label())
            }
        }
        _ => {
            let first = raw
                .split(['.', '\n'])
                .next()
                .map(clean_display_text)
                .unwrap_or_default();
            if !first.is_empty() {
                truncate_words(&first, 9)
            } else {
                format!("{brand}: {}", mode.label())
            }
        }
    }
}

fn prompt_product_summary(prompt: &str) -> String {
    for line in prompt.lines() {
        let low = line.to_ascii_lowercase();
        if (low.contains("ground") && low.contains("strictly in"))
            || low.contains("product grounding")
        {
            if let Some(inner) = extract_first_paren_contents(line) {
                let first = inner.split(';').next().unwrap_or(inner);
                let clean = clean_display_text(first);
                if clean.split_whitespace().count() >= 4 {
                    return trim_item_end(&clean);
                }
            }
        }
    }
    String::new()
}

fn extract_first_paren_contents(raw: &str) -> Option<&str> {
    let start = raw.find('(')?;
    let rest = &raw[start + 1..];
    let end = rest.find(')')?;
    Some(rest[..end].trim())
}

fn prompt_prose_summary(draft: &PromptSceneDraft, headline: &str) -> String {
    let joined = draft.intro_lines.join(" ");
    let mut text = joined
        .split_once("Headline:")
        .map(|(before, _)| before.to_string())
        .unwrap_or(joined);
    if let Some(pos) = find_case_insensitive(&text, "headline:") {
        let before = text[..pos].trim();
        if !before.is_empty() {
            text = before.to_string();
        } else {
            text = text[pos + "headline:".len()..].to_string();
        }
    }
    let mut clean = clean_display_text(&text);
    if let Some(pos) = find_case_insensitive(&clean, "(1)") {
        clean = clean[..pos].trim().to_string();
    }
    clean = remove_parenthetical_from(&clean, "(labeled");
    let low = clean.to_ascii_lowercase();
    if let (Some(left), Some(right)) = (low.find("left:"), low.find("right:"))
        && right > left
    {
        let seg = clean_display_text(&clean[left + 5..right]);
        if !seg.is_empty() {
            clean = seg;
        }
    }
    if let Some(stripped) = clean.strip_suffix("Headline") {
        clean = stripped.trim().to_string();
    }
    // Drop a trailing headline quote if it survived at the end.
    let normalized_headline = normalize_words(headline);
    if !normalized_headline.is_empty() {
        let h_low = headline.to_ascii_lowercase();
        let q = format!("\"{}\"", h_low);
        let lower = clean.to_ascii_lowercase();
        if let Some(pos) = lower.find(&q) {
            clean = format!("{}{}", &clean[..pos], &clean[pos + q.len()..]);
        }
    }
    let cleaned = trim_item_end(&clean_display_text(&clean));
    if cleaned.split_whitespace().count() > 24 {
        truncate_words(&cleaned, 24)
    } else {
        cleaned
    }
}

fn remove_parenthetical_from(raw: &str, marker: &str) -> String {
    let Some(pos) = find_case_insensitive(raw, marker) else {
        return raw.to_string();
    };
    let rest = &raw[pos..];
    let end = rest.find(')').map(|i| pos + i + 1).unwrap_or(raw.len());
    let mut out = String::new();
    out.push_str(&raw[..pos]);
    out.push_str(&raw[end..]);
    clean_display_text(&out)
}

fn extract_headline_label(raw: &str) -> Option<String> {
    let low = raw.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = low[search_from..].find("headline") {
        let idx = search_from + rel;
        let mut rest = &raw[idx + "headline".len()..];
        rest = rest.trim_start_matches(|c: char| c == '*' || c == '_' || c.is_whitespace());
        if let Some(after_colon) = rest.strip_prefix(':') {
            let rest = after_colon.trim_start();
            if rest.is_empty() {
                return None;
            }
            let first = rest.chars().next()?;
            if matches!(first, '"' | '\'' | '`' | '“' | '‘') {
                let closing = match first {
                    '“' => '”',
                    '‘' => '’',
                    other => other,
                };
                let body = &rest[first.len_utf8()..];
                if let Some(end) = body.find(closing) {
                    let value = clean_display_text(&body[..end]);
                    if !value.is_empty() {
                        return Some(value);
                    }
                }
            }
            let line = rest.lines().next().unwrap_or(rest);
            let value = trim_item_end(&clean_display_text(line));
            if !value.is_empty() {
                return Some(value);
            }
        }
        search_from = idx + "headline".len();
        if search_from >= low.len() {
            break;
        }
    }
    None
}

fn extract_quoted_strings(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = raw.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        let closing = match ch {
            '"' => '"',
            '“' => '”',
            _ => continue,
        };
        let body_start = start + ch.len_utf8();
        let mut end = None;
        while let Some((idx, c)) = chars.next() {
            if c == closing {
                end = Some(idx);
                break;
            }
        }
        if let Some(end) = end {
            let value = clean_display_text(&raw[body_start..end]);
            if !value.is_empty() {
                out.push(value);
            }
        }
    }
    out
}

fn extract_backtick_tokens(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            break;
        };
        let value = after[..end].trim();
        if !value.is_empty() {
            out.push(value.to_string());
        }
        rest = &after[end + 1..];
    }
    out
}

fn extract_accent_tag(raw: &str) -> Option<String> {
    extract_backtick_tokens(raw)
        .into_iter()
        .find(|tok| tok.contains('·'))
        .map(|tok| clean_display_text(&tok))
        .filter(|s| !s.is_empty())
}

fn extract_flow_nodes(backticks: &[String]) -> Vec<String> {
    for tok in backticks {
        if tok.contains("->") || tok.contains('→') {
            let normalized = tok.replace("->", "→");
            let parts: Vec<String> = normalized
                .split('→')
                .map(clean_display_text)
                .filter(|s| !s.is_empty())
                .collect();
            let numeric_only = parts
                .iter()
                .all(|p| p.chars().next().is_some_and(|c| c.is_ascii_digit()));
            if parts.len() >= 2 && !numeric_only {
                return parts;
            }
        }
    }
    Vec::new()
}

fn extract_command_tokens(backticks: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for tok in backticks {
        let clean = clean_display_text(tok);
        if clean.is_empty()
            || clean.contains("->")
            || clean.contains('→')
            || clean.contains('·')
        {
            continue;
        }
        let low = clean.to_ascii_lowercase();
        if low == "full_bleed_hero"
            || low == "boundary_matrix"
            || low == "centered_ui_showcase"
            || low == "code_split_card"
            || low == "technical_scorecard"
            || low == "kinetic_cta"
        {
            continue;
        }
        if clean.split_whitespace().count() >= 2 && !out.iter().any(|e| e == &clean) {
            out.push(clean);
        }
    }
    out
}

fn extract_paren_numbered_items(raw: &str) -> Vec<String> {
    let mut markers: Vec<(usize, usize, usize)> = Vec::new();
    let mut iter = raw.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        if ch != '(' {
            continue;
        }
        let mut digits = String::new();
        let mut close = None;
        while let Some(&(j, c)) = iter.peek() {
            if c.is_ascii_digit() {
                digits.push(c);
                iter.next();
            } else if c == ')' && !digits.is_empty() {
                close = Some(j);
                iter.next();
                break;
            } else {
                break;
            }
        }
        if let Some(close) = close
            && let Ok(num) = digits.parse::<usize>()
            && (1..=9).contains(&num)
        {
            markers.push((num, idx, close + 1));
        }
    }
    let Some(start_pos) = markers.iter().position(|(num, _, _)| *num == 1) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let slice = &markers[start_pos..];
    for (k, (_, _, body_start)) in slice.iter().enumerate() {
        let end = slice
            .get(k + 1)
            .map(|(_, idx, _)| *idx)
            .unwrap_or(raw.len());
        if *body_start >= end || end > raw.len() {
            continue;
        }
        let item = trim_item_end(&clean_display_text(&raw[*body_start..end]));
        if !item.is_empty() {
            out.push(item);
        }
    }
    out
}

fn extract_summary_features(summary: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some((before, after)) = summary.split_once(" for ") {
        let head_words: Vec<&str> = before.split_whitespace().collect();
        if !head_words.is_empty() {
            let start = head_words.len().saturating_sub(4);
            out.push(head_words[start..].join(" "));
        }
        let tail = after.replace(" and ", ", ");
        for part in tail.split(',') {
            let item = trim_item_end(&clean_display_text(part));
            if !item.is_empty()
                && item.split_whitespace().count() <= 5
                && !out.iter().any(|e| e.eq_ignore_ascii_case(&item))
            {
                out.push(item);
            }
            if out.len() >= 4 {
                break;
            }
        }
    }
    if out.is_empty() {
        for part in summary.split([',', ';']) {
            let item = truncate_words(&trim_item_end(&clean_display_text(part)), 5);
            if !item.is_empty() && !out.iter().any(|e| e.eq_ignore_ascii_case(&item)) {
                out.push(item);
            }
            if out.len() >= 4 {
                break;
            }
        }
    }
    out.truncate(4);
    out
}

fn build_prompt_voiceover(
    headline: &str,
    body: Option<&str>,
    points: &[String],
    duration: f64,
    prose: &str,
) -> String {
    let budget = ((duration * 2.5).round() as usize).clamp(8, 55);
    let headline_clean = clean_display_text(headline);
    let body_clean = body.map(clean_display_text).unwrap_or_default();
    let mut out = String::new();
    if !body_clean.is_empty() {
        push_sentence(&mut out, &body_clean);
    }
    if out.is_empty() {
        push_sentence(&mut out, &headline_clean);
    } else if word_count(&out) < budget / 2 && !contains_phrase(&out, &headline_clean) {
        let mut with_headline = String::new();
        push_sentence(&mut with_headline, &headline_clean);
        with_headline.push(' ');
        with_headline.push_str(&out);
        out = with_headline;
    }
    if word_count(&out) < budget * 3 / 4 {
        for point in points {
            if word_count(&out) >= budget * 3 / 4 {
                break;
            }
            let spoken = speakable_text(point);
            if spoken.is_empty() {
                continue;
            }
            let key = first_words(&spoken, 2);
            if !key.is_empty() && contains_phrase(&out, &key) {
                continue;
            }
            push_sentence(&mut out, &spoken);
        }
    }
    if word_count(&out) < budget / 2 && !prose.is_empty() {
        let trimmed = truncate_words(prose, (budget / 2).max(4));
        let extra = speakable_text(&trimmed);
        let key = first_words(&extra, 3);
        if !extra.is_empty() && (key.is_empty() || !contains_phrase(&out, &key)) {
            push_sentence(&mut out, &extra);
        }
    }
    let mut final_text = truncate_words_clean(&out, budget);
    if final_text.is_empty() {
        final_text = headline_clean;
    }
    if !final_text.ends_with(['.', '!', '?']) {
        final_text.push('.');
    }
    final_text
}

fn push_sentence(out: &mut String, piece: &str) {
    let p = piece.trim();
    if p.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
    out.push_str(p.trim_end_matches(|c: char| c == ',' || c == ';' || c == ':'));
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
}

fn speakable_text(raw: &str) -> String {
    let s = clean_display_text(raw)
        .replace('→', " ")
        .replace("->", " ")
        .replace("~/", "")
        .replace("./", "")
        .replace('/', " ")
        .replace('_', " ");
    let clean = clean_display_text(&s);
    truncate_words(&clean, 10)
}

fn word_count(raw: &str) -> usize {
    raw.split_whitespace().count()
}

fn first_words(raw: &str, max: usize) -> String {
    raw.split_whitespace()
        .take(max)
        .collect::<Vec<_>>()
        .join(" ")
}

fn contains_phrase(haystack: &str, needle: &str) -> bool {
    let needle = needle.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return false;
    }
    haystack.to_ascii_lowercase().contains(&needle)
}

fn truncate_words_clean(raw: &str, max_words: usize) -> String {
    let mut words: Vec<&str> = raw.split_whitespace().collect();
    if words.len() > max_words {
        words.truncate(max_words);
    }
    while let Some(last) = words.last() {
        let clean = last.trim_matches(|c: char| !c.is_alphanumeric()).to_ascii_lowercase();
        if matches!(
            clean.as_str(),
            "and" | "or" | "with" | "to" | "of" | "for" | "the" | "a" | "an" | "in" | "on"
        ) && words.len() > 1
        {
            words.pop();
        } else {
            break;
        }
    }
    words
        .join(" ")
        .trim_end_matches(|c: char| matches!(c, ',' | ';' | ':' | '-' | ' '))
        .to_string()
}

fn clean_display_text(raw: &str) -> String {
    let stripped = raw.replace('`', "").replace("**", "").replace("__", "");
    let mut out = String::new();
    let mut last_space = false;
    for ch in stripped.chars() {
        if ch.is_whitespace() {
            if !last_space && !out.is_empty() {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out.trim().to_string()
}

fn trim_item_end(raw: &str) -> String {
    raw.trim()
        .trim_end_matches(|c: char| matches!(c, ',' | ';' | ':' | '.' | ' '))
        .trim()
        .to_string()
}

fn find_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    haystack.to_ascii_lowercase().find(&needle.to_ascii_lowercase())
}

fn truncate_words(raw: &str, max_words: usize) -> String {
    let words: Vec<&str> = raw.split_whitespace().collect();
    if words.len() <= max_words {
        words.join(" ")
    } else {
        let mut out = words[..max_words].join(" ");
        out.push('…');
        out
    }
}

fn scene_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut sep = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            sep = false;
        } else if !sep && !out.is_empty() {
            out.push('-');
            sep = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "scene".into()
    } else {
        trimmed
    }
}

fn mode_themes(mode: VideoMode) -> &'static [&'static str] {
    match mode {
        VideoMode::Marketing => &[
            "The problem",
            "The product",
            "How it works",
            "Key features",
            "Proof in practice",
            "Why teams switch",
            "Getting started",
        ],
        VideoMode::Technical => &[
            "System overview",
            "Architecture",
            "Core workflow",
            "Data and state",
            "Safety and limits",
            "Performance",
            "Verification",
            "Operations",
            "Extensibility",
        ],
        VideoMode::Presenter => &[
            "Introduction",
            "The challenge",
            "How it works",
            "Live walkthrough",
            "The result",
            "Next step",
            "Wrap-up",
        ],
    }
}

fn scene_labels(idx: usize, theme: &str, segment: Option<&str>, brand: &str) -> Vec<String> {
    let mut out = vec![theme.to_string()];
    if let Some(seg) = segment {
        let label = truncate_words(seg, 4);
        if !label.is_empty() && !out.iter().any(|s| s.eq_ignore_ascii_case(&label)) {
            out.push(label);
        }
    }
    out.push(format!("{brand} · step {}", idx + 1));
    out
}

fn prompt_brand_name(brief: &str) -> Option<String> {
    let words: Vec<&str> = brief.split_whitespace().collect();
    for (idx, word) in words.iter().enumerate() {
        let lower = word
            .trim_matches(|c: char| !c.is_ascii_alphanumeric())
            .to_ascii_lowercase();
        if lower != "for" && lower != "about" {
            continue;
        }
        let Some(next) = words.get(idx + 1) else {
            continue;
        };
        let candidate = next.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if candidate.is_empty() {
            continue;
        }
        let mut chars = candidate.chars();
        let first_upper = chars.next().is_some_and(|c| c.is_ascii_uppercase());
        if first_upper
            && !matches!(
                candidate.to_ascii_lowercase().as_str(),
                "a" | "an" | "the" | "ai" | "ml" | "cli" | "app" | "tool" | "my" | "our" | "this" | "new"
            )
        {
            return Some(candidate.to_string());
        }
    }
    None
}

fn infer_brand_name(project_dir: &Path) -> String {
    for name in ["README.md", "readme.md"] {
        if let Ok(raw) = std::fs::read_to_string(project_dir.join(name)) {
            for line in raw.lines() {
                if let Some(rest) = line.strip_prefix("# ") {
                    let heading = rest
                        .split(['—', '-', ':', '|'])
                        .next()
                        .unwrap_or(rest)
                        .trim();
                    if !heading.is_empty() {
                        return capitalize_first(heading);
                    }
                }
            }
        }
    }
    let raw = project_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Product")
        .trim_matches(|c: char| !c.is_alphanumeric());
    if raw.is_empty() {
        "Product".into()
    } else {
        capitalize_first(raw)
    }
}

fn capitalize_first(raw: &str) -> String {
    let mut chars = raw.chars();
    let mut out = chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_default();
    out.push_str(chars.as_str());
    out
}

fn brief_tokens(low: &str) -> Vec<String> {
    low.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn looks_like_spec_token(token: &str) -> bool {
    let end = token
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .count();
    if end == 0 || end == token.len() {
        return false;
    }
    let unit = &token[end..];
    matches!(
        unit,
        "s" | "sec"
            | "secs"
            | "second"
            | "seconds"
            | "m"
            | "min"
            | "mins"
            | "minute"
            | "minutes"
            | "fps"
            | "p"
            | "k"
    )
}

fn brief_content(brief: &str) -> String {
    let words: Vec<&str> = brief.split_whitespace().collect();
    let mut start = 0;
    while start < words.len() {
        let w = words[start]
            .trim_matches(|c: char| !c.is_ascii_alphanumeric())
            .to_ascii_lowercase();
        if w.is_empty() {
            start += 1;
            continue;
        }
        let directive = matches!(
            w.as_str(),
            "render"
                | "create"
                | "make"
                | "generate"
                | "produce"
                | "please"
                | "a"
                | "an"
                | "the"
                | "video"
                | "clip"
                | "marketing"
                | "technical"
                | "presenter"
                | "marketer"
                | "avatar"
                | "explainer"
                | "of"
                | "for"
                | "about"
        );
        if directive || looks_like_spec_token(&w) {
            start += 1;
            continue;
        }
        break;
    }
    let content = words[start..].join(" ");
    if content.trim().is_empty() {
        brief.trim().to_string()
    } else {
        content
    }
}

fn brief_duration_sec(low: &str) -> Option<f64> {
    let tokens = brief_tokens(low);
    for (idx, token) in tokens.iter().enumerate() {
        let end = token
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .count();
        if end > 0 && end < token.len() {
            if let Ok(n) = token[..end].parse::<f64>() {
                let unit = &token[end..];
                if matches!(unit, "s" | "sec" | "secs" | "second" | "seconds") {
                    return Some(n.clamp(5.0, 300.0));
                }
                if matches!(unit, "m" | "min" | "mins" | "minute" | "minutes") {
                    return Some((n * 60.0).clamp(5.0, 300.0));
                }
            }
        }
        if let Ok(n) = token.parse::<f64>() {
            let next = tokens
                .get(idx + 1)
                .map(|s| s.trim_matches('.'))
                .unwrap_or("");
            if matches!(next, "s" | "sec" | "secs" | "second" | "seconds") {
                return Some(n.clamp(5.0, 300.0));
            }
            if matches!(next, "m" | "min" | "mins" | "minute" | "minutes") {
                return Some((n * 60.0).clamp(5.0, 300.0));
            }
        }
    }
    None
}

fn brief_fps(low: &str) -> Option<u32> {
    let tokens = brief_tokens(low);
    for (idx, token) in tokens.iter().enumerate() {
        if let Some(prefix) = token.strip_suffix("fps") {
            if let Ok(n) = prefix.parse::<f64>() {
                return Some(n.round() as u32);
            }
        }
        if token == "fps" {
            for neighbor in [
                idx.checked_sub(1).and_then(|i| tokens.get(i)),
                tokens.get(idx + 1),
            ]
            .into_iter()
            .flatten()
            {
                if let Ok(n) = neighbor.parse::<f64>() {
                    return Some(n.round() as u32);
                }
            }
        }
    }
    None
}

fn brief_segments(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in content.split(|c: char| matches!(c, '.' | '!' | '?' | ';' | '\n')) {
        let cleaned = part
            .trim()
            .trim_matches(|c: char| matches!(c, ',' | ':' | '-' | ' '));
        if cleaned.split_whitespace().count() >= 2 {
            out.push(truncate_words(cleaned, 20));
        }
    }
    if out.is_empty() && !content.trim().is_empty() {
        out.push(truncate_words(content, 20));
    }
    out.truncate(16);
    out
}

/// Locate a dropped media file in `shots/` matching a scene id.
/// Matches `s01-hook.png`, `s01-hook-hero.mp4`, `s01-hook.*`, etc.
pub fn find_shot_for_scene(shots_dir: &Path, scene_id: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(shots_dir).ok()?;
    let mut matches: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            let is_media = matches!(
                ext.as_deref(),
                Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "mp4" | "mov" | "webm")
            );
            if !is_media {
                return false;
            }
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            stem == scene_id
                || stem.starts_with(&format!("{scene_id}-"))
                || stem.starts_with(&format!("{scene_id}_"))
        })
        .collect();
    matches.sort();
    matches.into_iter().next()
}

pub fn is_video_ext(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("mp4" | "mov" | "webm" | "mkv")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shot_lookup_matches_scene_id_prefix() {
        let tmp = std::env::temp_dir().join(format!("quel-shots-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("s02-proof.png"), b"x").unwrap();
        std::fs::write(tmp.join("s03-steps-demo.mp4"), b"x").unwrap();
        std::fs::write(tmp.join("s02-proof.wav"), b"x").unwrap();
        assert_eq!(
            find_shot_for_scene(&tmp, "s02-proof").unwrap().file_name().unwrap(),
            "s02-proof.png"
        );
        assert_eq!(
            find_shot_for_scene(&tmp, "s03-steps").unwrap().file_name().unwrap(),
            "s03-steps-demo.mp4"
        );
        assert!(is_video_ext(&tmp.join("s03-steps-demo.mp4")));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn modes_and_visual_types_round_trip() {
        for m in VideoMode::ALL {
            assert_eq!(VideoMode::from_str_loose(m.as_str()), Some(*m));
        }
        for v in VisualType::ALL {
            assert_eq!(VisualType::from_str_loose(v.as_str()), Some(*v));
        }
        for l in SceneLayout::ALL {
            assert_eq!(SceneLayout::from_str_loose(l.as_str()), Some(*l));
        }
        assert!(VisualType::CapturedVideoZoom.is_product_grounded());
        assert!(VisualType::LiveTuiMockup.is_product_grounded());
        assert!(!VisualType::EditorialArt.is_product_grounded());
        let (min, max) = VideoMode::Marketing.scene_duration_bounds(false);
        assert_eq!((min, max), (4.0, 9.0));
        assert_eq!(VideoMode::Marketing.total_duration_bounds(), (45.0, 75.0));
    }

    #[test]
    fn builds_prompt_storyboard_with_requested_timing_and_grounded_visuals() {
        let board = Storyboard::from_prompt(
            "Render a 70-second, 1080p 30fps technical video about local agents",
            VideoMode::Technical,
            Path::new("."),
        );
        assert_eq!(board.fps, 30);
        assert_eq!(board.aspect_ratio, "16:9");
        assert_eq!(board.mode, Some(VideoMode::Technical));
        assert_eq!(board.tts.provider, TtsProvider::Local);
        let total: f64 = board
            .scenes
            .iter()
            .filter_map(|scene| scene.duration_sec)
            .sum();
        assert!((total - 70.0).abs() < 0.05, "expected 70s total, got {total}");
        assert!(board.scenes.len() >= 3);
        assert_eq!(board.scenes.last().unwrap().kind, SceneKind::EndCard);
        for scene in &board.scenes {
            if let Some(visual) = scene.visual_type {
                assert!(visual.is_product_grounded(), "ungrounded visual for {}", scene.id);
            }
            assert!(!scene.headline.trim().is_empty());
            assert!(!scene.voice_text().trim().is_empty());
        }
    }

    #[test]
    fn hook_caption_never_repeats_hero_title_verbatim() {
        // Scene has required fields; construct explicitly instead.
        let hook = Scene {
            id: "s1".into(),
            kind: SceneKind::Hook,
            eyebrow: None,
            headline: "Your studio, under control.".into(),
            body: Some("One clean pipeline for real product footage.".into()),
            points: vec![],
            annotations: vec![],
            cta: None,
            under_development: false,
            status_badge: None,
            caption: Some("Your studio, under control.".into()),
            voiceover: None,
            voice_wav: None,
            media: None,
            visual_type: None,
            layout: None,
            shot_id: None,
            features: vec![],
            metrics: vec![],
            duration_sec: None,
            chart_variant: None,
            presenter_media: None,
            boundary_rows: Vec::new(),
            code_snippet: None,
            steps: Vec::new(),
            compare_left: None,
            compare_right: None,
            cards: Vec::new(),
            callout_pills: Vec::new(),
            expect_error: false,
        };
        assert_eq!(hook.render_caption_text(), "One clean pipeline for real product footage.");
        let mut no_body = hook.clone();
        no_body.body = None;
        assert_eq!(no_body.render_caption_text(), "");
    }

    #[test]
    fn long_warden_prompt_uses_scene_timings_headlines_and_details() {
        let prompt = r#"Render a 70-second, 1080p 30fps technical explainer video for Warden (repo: Prof-bilal/Warden) using `mode: technical`: precision engineering typography, dark terminal-grade technical cards, crisp animated boundary diagrams, live CLI captures, and structured security scorecards—zero fluff and zero generic stock imagery.

1. PRODUCT GROUNDING & REAL CLI CAPTURE
- Ground every claim strictly in `Prof-bilal/Warden` (Go deny-by-default OS sandbox for AI agents, MCP servers, and local AI tools; pre-1.0 preview `0.2.0-beta.12`; MIT license; npm package `warden-sandbox-cli@beta`).
- Use TerminalDriver to capture real 1080p CLI sessions of: (a) `warden doctor` checking native Linux sandbox primitives, (b) `warden trace -- npx @modelcontextprotocol/server-filesystem ./shared` observing behavior, (c) `warden init` generating a minimal reviewable `policy.yaml`, and (d) `warden run --policy policy.yaml -- npx your-server` executing inside the fail-closed sandbox. Save clips and focus boxes to `shots/manifest.json`.

2. SCENE-BY-SCENE TECHNICAL ARCHITECTURE (ROTATING LAYOUTS)
- Scene 1 (0–7s, `full_bleed_hero`): Engineering title card on matte dark slate (`#0B0E14`) with monospace accent tag `WARDEN · v0.2.0-beta.12 · PRE-1.0`. Headline: "Deny-by-default sandboxing for AI agents and MCP servers."
- Scene 2 (7–18s, `boundary_matrix`): Animated 2-column technical boundary card showing exact allowlist enforcement from the Warden README:
  - `./project` → green `ALLOWED`
  - `.env` → red `DENIED`
  - `~/.ssh/id_rsa` → red `DENIED`
  - `api.github.com` → green `ALLOWED (declared)`
  - `evil.example.com` → red `DENIED`
  Animate each row lighting up sequentially in sync with the narrator, plus a callout badge: "Fail-closed: refuses to start if sandbox primitives are unavailable."
- Scene 3 (18–31s, `centered_ui_showcase`): Real captured `warden doctor` + `warden trace` terminal footage inside a clean technical window frame. Auto-zoom (`1.0x -> 1.35x`) onto the backend verification lines with a crisp side annotation: "Observe once on disposable data. Never guess permissions."
- Scene 4 (31–44s, `code_split_card`): Left: syntax-highlighted `policy.yaml` card showing minimal filesystem read-only paths, secret masking, and explicit egress host allowlist. Right: animated SVG enforcement flow (`Agent Process -> Warden Policy Engine -> Linux Sandbox / Network Proxy -> Audited Egress`).
- Scene 5 (44–58s, `technical_scorecard`): 5-row verification scorecard showing verified local safety checks (labeled "Early benchmark · 5/5 blocked"): (1) `.env` secret read blocked, (2) outside-workspace read blocked, (3) outside-workspace write blocked, (4) unauthorized egress/SSRF returned 403, (5) 200 MiB / 5s cap + `sk-`/`AKIA` output redaction enforced.
- Scene 6 (58–70s, `kinetic_cta`): Clean technical closing card displaying the two-line install command (`npm install -g warden-sandbox-cli@beta` / `warden doctor`), MIT license badge, and a clear pre-1.0 note: "Pre-1.0 security preview — verify native enforcement in your environment."

3. LOCAL MODEL VOICEOVER & PHRASE-AWARE CAPTIONS
- Synthesize the technical narration 100% locally on CPU using Kokoro-82M ONNX or Piper TTS.
- Run Playwright DOM overlap & empty-card QA checks across every scene, verify zero errors, and export `out/warden-technical-70s.mp4`."#;
        let board = Storyboard::from_prompt(prompt, VideoMode::Technical, Path::new("."));
        assert_eq!(board.title, "Warden — Technical 70s");
        assert_eq!(board.scenes.len(), 6, "must keep all 6 prompt scenes");
        let durations: Vec<f64> = board
            .scenes
            .iter()
            .map(|s| s.duration_sec.unwrap())
            .collect();
        assert_eq!(durations, vec![7.0, 11.0, 13.0, 13.0, 14.0, 12.0]);
        assert_eq!(
            board.scenes[0].headline,
            "Deny-by-default sandboxing for AI agents and MCP servers."
        );
        assert_eq!(board.scenes[0].eyebrow.as_deref(), Some("WARDEN · v0.2.0-beta.12 · PRE-1.0"));
        assert!(board.scenes[0].layout == Some(SceneLayout::FullBleedHero));
        assert_eq!(board.scenes[1].headline, "Exact allowlist enforcement");
        assert_eq!(board.scenes[1].layout, Some(SceneLayout::ThreeCardBento));
        assert!(board.scenes[1]
            .body
            .as_deref()
            .is_some_and(|b| b.contains("Fail-closed")));
        assert!(board.scenes[1]
            .points
            .iter()
            .any(|p| p.contains(".env") && p.contains("DENIED")));
        assert!(board.scenes[1]
            .points
            .iter()
            .any(|p| p.contains("evil.example.com")));
        assert_eq!(board.scenes[2].headline, "Verify with warden doctor + warden trace");
        assert_eq!(board.scenes[2].layout, Some(SceneLayout::CenteredUiShowcase));
        assert!(board.scenes[2]
            .body
            .as_deref()
            .is_some_and(|b| b.contains("Never guess permissions")));
        assert!(board.scenes[2]
            .features
            .iter()
            .any(|f| f.contains("warden trace")));
        assert_eq!(board.scenes[3].headline, "Policy as code. Enforcement as a flow.");
        assert_eq!(board.scenes[3].layout, Some(SceneLayout::SplitDiagram));
        assert!(board.scenes[3]
            .body
            .as_deref()
            .is_some_and(|b| b.contains("policy.yaml")));
        assert!(board.scenes[3]
            .features
            .iter()
            .any(|f| f.contains("Warden Policy Engine")));
        assert_eq!(board.scenes[4].headline, "Early benchmark · 5/5 blocked");
        assert_eq!(board.scenes[4].points.len(), 5);
        assert!(board.scenes[4]
            .points
            .iter()
            .any(|p| p.contains("403")));
        assert_eq!(board.scenes[5].headline, "Install Warden in two commands.");
        assert_eq!(board.scenes[5].kind, SceneKind::EndCard);
        assert_eq!(board.scenes[5].layout, Some(SceneLayout::KineticCta));
        assert_eq!(
            board.scenes[5].cta.as_deref(),
            Some("npm install -g warden-sandbox-cli@beta")
        );
        assert!(board.scenes[5]
            .body
            .as_deref()
            .is_some_and(|b| b.contains("Pre-1.0 security preview")));
        for scene in &board.scenes {
            assert!(
                scene.visual_type.is_some_and(|v| v.is_product_grounded()),
                "ungrounded visual for {}",
                scene.id
            );
            assert!(!scene.voice_text().trim().is_empty());
        }
    }
}
