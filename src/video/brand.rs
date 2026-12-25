use crate::video::modes::ModeBlueprint;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Decoupled visual skin (**Style Kit**) independent of the structural `ModeBlueprint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum StyleKitId {
    #[default]
    SwissMono,
    TerminalNoir,
    EditorialConcept,
    EditorialCinema,
    EditorialWarm,
    Mascot2d,
}

impl StyleKitId {
    pub const ALL: &'static [StyleKitId] = &[
        Self::SwissMono,
        Self::TerminalNoir,
        Self::EditorialConcept,
        Self::EditorialCinema,
        Self::EditorialWarm,
        Self::Mascot2d,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SwissMono => "swiss-mono",
            Self::TerminalNoir => "terminal-noir",
            Self::EditorialConcept => "editorial-concept",
            Self::EditorialCinema => "editorial-cinema",
            Self::EditorialWarm => "editorial-warm",
            Self::Mascot2d => "mascot-2d",
        }
    }

    pub fn from_str_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "terminal-noir" | "terminal" | "noir" => Self::TerminalNoir,
            "editorial-concept" | "concept" => Self::EditorialConcept,
            "editorial-cinema" | "cinema" => Self::EditorialCinema,
            "editorial-warm" | "warm" => Self::EditorialWarm,
            "editorial" => Self::EditorialConcept,
            "mascot-2d" | "mascot" => Self::Mascot2d,
            _ => Self::SwissMono,
        }
    }
}

/// Caption presentation mode decoupled from the visual skin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CaptionMode {
    KineticHeadline,
    #[default]
    KaraokePill,
    MinimalSubtitle,
    None,
}

impl CaptionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::KineticHeadline => "kinetic_headline",
            Self::KaraokePill => "karaoke_pill",
            Self::MinimalSubtitle => "minimal_subtitle",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct BrandColors {
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub surface: Option<String>,
    #[serde(default)]
    pub primary: Option<String>,
    #[serde(default)]
    pub muted: Option<String>,
    #[serde(default)]
    pub accent: Option<String>,
    #[serde(default)]
    pub accent_secondary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct BrandFonts {
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub mono: Option<String>,
}

/// Per-project `.quel/brand.json` configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ProjectBrandFile {
    #[serde(default)]
    pub style: Option<StyleKitId>,
    #[serde(default)]
    pub caption_mode: Option<CaptionMode>,
    #[serde(default)]
    pub colors: Option<BrandColors>,
    #[serde(default)]
    pub fonts: Option<BrandFonts>,
}

/// Resolved Style Kit tokens (sanitized and safe for CSS/SVG interpolation).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolvedStyleTokens {
    pub style: StyleKitId,
    pub caption_mode: CaptionMode,
    pub background: String,
    pub surface: String,
    pub primary: String,
    pub muted: String,
    pub accent: String,
    pub accent_secondary: String,
    pub font_display: String,
    pub font_body: String,
    pub font_mono: String,
}

/// Strict CSS hex color validator matching `#RGB`, `#RRGGBB`, or `#RRGGBBAA`.
pub fn safe_hex(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#')
        && matches!(hex.len(), 3 | 6 | 8)
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return trimmed.to_string();
    }
    fallback.to_string()
}

/// Sanitize font-family tokens before injecting into CSS/SVG `<style>`.
pub fn safe_font_family(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| {
            !matches!(c, '"' | '\'' | ';' | '{' | '}' | '\n' | '\r' | '<' | '>' | '\\')
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Built-in palette & typography tokens for each decoupled Style Kit.
pub fn style_kit_defaults(style: StyleKitId) -> ResolvedStyleTokens {
    match style {
        StyleKitId::SwissMono => ResolvedStyleTokens {
            style,
            caption_mode: CaptionMode::KineticHeadline,
            background: "#080808".into(),
            surface: "#101010".into(),
            primary: "#FFFFFF".into(),
            muted: "#8C8C8C".into(),
            accent: "#FFFFFF".into(),
            accent_secondary: "#A3A3A3".into(),
            font_display: "Inter, Helvetica Neue, Arial, sans-serif".into(),
            font_body: "Inter, Helvetica Neue, Arial, sans-serif".into(),
            font_mono: "JetBrains Mono, ui-monospace, monospace".into(),
        },
        StyleKitId::TerminalNoir => ResolvedStyleTokens {
            style,
            caption_mode: CaptionMode::KaraokePill,
            background: "#0B0E14".into(),
            surface: "#121722".into(),
            primary: "#F8FAFC".into(),
            muted: "#94A3B8".into(),
            accent: "#F59E0B".into(),
            accent_secondary: "#38BDF8".into(),
            font_display: "Inter, sans-serif".into(),
            font_body: "Inter, sans-serif".into(),
            font_mono: "JetBrains Mono, ui-monospace, monospace".into(),
        },
        StyleKitId::EditorialConcept => ResolvedStyleTokens {
            style,
            caption_mode: CaptionMode::MinimalSubtitle,
            background: "#0D0D10".into(),
            surface: "#16161C".into(),
            primary: "#F4F4F5".into(),
            muted: "#A1A1AA".into(),
            accent: "#E4C580".into(),
            accent_secondary: "#93C5FD".into(),
            font_display: "Georgia, Inter, serif".into(),
            font_body: "Inter, sans-serif".into(),
            font_mono: "JetBrains Mono, ui-monospace, monospace".into(),
        },
        StyleKitId::EditorialCinema => ResolvedStyleTokens {
            style,
            caption_mode: CaptionMode::MinimalSubtitle,
            background: "#0A0908".into(),
            surface: "#161310".into(),
            primary: "#F3EDE4".into(),
            muted: "#A89888".into(),
            accent: "#C4A574".into(),
            accent_secondary: "#7A8B9A".into(),
            font_display: "Georgia, Inter, serif".into(),
            font_body: "Inter, sans-serif".into(),
            font_mono: "JetBrains Mono, ui-monospace, monospace".into(),
        },
        StyleKitId::EditorialWarm => ResolvedStyleTokens {
            style,
            caption_mode: CaptionMode::KaraokePill,
            background: "#1A120C".into(),
            surface: "#241910".into(),
            primary: "#FFF6EB".into(),
            muted: "#C4A990".into(),
            accent: "#E8A05A".into(),
            accent_secondary: "#D97757".into(),
            font_display: "Georgia, Inter, serif".into(),
            font_body: "Inter, sans-serif".into(),
            font_mono: "JetBrains Mono, ui-monospace, monospace".into(),
        },
        StyleKitId::Mascot2d => ResolvedStyleTokens {
            style,
            caption_mode: CaptionMode::KaraokePill,
            background: "#0F1117".into(),
            surface: "#191C26".into(),
            primary: "#FFFFFF".into(),
            muted: "#A1A7B5".into(),
            accent: "#34D399".into(),
            accent_secondary: "#FBBF24".into(),
            font_display: "Inter, sans-serif".into(),
            font_body: "Inter, sans-serif".into(),
            font_mono: "JetBrains Mono, ui-monospace, monospace".into(),
        },
    }
}

/// Load optional `<project_dir>/.quel/brand.json` and resolve final sanitized
/// Style Kit tokens using `blueprint` defaults when fields are omitted.
pub fn load_project_brand(
    project_dir: &Path,
    blueprint: Option<&ModeBlueprint>,
) -> ResolvedStyleTokens {
    let default_style = blueprint
        .map(|bp| StyleKitId::from_str_loose(&bp.style_default))
        .unwrap_or(StyleKitId::SwissMono);
    let default_caption = blueprint
        .map(|bp| {
            if !bp.caption_default {
                CaptionMode::None
            } else if default_style == StyleKitId::SwissMono {
                CaptionMode::KineticHeadline
            } else {
                CaptionMode::KaraokePill
            }
        })
        .unwrap_or(CaptionMode::KaraokePill);

    let file_path = project_dir.join(".quel").join("brand.json");
    let parsed: ProjectBrandFile = std::fs::read_to_string(&file_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();

    let style = parsed.style.unwrap_or(default_style);
    let mut tokens = style_kit_defaults(style);
    tokens.caption_mode = parsed.caption_mode.unwrap_or(default_caption);

    if let Some(colors) = parsed.colors {
        if let Some(v) = colors.background {
            tokens.background = safe_hex(&v, &tokens.background);
        }
        if let Some(v) = colors.surface {
            tokens.surface = safe_hex(&v, &tokens.surface);
        }
        if let Some(v) = colors.primary {
            tokens.primary = safe_hex(&v, &tokens.primary);
        }
        if let Some(v) = colors.muted {
            tokens.muted = safe_hex(&v, &tokens.muted);
        }
        if let Some(v) = colors.accent {
            tokens.accent = safe_hex(&v, &tokens.accent);
        }
        if let Some(v) = colors.accent_secondary {
            tokens.accent_secondary = safe_hex(&v, &tokens.accent_secondary);
        }
    }

    if let Some(fonts) = parsed.fonts {
        if let Some(v) = fonts.display {
            tokens.font_display = safe_font_family(&v, &tokens.font_display);
        }
        if let Some(v) = fonts.body {
            tokens.font_body = safe_font_family(&v, &tokens.font_body);
        }
        if let Some(v) = fonts.mono {
            tokens.font_mono = safe_font_family(&v, &tokens.font_mono);
        }
    }

    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::modes::load_blueprint;

    #[test]
    fn loads_project_brand_json_with_safe_color_and_font_validation() {
        let tmp = std::env::temp_dir().join(format!("quel-brand-{}", uuid::Uuid::new_v4()));
        let quel_dir = tmp.join(".quel");
        std::fs::create_dir_all(&quel_dir).unwrap();
        std::fs::write(
            quel_dir.join("brand.json"),
            r##"{
              "style": "terminal-noir",
              "caption_mode": "minimal_subtitle",
              "colors": {
                "background": "#0B0E14",
                "accent": "red; background:url(evil)"
              },
              "fonts": {
                "display": "Space Grotesk; } body { display:none"
              }
            }"##,
        )
        .unwrap();

        let bp = load_blueprint("reels-short", Some(&tmp)).unwrap();
        let resolved = load_project_brand(&tmp, Some(&bp));
        assert_eq!(resolved.style, StyleKitId::TerminalNoir);
        assert_eq!(resolved.caption_mode, CaptionMode::MinimalSubtitle);
        assert_eq!(resolved.background, "#0B0E14");
        // Invalid color falls back to Style Kit default.
        assert_eq!(resolved.accent, "#F59E0B");
        // Font family strips CSS injection characters.
        assert!(!resolved.font_display.contains(';'));
        assert!(!resolved.font_display.contains('{'));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn style_kit_defaults_and_caption_mode_follow_blueprint() {
        let tmp = std::env::temp_dir().join(format!("quel-brand-def-{}", uuid::Uuid::new_v4()));
        let loop_bp = load_blueprint("landing-loop", Some(&tmp)).unwrap();
        let loop_brand = load_project_brand(&tmp, Some(&loop_bp));
        assert_eq!(loop_brand.style, StyleKitId::SwissMono);
        assert_eq!(loop_brand.background, "#080808");
        assert_eq!(loop_brand.caption_mode, CaptionMode::None);

        let reels_bp = load_blueprint("reels-short", Some(&tmp)).unwrap();
        let reels_brand = load_project_brand(&tmp, Some(&reels_bp));
        assert_eq!(reels_brand.style, StyleKitId::SwissMono);
        assert_eq!(reels_brand.caption_mode, CaptionMode::KineticHeadline);
    }
}
