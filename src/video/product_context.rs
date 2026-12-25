//! Product grounding layer (`product_context.json`).
//!
//! Built from the user's repo/README, target URL, and `shots/manifest.json`
//! before any scene or image provider is called. Captures the brand name,
//! palette, product type, real feature names, real metrics, and the list of
//! captured clips/screenshots available for rendering.

use crate::studio::capture::{ShotEntry, ShotManifest, ShotMediaKind};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProductType {
    Tui,
    WebSaas,
    Desktop,
    Mobile,
    Api,
}

impl ProductType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tui => "tui",
            Self::WebSaas => "web_saas",
            Self::Desktop => "desktop",
            Self::Mobile => "mobile",
            Self::Api => "api",
        }
    }

    pub fn infer(text: &str) -> Self {
        let low = text.to_ascii_lowercase();
        let score = |words: &[&str]| words.iter().filter(|w| low.contains(**w)).count();
        let tui = score(&["ratatui", "terminal", "tui", "cli", "shell", "pty"]) * 2;
        let web = score(&["saas", "web app", "next.js", "react", "browser app", "dashboard"]);
        let desktop = score(&["desktop app", "electron", "tauri", "macos app", "windows app"]);
        let mobile = score(&["ios", "android", "mobile app", "react native", "swiftui"]);
        let api = score(&["rest api", "graphql", "sdk", "endpoint", "webhook"]);
        let best = [
            (tui, Self::Tui),
            (web, Self::WebSaas),
            (desktop, Self::Desktop),
            (mobile, Self::Mobile),
            (api, Self::Api),
        ]
        .into_iter()
        .max_by_key(|(s, _)| *s)
        .unwrap_or((0, Self::Tui));
        if best.0 == 0 { Self::Tui } else { best.1 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrandPalette {
    pub background: String,
    pub surface: String,
    pub primary: String,
    pub muted: String,
    pub accent: String,
    pub accent_secondary: String,
    pub caption_bg: String,
    pub caption_fg: String,
}

impl Default for BrandPalette {
    fn default() -> Self {
        Self {
            background: "#06070B".into(),
            surface: "#12151F".into(),
            primary: "#FFFFFF".into(),
            muted: "#A1A8B8".into(),
            accent: "#F59E0B".into(),
            accent_secondary: "#38BDF8".into(),
            caption_bg: "rgba(10,11,14,0.72)".into(),
            caption_fg: "#FFFFFF".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProductMetric {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub numeric: Option<f64>,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductContext {
    pub brand_name: String,
    pub palette: BrandPalette,
    pub product_type: ProductType,
    pub feature_names: Vec<String>,
    pub metrics: Vec<ProductMetric>,
    pub clips: Vec<ShotEntry>,
    pub screenshots: Vec<ShotEntry>,
    #[serde(default)]
    pub repo_url: Option<String>,
    #[serde(default)]
    pub target_url: Option<String>,
    #[serde(default)]
    pub readme_path: Option<String>,
    #[serde(default)]
    pub generated_at: String,
}

#[derive(Debug, Clone)]
pub struct ProductContextInput {
    pub project_dir: PathBuf,
    pub shots_dir: PathBuf,
    pub brand_override: Option<String>,
    pub target_url: Option<String>,
    pub palette: Option<BrandPalette>,
    pub extra_metrics: Vec<ProductMetric>,
}

impl ProductContext {
    pub fn write(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("failed writing product_context.json to {}", path.display()))
    }

    pub fn grounded_shot_ids(&self) -> Vec<&str> {
        self.clips
            .iter()
            .chain(self.screenshots.iter())
            .map(|s| s.id.as_str())
            .collect()
    }
}

fn strip_markdown(raw: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '*' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            continue;
        }
        if chars[i] == '`' {
            i += 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_label(raw: &str) -> String {
    let cleaned = strip_markdown(raw)
        .trim_matches(|c: char| matches!(c, '|' | '-' | ':' | '#' | ' ' | '•'))
        .trim()
        .to_string();
    if cleaned.chars().count() > 60 {
        cleaned.chars().take(57).collect::<String>() + "..."
    } else {
        cleaned
    }
}

fn parse_numeric_leading(value: &str) -> Option<f64> {
    let numeric: String = value
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
        .filter(|c| *c != ',')
        .collect();
    numeric.parse::<f64>().ok()
}

fn extract_value_token(cell: &str) -> Option<String> {
    let cleaned = strip_markdown(cell);
    let chars: Vec<char> = cleaned.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit()
            && (i == 0 || !(chars[i - 1].is_ascii_alphanumeric() || chars[i - 1] == '_'))
        {
            let start = i;
            let mut j = i;
            while j < chars.len()
                && (chars[j].is_ascii_digit()
                    || matches!(chars[j], '.' | ',' | '/' | ':'))
            {
                j += 1;
            }
            let mut num_end = j;
            while num_end > start && matches!(chars[num_end - 1], '.' | ',' | ':' | '/') {
                num_end -= 1;
            }
            if num_end == start {
                i += 1;
                continue;
            }
            // Keep ratio values like 5/5.
            let mut k = num_end;
            if k < chars.len() && chars[k] == '/' {
                let mut m = k + 1;
                while m < chars.len() && chars[m].is_ascii_digit() {
                    m += 1;
                }
                if m > k + 1 {
                    k = m;
                }
            }
            while k < chars.len() && chars[k] == ' ' {
                k += 1;
            }
            let unit_start = k;
            while k < chars.len()
                && (chars[k].is_ascii_alphabetic()
                    || matches!(chars[k], '%' | '×' | 'x' | '+'))
            {
                k += 1;
            }
            let unit_len = k - unit_start;
            if (1..=10).contains(&unit_len) {
                return Some(chars[start..k].iter().collect::<String>().trim().to_string());
            }
            i = num_end;
            continue;
        }
        i += 1;
    }
    None
}

fn extract_metrics_from_text(text: &str) -> Vec<ProductMetric> {
    let mut metrics: Vec<ProductMetric> = Vec::new();
    let mut push = |label: String, value: String, source: &str| {
        let label = clean_label(&label);
        if label.is_empty() || value.is_empty() {
            return;
        }
        if metrics
            .iter()
            .any(|m| m.label.eq_ignore_ascii_case(&label) && m.value == value)
        {
            return;
        }
        metrics.push(ProductMetric {
            label,
            numeric: parse_numeric_leading(&value),
            value,
            source: Some(source.to_string()),
        });
    };

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Markdown table row: | label | value |
        if trimmed.starts_with('|') && trimmed.matches('|').count() >= 3 {
            let cells: Vec<&str> = trimmed
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .collect();
            for (idx, cell) in cells.iter().enumerate() {
                if cell.chars().all(|c| matches!(c, '-' | ':' | ' ')) {
                    continue;
                }
                if let Some(value) = extract_value_token(cell) {
                    let label = if idx > 0 {
                        cells[idx - 1].to_string()
                    } else {
                        trimmed.to_string()
                    };
                    let label = clean_label(&label);
                    if !label.is_empty()
                        && !label.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '/' | ' '))
                        && !label.eq_ignore_ascii_case(&value)
                    {
                        push(label, value, "readme");
                    }
                }
            }
            continue;
        }
        // Bullets / lines with bold label.
        if let Some(value) = extract_value_token(trimmed) {
            let label = if let Some(start) = trimmed.find("**") {
                if let Some(end_rel) = trimmed[start + 2..].find("**") {
                    trimmed[start + 2..start + 2 + end_rel].to_string()
                } else {
                    trimmed.to_string()
                }
            } else {
                let cut = trimmed.find(&value).unwrap_or(0);
                trimmed[..cut].trim().to_string()
            };
            let label = clean_label(&label);
            let numeric_value = value.trim_end_matches(|c: char| matches!(c, '.' | ','));
            if !label.is_empty()
                && label.chars().count() <= 58
                && !label.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '/' | ' '))
                && !label.to_ascii_lowercase().contains("http")
                && value != "1"
            {
                push(label, numeric_value.to_string(), "readme");
            }
        }
    }
    metrics.truncate(12);
    metrics
}

fn extract_features(text: &str) -> Vec<String> {
    let mut features: Vec<String> = Vec::new();
    let mut push = |raw: &str| {
        let cleaned = clean_label(raw);
        let low = cleaned.to_ascii_lowercase();
        if cleaned.chars().count() < 2 || cleaned.chars().count() > 48 {
            return;
        }
        if features.iter().any(|f| f.eq_ignore_ascii_case(&cleaned)) {
            return;
        }
        if [
            "http", "github", "license", "readme", "table", "usage", "install", "build",
        ]
        .iter()
        .any(|w| low.contains(w))
        {
            return;
        }
        features.push(cleaned);
    };
    // Bold feature names from README bullets.
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('-') || trimmed.starts_with('*') {
            if let Some(start) = trimmed.find("**") {
                if let Some(end_rel) = trimmed[start + 2..].find("**") {
                    push(&trimmed[start + 2..start + 2 + end_rel]);
                }
            }
        }
    }
    // Slash commands mentioned in docs.
    let mut rest = text;
    while let Some(idx) = rest.find('/') {
        let after = &rest[idx + 1..];
        let token: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if token.len() >= 3 && token.chars().any(|c| c.is_ascii_alphabetic()) {
            push(&format!("/{token}"));
        }
        rest = &after[token.len().min(after.len())..];
        if rest.is_empty() {
            break;
        }
    }
    features.truncate(12);
    features
}

fn read_text_if_exists(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn cargo_package_name(project_dir: &Path) -> Option<String> {
    for rel in ["Cargo.toml", "crates/quel-core/Cargo.toml"] {
        if let Some(raw) = read_text_if_exists(&project_dir.join(rel)) {
            for line in raw.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("name") {
                    let rest = rest.trim_start();
                    if let Some(val) = rest.strip_prefix('=') {
                        let name = val.trim().trim_matches('"');
                        if !name.is_empty() {
                            return Some(name.to_string());
                        }
                    }
                }
            }
        }
    }
    if let Some(raw) = read_text_if_exists(&project_dir.join("package.json"))
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(name) = v.get("name").and_then(|n| n.as_str())
    {
        return Some(name.to_string());
    }
    None
}

fn brand_from_readme(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let name = strip_markdown(rest);
            let name = name
                .split(|c: char| matches!(c, '—' | '-' | '|' | ':'))
                .next()
                .unwrap_or(&name)
                .trim();
            if !name.is_empty() {
                return Some(name.chars().take(32).collect());
            }
        }
    }
    None
}

/// Build the grounding context from repo/README, target URL, and shots manifest.
pub fn build_product_context(input: &ProductContextInput) -> Result<ProductContext> {
    let readme_path = [
        input.project_dir.join("README.md"),
        input.project_dir.join("readme.md"),
        input.project_dir.join("docs/README.md"),
    ]
    .into_iter()
    .find(|p| p.is_file());
    let readme = readme_path
        .as_ref()
        .and_then(|p| read_text_if_exists(p))
        .unwrap_or_default();
    let manifest = ShotManifest::load(&input.shots_dir);
    let (clips, screenshots): (Vec<ShotEntry>, Vec<ShotEntry>) = manifest
        .shots
        .iter()
        .cloned()
        .filter(|s| input.shots_dir.join(&s.path).is_file() || Path::new(&s.path).is_absolute())
        .partition(|s| s.media_kind == ShotMediaKind::Video);

    let brand_name = input
        .brand_override
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| brand_from_readme(&readme))
        .or_else(|| cargo_package_name(&input.project_dir))
        .unwrap_or_else(|| "Product".to_string());

    let combined = format!(
        "{}\n{}\n{}",
        readme,
        input.target_url.clone().unwrap_or_default(),
        manifest
            .shots
            .iter()
            .map(|s| format!("{}\n{}", s.id, s.summary))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let product_type = ProductType::infer(&combined);
    let feature_names = extract_features(&readme);
    let mut metrics = extract_metrics_from_text(&readme);
    for extra in &input.extra_metrics {
        if !metrics
            .iter()
            .any(|m| m.label.eq_ignore_ascii_case(&extra.label) && m.value == extra.value)
        {
            metrics.push(extra.clone());
        }
    }
    metrics.truncate(16);

    Ok(ProductContext {
        brand_name,
        palette: input.palette.clone().unwrap_or_default(),
        product_type,
        feature_names,
        metrics,
        clips,
        screenshots,
        repo_url: readme.lines().find_map(|l| {
            let l = l.trim();
            if l.contains("github.com/") {
                l.split_whitespace()
                    .find(|w| w.contains("github.com/"))
                    .map(|w| {
                        w.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | '.'))
                            .to_string()
                    })
            } else {
                None
            }
        }),
        target_url: input.target_url.clone(),
        readme_path: readme_path.map(|p| p.display().to_string()),
        generated_at: chrono::Utc::now().to_rfc3339(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_context_reads_readme_manifest_and_metrics() {
        let tmp = std::env::temp_dir().join(format!("quel-ctx-{}", uuid::Uuid::new_v4()));
        let shots = tmp.join("shots");
        std::fs::create_dir_all(&shots).unwrap();
        std::fs::write(
            tmp.join("README.md"),
            "# Acme Studio\n\nDesigned to run 10+ agents on an 8 GB laptop.\n\n\
             - **Review diff card**: Approve or deny agent edits\n\
             - **Workspace Warden**: fail-closed sandbox\n\n\
             | Idle memory | **3.76 MiB** |\n\
             | Unsafe actions blocked | **5/5** |\n\n\
             Use `/review` and `/capture`.\n",
        )
        .unwrap();
        std::fs::write(shots.join("clip.mp4"), b"x").unwrap();
        std::fs::write(
            shots.join("manifest.json"),
            r#"{"shots":[{"id":"clip","target_type":"terminal","path":"clip.mp4","media_kind":"video","duration_s":3.0,"focus_rects":[],"summary":"terminal capture"}]}"#,
        )
        .unwrap();
        let ctx = build_product_context(&ProductContextInput {
            project_dir: tmp.clone(),
            shots_dir: shots.clone(),
            brand_override: None,
            target_url: Some("https://acme.example".into()),
            palette: None,
            extra_metrics: vec![],
        })
        .unwrap();
        assert_eq!(ctx.brand_name, "Acme Studio");
        assert_eq!(ctx.product_type, ProductType::Tui);
        assert!(ctx.feature_names.iter().any(|f| f.contains("Review diff")));
        assert!(ctx.feature_names.iter().any(|f| f.contains("/review")));
        assert!(ctx.clips.iter().any(|c| c.id == "clip"));
        assert!(ctx.metrics.iter().any(|m| m.value.contains("MiB")), "{:?}", ctx.metrics);
        assert!(ctx.target_url.as_deref() == Some("https://acme.example"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
