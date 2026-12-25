use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchetypeSpec {
    pub id: String,
    pub label: String,
    pub description: String,
    pub palette: PaletteTokens,
    pub typography: TypographyTokens,
    pub motion: MotionTokens,
    pub layout: LayoutTokens,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaletteTokens {
    pub background: String,
    pub surface: String,
    pub primary: String,
    pub muted: String,
    pub accent: String,
    pub accent_secondary: String,
    pub caption_bg: String,
    pub caption_fg: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypographyTokens {
    pub display: String,
    pub body: String,
    pub mono: String,
    pub hero_px: f32,
    pub title_px: f32,
    pub body_px: f32,
    pub caption_px: f32,
    pub min_body_px: f32,
    pub min_caption_px: f32,
    pub line_height: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BeatBounds {
    pub min: f64,
    pub max: f64,
}

/// Timing tokens (seconds). Frames are still cards; there is no animation or pan/zoom.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MotionTokens {
    pub hook_max_sec: f64,
    pub beat_sec: BeatBounds,
    pub end_card_min_sec: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutTokens {
    pub header_pct: [u8; 2],
    pub stage_pct: [u8; 2],
    pub caption_lane_pct: [u8; 2],
    pub aspects: BTreeMap<String, AspectLayout>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AspectLayout {
    pub width: u32,
    pub height: u32,
    pub stage_columns: u8,
    pub media_width_pct: u8,
}

const CONCEPTUAL: &str = include_str!("../../assets/video/archetypes/conceptual.json");
const INFORMATIVE: &str = include_str!("../../assets/video/archetypes/informative.json");
const DOCUMENTARY: &str = include_str!("../../assets/video/archetypes/documentary.json");
const MARKETING: &str = include_str!("../../assets/video/archetypes/marketing.json");
const PRODUCT_LAUNCH: &str = include_str!("../../assets/video/archetypes/product_launch.json");

fn parse(raw: &str) -> Result<ArchetypeSpec> {
    serde_json::from_str(raw).context("invalid embedded video archetype spec")
}

pub fn all() -> Vec<ArchetypeSpec> {
    [CONCEPTUAL, INFORMATIVE, DOCUMENTARY, MARKETING, PRODUCT_LAUNCH]
        .into_iter()
        .map(|raw| parse(raw).expect("embedded archetype JSON must be valid"))
        .collect()
}

pub fn load(id: &str) -> Result<ArchetypeSpec> {
    let wanted = id.trim().to_ascii_lowercase();
    let raw = match wanted.as_str() {
        "conceptual" => CONCEPTUAL,
        "informative" => INFORMATIVE,
        "documentary" => DOCUMENTARY,
        "marketing" => MARKETING,
        "product_launch" | "product-launch" => PRODUCT_LAUNCH,
        other => {
            bail!(
                "unknown video archetype `{other}`; available: conceptual, informative, documentary, marketing, product_launch"
            )
        }
    };
    parse(raw)
}

impl ArchetypeSpec {
    pub fn aspect(&self, aspect_ratio: &str) -> Result<&AspectLayout> {
        self.layout
            .aspects
            .get(aspect_ratio.trim())
            .with_context(|| {
                format!(
                    "archetype `{}` has no layout for aspect `{aspect_ratio}` (supported: {})",
                    self.id,
                    self.layout
                        .aspects
                        .keys()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_five_complete_archetypes_with_both_aspects() {
        let specs = all();
        assert_eq!(specs.len(), 5);
        for spec in specs {
            assert!(!spec.palette.background.is_empty());
            assert!(spec.typography.min_body_px >= 24.0);
            assert!(spec.typography.min_caption_px >= 28.0);
            assert!(spec.typography.caption_px >= spec.typography.min_caption_px);
            assert!(spec.motion.beat_sec.min > 0.0);
            assert!(spec.motion.beat_sec.max >= spec.motion.beat_sec.min);
            assert!(spec.motion.end_card_min_sec >= 2.0);
            let wide = spec.aspect("16:9").unwrap();
            let tall = spec.aspect("9:16").unwrap();
            assert_eq!((wide.width, wide.height), (1920, 1080));
            assert_eq!((tall.width, tall.height), (1080, 1920));
            assert_eq!(spec.layout.header_pct, [0, 18]);
            assert_eq!(spec.layout.stage_pct, [18, 80]);
            assert_eq!(spec.layout.caption_lane_pct, [82, 96]);
            let desc = spec.description.to_ascii_lowercase();
            assert!(!desc.contains("kinetic"));
            assert!(!desc.contains("pan"));
            assert!(!desc.contains("zoom"));
            assert!(!desc.contains("reveal"));
        }
    }

    #[test]
    fn unknown_archetype_is_a_clear_error() {
        let err = load("nope").unwrap_err().to_string();
        assert!(err.contains("unknown video archetype"));
        assert!(err.contains("product_launch"));
    }
}
