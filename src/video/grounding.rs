//! Product grounding: visual routing, product relevance gate, layout rotation,
//! mode pacing, and the editorial-art negative-cliché filter.

use crate::studio::capture::{ShotManifest, ShotMediaKind};
use crate::video::product_context::{ProductContext, ProductMetric};
use crate::video::storyboard::{
    Scene, SceneKind, SceneLayout, VideoMode, VisualType,
};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

pub const PRODUCT_RELEVANCE_MIN_RATIO: f64 = 0.70;

/// Generic stock tropes banned from editorial art prompts.
pub const BANNED_STOCK_TROPES: &[&str] = &[
    "laptop on a desk",
    "random laptop",
    "laptops on desks",
    "dslr camera",
    "camera on a desk",
    "blue neon server room",
    "neon server room",
    "coffee mug",
    "coffee cup",
    "glowing brain",
    "stock photo",
    "handshake",
    "generic office",
    "person typing on a laptop",
    "coding on a laptop",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductRelevance {
    pub grounded_scenes: usize,
    pub total_scenes: usize,
    pub ratio: f64,
    pub passed: bool,
    pub min_ratio: f64,
    pub grounded_types: Vec<String>,
    pub ungrounded_types: Vec<String>,
}

/// Check the hard negative-cliché filter. Returns the matched trope when the
/// prompt asks for a banned stock image.
pub fn editorial_prompt_violation(prompt: &str) -> Option<&'static str> {
    let low = prompt.to_ascii_lowercase();
    for trope in BANNED_STOCK_TROPES {
        if low.contains(trope) {
            return Some(trope);
        }
    }
    let has = |a: &str, b: &str| low.contains(a) && low.contains(b);
    if has("laptop", "desk") {
        return Some("laptops on desks");
    }
    if has("server", "neon") {
        return Some("blue neon server room");
    }
    if low.contains("coffee") && (low.contains("mug") || low.contains("cup")) {
        return Some("coffee mug");
    }
    if has("glowing", "brain") {
        return Some("glowing brain");
    }
    if low.contains("dslr") || (low.contains("camera") && low.contains("desk")) {
        return Some("dslr camera");
    }
    None
}

/// Validate and style-lock an editorial prompt to `brand_kit.json`.
/// Fails when the prompt asks for a banned stock trope.
pub fn screen_editorial_prompt(
    prompt: &str,
    brand_name: &str,
    palette_hex: &[&str],
) -> Result<String> {
    if let Some(trope) = editorial_prompt_violation(prompt) {
        bail!(
            "editorial_art prompt rejected by the negative-cliche filter (banned trope: `{trope}`). \
             Describe a product metaphor grounded in {brand_name} instead of generic stock imagery."
        );
    }
    let palette = palette_hex.join(", ");
    Ok(format!(
        "{}\n\nStyle lock (brand_kit.json): {brand_name} brand palette [{palette}]. \
         Editorial concept art only; no text, no logos, no watermarks. \
         Negative constraints: no random laptops on desks, no DSLR cameras, no blue neon server rooms, \
         no coffee mugs, no glowing brains, no stock-photo cliches.",
        prompt.trim()
    ))
}

/// Route one scene to an explicit `visual_type`. Grounded visuals are preferred.
pub fn route_visual_type(
    scene: &Scene,
    mode: VideoMode,
    scene_index: usize,
    _ctx: &ProductContext,
    manifest: &ShotManifest,
    resolved_media: Option<&std::path::Path>,
    media_is_video: bool,
    media_is_image_prompt: bool,
    editorial_used: usize,
) -> VisualType {
    if let Some(explicit) = scene.visual_type {
        let editorial_allowed = explicit != VisualType::EditorialArt
            || (editorial_used < mode.editorial_art_cap()
                && matches!(scene.kind, SceneKind::Hook | SceneKind::Chapter | SceneKind::Beat));
        if editorial_allowed {
            // If the user asks for captured video/screenshot but no media exists,
            // fall through to a grounded synthetic visual instead of a stock card.
            match explicit {
                VisualType::CapturedVideoZoom if !media_is_video => {}
                VisualType::CapturedUiZoom if resolved_media.is_none() && !media_is_image_prompt => {}
                _ => return explicit,
            }
        }
    }
    if scene.kind == SceneKind::EndCard {
        return VisualType::ProductDiagram;
    }
    // A captured clip/screenshot always wins.
    if media_is_video {
        return VisualType::CapturedVideoZoom;
    }
    if resolved_media.is_some() && !media_is_image_prompt {
        return VisualType::CapturedUiZoom;
    }
    // Shot manifest matches.
    if let Some(shot) = scene
        .shot_id
        .as_deref()
        .and_then(|id| manifest.find(id))
        .or_else(|| manifest.shots.iter().find(|s| s.id == scene.id))
    {
        return match shot.media_kind {
            ShotMediaKind::Video => VisualType::CapturedVideoZoom,
            ShotMediaKind::Image => VisualType::CapturedUiZoom,
        };
    }
    // Editorial art only for hook/metaphor scenes, within the mode cap.
    if media_is_image_prompt
        && editorial_used < mode.editorial_art_cap()
        && matches!(scene.kind, SceneKind::Hook | SceneKind::Chapter)
    {
        return VisualType::EditorialArt;
    }
    // Content-based grounded routing.
    if !scene.metrics.is_empty() {
        return VisualType::MetricChart;
    }
    match mode {
        VideoMode::Marketing => match scene_index % 3 {
            0 => VisualType::ProductDiagram,
            1 => VisualType::LiveTuiMockup,
            _ => VisualType::MetricChart,
        },
        VideoMode::Technical => match scene_index % 3 {
            0 => VisualType::ProductDiagram,
            1 => VisualType::LiveTuiMockup,
            _ => VisualType::MetricChart,
        },
        VideoMode::Presenter => match scene_index % 2 {
            0 => VisualType::ProductDiagram,
            _ => VisualType::MetricChart,
        },
    }
}

/// Enforce the cap on `editorial_art` and the >=70% product-relevance gate.
/// Extra editorial scenes are rerouted to grounded types; if the ratio still
/// fails, the render fails with a clear error.
pub fn enforce_product_relevance(
    scenes: &mut [Scene],
    visuals: &mut [VisualType],
    mode: VideoMode,
) -> Result<ProductRelevance> {
    let total = visuals.len();
    let min_ratio = mode.min_product_grounded_ratio().max(PRODUCT_RELEVANCE_MIN_RATIO);
    // Editorial art is capped both by the mode (`1–2` scenes) and by the
    // Product Relevance Gate: at least `min_ratio` of all scenes must stay grounded.
    let max_ungrounded = if total == 0 {
        0
    } else {
        let min_grounded = (total as f64 * min_ratio - 1e-9).ceil() as usize;
        total.saturating_sub(min_grounded)
    };
    let cap = mode.editorial_art_cap().min(max_ungrounded);
    let mut editorial_seen = 0usize;
    for (idx, visual) in visuals.iter_mut().enumerate() {
        if *visual == VisualType::EditorialArt {
            if editorial_seen < cap && mode != VideoMode::Technical {
                editorial_seen += 1;
            } else {
                *visual = fallback_grounded(scenes[idx].kind, idx);
            }
        }
    }
    let grounded_scenes = visuals.iter().filter(|v| v.is_product_grounded()).count();
    let ratio = if total == 0 {
        0.0
    } else {
        grounded_scenes as f64 / total as f64
    };
    let report = ProductRelevance {
        grounded_scenes,
        total_scenes: total,
        ratio,
        passed: ratio + 1e-9 >= min_ratio,
        min_ratio,
        grounded_types: visuals
            .iter()
            .filter(|v| v.is_product_grounded())
            .map(|v| v.as_str().to_string())
            .collect(),
        ungrounded_types: visuals
            .iter()
            .filter(|v| !v.is_product_grounded())
            .map(|v| v.as_str().to_string())
            .collect(),
    };
    if !report.passed {
        bail!(
            "Product Relevance Gate failed: {}/{} scenes ({:.0}%) use product-grounded visuals; minimum is {:.0}%. \
             Allowed grounded types: captured_video_zoom, captured_ui_zoom, live_tui_mockup, product_diagram, metric_chart.",
            report.grounded_scenes,
            report.total_scenes,
            report.ratio * 100.0,
            report.min_ratio * 100.0
        );
    }
    Ok(report)
}

fn fallback_grounded(kind: SceneKind, idx: usize) -> VisualType {
    if kind == SceneKind::EndCard {
        return VisualType::ProductDiagram;
    }
    match idx % 3 {
        0 => VisualType::ProductDiagram,
        1 => VisualType::LiveTuiMockup,
        _ => VisualType::MetricChart,
    }
}

/// Assign layouts with rotation and forbid two consecutive scenes from using
/// the same layout. End cards always use `kinetic_cta`.
pub fn assign_layouts(scenes: &[Scene], mode: VideoMode) -> Vec<SceneLayout> {
    let rotation: &[SceneLayout] = match mode {
        VideoMode::Marketing => &[
            SceneLayout::FullBleedHero,
            SceneLayout::CenteredUiShowcase,
            SceneLayout::SplitFeature,
            SceneLayout::ThreeCardBento,
            SceneLayout::MetricSpotlight,
            SceneLayout::LiveTuiMockup,
        SceneLayout::SplitDiagram,
            SceneLayout::ThreeCardBento,
            SceneLayout::CenteredUiShowcase,
        ],
        VideoMode::Technical => &[
            SceneLayout::SplitFeature,
            SceneLayout::CenteredUiShowcase,
            SceneLayout::MetricSpotlight,
            SceneLayout::LiveTuiMockup,
        SceneLayout::SplitDiagram,
            SceneLayout::ThreeCardBento,
            SceneLayout::FullBleedHero,
        ],
        VideoMode::Presenter => &[
            SceneLayout::SplitFeature,
            SceneLayout::CenteredUiShowcase,
            SceneLayout::FullBleedHero,
            SceneLayout::ThreeCardBento,
            SceneLayout::MetricSpotlight,
            SceneLayout::LiveTuiMockup,
        SceneLayout::SplitDiagram,
        ],
    };
    let mut out: Vec<SceneLayout> = Vec::with_capacity(scenes.len());
    let mut cursor = 0usize;
    for (idx, scene) in scenes.iter().enumerate() {
        let mut layout = if idx + 1 == scenes.len() || scene.kind == SceneKind::EndCard {
            SceneLayout::KineticCta
        } else if let Some(explicit) = scene.layout {
            explicit
        } else {
            let l = rotation[cursor % rotation.len()];
            cursor += 1;
            l
        };
        if let Some(prev) = out.last()
            && *prev == layout
        {
            // Advance through the rotation until the layout differs.
            for step in 0..rotation.len() {
                let candidate = rotation[(cursor + step) % rotation.len()];
                if candidate != layout && !(idx + 1 == scenes.len() && candidate == SceneLayout::KineticCta) {
                    layout = candidate;
                    cursor += step + 1;
                    break;
                }
            }
            if out.last() == Some(&layout) {
                layout = SceneLayout::ThreeCardBento;
                if out.last() == Some(&layout) {
                    layout = SceneLayout::SplitFeature;
                }
            }
        }
        out.push(layout);
    }
    out
}

/// Enforce mode pacing. Marketing: 4–9s per scene, default total 45–75s by
/// padding/trimming within scene bounds when possible. Returns the adjusted
/// durations and warnings.
pub fn fit_scene_durations(
    scenes: &[Scene],
    raw_durations: &[f64],
    mode: VideoMode,
) -> (Vec<f64>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut durations: Vec<f64> = scenes
        .iter()
        .zip(raw_durations.iter())
        .map(|(scene, &dur)| {
            if let Some(explicit) = scene.duration_sec {
                return explicit.max(0.5);
            }
            let (min, max) = mode.scene_duration_bounds(scene.kind == SceneKind::EndCard);
            let clamped = dur.clamp(min, max);
            if (clamped - dur).abs() > 0.05 {
                warnings.push(format!(
                    "scene `{}` duration {:.2}s clamped to {:.2}s for {} mode.",
                    scene.id,
                    dur,
                    clamped,
                    mode.as_str()
                ));
            }
            clamped
        })
        .collect();
    if mode == VideoMode::Marketing {
        let (min_total, max_total) = mode.total_duration_bounds();
        let total: f64 = durations.iter().sum();
        if total < min_total {
            let mut deficit = min_total - total;
            let mut progressed = true;
            while deficit > 0.01 && progressed {
                progressed = false;
                for (idx, scene) in scenes.iter().enumerate() {
                    if scene.duration_sec.is_some() {
                        continue;
                    }
                    let (_, max) = mode.scene_duration_bounds(scene.kind == SceneKind::EndCard);
                    if durations[idx] + 0.05 <= max && deficit > 0.0 {
                        durations[idx] += 0.05_f64.min(deficit);
                        deficit -= 0.05_f64.min(deficit);
                        progressed = true;
                    }
                }
                if !progressed {
                    break;
                }
            }
            let new_total: f64 = durations.iter().sum();
            if new_total < min_total - 0.5 {
                warnings.push(format!(
                    "marketing total {:.1}s is below the {:.0}s default; add more scenes to reach 45–75s.",
                    new_total, min_total
                ));
            } else {
                warnings.push(format!(
                    "marketing scenes padded from {:.1}s to {:.1}s to meet the {:.0}s default.",
                    total, new_total, min_total
                ));
            }
        } else if total > max_total {
            let mut excess = total - max_total;
            let mut progressed = true;
            while excess > 0.01 && progressed {
                progressed = false;
                for (idx, scene) in scenes.iter().enumerate() {
                    if scene.duration_sec.is_some() {
                        continue;
                    }
                    let (min, _) = mode.scene_duration_bounds(scene.kind == SceneKind::EndCard);
                    if durations[idx] - 0.05 >= min && excess > 0.0 {
                        durations[idx] -= 0.05_f64.min(excess);
                        excess -= 0.05_f64.min(excess);
                        progressed = true;
                    }
                }
                if !progressed {
                    break;
                }
            }
            let new_total: f64 = durations.iter().sum();
            if new_total > max_total + 0.5 {
                warnings.push(format!(
                    "marketing total {:.1}s is above the {:.0}s default; reduce scene count or duration.",
                    new_total, max_total
                ));
            } else {
                warnings.push(format!(
                    "marketing scenes trimmed from {:.1}s to {:.1}s to meet the {:.0}s default.",
                    total, new_total, max_total
                ));
            }
        }
    }
    (durations, warnings)
}

/// Pick metrics for a scene: explicit scene metrics first, then product context.
/// Strict display metric filter: keeps only explicit finite numeric values with
/// concise labels (`<= 28 chars`), rejecting scraped README regex junk such as
/// chmod modes (`0700`), prose fragments, or `A -> B` ranges.
pub fn is_valid_display_metric(m: &ProductMetric) -> bool {
    let label = m.label.trim();
    let val = m.value.trim();
    if label.is_empty() || label.chars().count() > 28 {
        return false;
    }
    let low_label = label.to_ascii_lowercase();
    let low_val = val.to_ascii_lowercase();
    if low_label.contains("seconds")
        || low_label.contains("tools that")
        || low_label.contains("lockfile")
        || low_val.contains("lockfile")
        || val.contains("->")
        || val.contains('→')
    {
        return false;
    }
    for mode_tok in ["0700", "0600", "0644", "0755"] {
        if label.contains(mode_tok) || val.contains(mode_tok) {
            return false;
        }
    }
    m.numeric.is_some_and(|n| n.is_finite())
}

pub fn scene_metrics(scene: &Scene, _ctx: &ProductContext, max: usize) -> Vec<ProductMetric> {
    let mut out: Vec<ProductMetric> = scene
        .metrics
        .iter()
        .map(|m| ProductMetric {
            label: m.label.clone(),
            value: m.value.clone(),
            numeric: m.numeric.or_else(|| {
                m.value
                    .chars()
                    .skip_while(|c| !c.is_ascii_digit())
                    .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
                    .filter(|c| *c != ',')
                    .collect::<String>()
                    .parse::<f64>()
                    .ok()
            }),
            source: Some("storyboard".into()),
        })
        .filter(is_valid_display_metric)
        .collect();
    out.truncate(max);
    out
}

/// Pick real feature labels for diagrams/mockups.
pub fn scene_features(scene: &Scene, ctx: &ProductContext, max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in scene
        .features
        .iter()
        .chain(scene.points.iter())
        .chain(scene.annotations.iter())
    {
        let cleaned = f.trim();
        if !cleaned.is_empty() && !out.iter().any(|e| e == cleaned) {
            out.push(cleaned.to_string());
        }
    }
    // Prefer non-command features from product context for diagrams.
    for f in ctx.feature_names.iter() {
        if out.len() >= max {
            break;
        }
        if !out.iter().any(|e| e.eq_ignore_ascii_case(f)) && !f.starts_with('/') {
            out.push(f.clone());
        }
    }
    if out.is_empty() {
        out = ctx.feature_names.iter().take(max).cloned().collect();
    }
    out.truncate(max);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::product_context::BrandPalette;
    use crate::video::storyboard::{MediaKind, MediaSpec, MetricInput};

    fn scene(id: &str, kind: SceneKind) -> Scene {
        Scene {
            id: id.into(),
            kind,
            eyebrow: None,
            headline: "Headline".into(),
            body: None,
            points: vec![],
            annotations: vec![],
            cta: None,
            under_development: false,
            status_badge: None,
            caption: Some("A different caption line.".into()),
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
        }
    }

    fn ctx() -> ProductContext {
        ProductContext {
            brand_name: "Quel".into(),
            palette: BrandPalette::default(),
            product_type: crate::video::product_context::ProductType::Tui,
            feature_names: vec!["Warden".into(), "Mux".into(), "Studio".into()],
            metrics: vec![],
            clips: vec![],
            screenshots: vec![],
            repo_url: None,
            target_url: None,
            readme_path: None,
            generated_at: String::new(),
        }
    }

    #[test]
    fn editorial_filter_blocks_stock_tropes() {
        assert!(editorial_prompt_violation("a laptop on a desk with a coffee mug").is_some());
        assert!(editorial_prompt_violation("blue neon server room").is_some());
        assert!(editorial_prompt_violation("glowing brain hologram").is_some());
        assert!(editorial_prompt_violation("brass containment cube, amber rim light").is_none());
        let safe = screen_editorial_prompt("brass containment cube", "Quel", &["#F59E0B"]).unwrap();
        assert!(safe.contains("Style lock"));
        assert!(safe.contains("no random laptops on desks"));
        assert!(screen_editorial_prompt("dslr camera on a desk", "Quel", &["#F59E0B"]).is_err());
    }

    #[test]
    fn relevance_gate_enforces_seventy_percent_and_reroutes_extra_editorial() {
        let mode = VideoMode::Marketing;
        let mut scenes = vec![
            scene("s1", SceneKind::Beat),
            scene("s2", SceneKind::Beat),
            scene("s3", SceneKind::Beat),
            scene("s4", SceneKind::Beat),
            scene("s5", SceneKind::EndCard),
        ];
        let mut visuals = vec![
            VisualType::EditorialArt,
            VisualType::EditorialArt,
            VisualType::EditorialArt,
            VisualType::ProductDiagram,
            VisualType::MetricChart,
        ];
        let report = enforce_product_relevance(&mut scenes, &mut visuals, mode).unwrap();
        assert!(report.passed);
        assert_eq!(report.grounded_scenes, 4);
        assert_eq!(visuals.iter().filter(|v| **v == VisualType::EditorialArt).count(), 1);
        assert!(report.ratio >= 0.70);

        let mut bad = vec![VisualType::EditorialArt; 5];
        let mut bad_scenes = vec![scene("a", SceneKind::Beat); 5];
        let report = enforce_product_relevance(&mut bad_scenes, &mut bad, mode).unwrap();
        assert!(report.passed, "extra editorial art is rerouted to grounded types");
        assert_eq!(report.grounded_scenes, 4);
        assert_eq!(bad.iter().filter(|v| **v == VisualType::EditorialArt).count(), 1);
    }

    #[test]
    fn layouts_rotate_and_never_repeat_consecutively() {
        let scenes: Vec<Scene> = (0..7)
            .map(|i| scene(&format!("s{i}"), if i == 6 { SceneKind::EndCard } else { SceneKind::Beat }))
            .collect();
        for mode in VideoMode::ALL {
            let layouts = assign_layouts(&scenes, *mode);
            assert_eq!(layouts.len(), scenes.len());
            assert_eq!(*layouts.last().unwrap(), SceneLayout::KineticCta);
            for pair in layouts.windows(2) {
                assert_ne!(pair[0], pair[1], "consecutive duplicate layout in {:?}", mode);
            }
            let distinct: std::collections::HashSet<_> = layouts.iter().collect();
            assert!(distinct.len() >= 5, "expected 5+ layouts, got {:?}", distinct);
        }
    }

    #[test]
    fn marketing_pacing_clamps_and_fits_duration_window() {
        let scenes: Vec<Scene> = (0..6)
            .map(|i| scene(&format!("s{i}"), if i == 5 { SceneKind::EndCard } else { SceneKind::Beat }))
            .collect();
        let raw = vec![2.0, 14.0, 4.0, 4.0, 4.0, 4.0];
        let (durations, warnings) = fit_scene_durations(&scenes, &raw, VideoMode::Marketing);
        for (idx, dur) in durations.iter().enumerate() {
            let (min, max) = VideoMode::Marketing.scene_duration_bounds(scenes[idx].kind == SceneKind::EndCard);
            assert!(*dur >= min - 1e-6 && *dur <= max + 1e-6, "{dur}");
        }
        let total: f64 = durations.iter().sum();
        assert!(total >= 45.0 - 0.1 && total <= 75.0 + 0.1, "total {total}");
        assert!(!warnings.is_empty());
    }

    #[test]
    fn auto_routing_is_product_grounded_without_shots() {
        let manifest = ShotManifest::default();
        let mut s = scene("s1", SceneKind::Beat);
        s.metrics = vec![MetricInput {
            label: "Latency".into(),
            value: "12ms".into(),
            numeric: Some(12.0),
        }];
        let v = route_visual_type(&s, VideoMode::Marketing, 0, &ctx(), &manifest, None, false, false, 0);
        assert_eq!(v, VisualType::MetricChart);
        let s2 = scene("s2", SceneKind::Beat);
        let v2 = route_visual_type(&s2, VideoMode::Marketing, 1, &ctx(), &manifest, None, false, false, 0);
        assert!(v2.is_product_grounded());
        let s3 = scene("s3", SceneKind::Hook);
        let v3 = route_visual_type(
            &s3,
            VideoMode::Marketing,
            0,
            &ctx(),
            &manifest,
            None,
            false,
            true,
            0,
        );
        assert_eq!(v3, VisualType::EditorialArt);
        let s4 = Scene {
            media: Some(MediaSpec {
                kind: MediaKind::Clip,
                ..Default::default()
            }),
            ..scene("s4", SceneKind::Beat)
        };
        let v4 = route_visual_type(&s4, VideoMode::Marketing, 0, &ctx(), &manifest, Some(std::path::Path::new("x.mp4")), true, false, 0);
        assert_eq!(v4, VisualType::CapturedVideoZoom);
    }

    #[test]
    fn metric_filter_rejects_lockfile_and_chmod_junk_and_ignores_ctx_metrics() {
        let mut s = scene("m1", SceneKind::Beat);
        s.metrics = vec![
            MetricInput { label: "Idle RAM".into(), value: "18 MB".into(), numeric: Some(18.0) },
            MetricInput { label: "256 lockfile".into(), value: "256".into(), numeric: Some(256.0) },
            MetricInput { label: "0700 and".into(), value: "0700".into(), numeric: Some(700.0) },
            MetricInput { label: "3600 seconds".into(), value: "3600".into(), numeric: Some(3600.0) },
            MetricInput { label: "Growth".into(), value: "386 GB -> 693 GB".into(), numeric: Some(693.0) },
        ];
        let mut c = ctx();
        c.metrics.push(ProductMetric {
            label: "Scraped".into(),
            value: "99".into(),
            numeric: Some(99.0),
            source: Some("readme".into()),
        });
        let kept = scene_metrics(&s, &c, 4);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].label, "Idle RAM");
    }
}
