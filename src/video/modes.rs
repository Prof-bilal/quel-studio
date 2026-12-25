//! Declarative `ModeBlueprint` contracts loaded from built-in JSON assets
//! (`assets/studio/modes/*.json`) with optional user overrides under
//! `<project>/.quel/video-modes/*.json`.

use crate::video::storyboard::{Storyboard, VideoMode, check_meta_prompt_narration};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::Path;

const BUILTIN_MODE_JSONS: &[(&str, &str)] = &[
    ("x-launch", include_str!("../../assets/studio/modes/x-launch.json")),
    ("reels-short", include_str!("../../assets/studio/modes/reels-short.json")),
    ("landing-loop", include_str!("../../assets/studio/modes/landing-loop.json")),
    ("youtube-explainer", include_str!("../../assets/studio/modes/youtube-explainer.json")),
    ("technical", include_str!("../../assets/studio/modes/technical.json")),
    ("documentary", include_str!("../../assets/studio/modes/documentary.json")),
    ("changelog", include_str!("../../assets/studio/modes/changelog.json")),
    ("concept", include_str!("../../assets/studio/modes/concept.json")),
];

/// `concept` mode skips `TerminalDriver`/`WebDriver` capture when no project path is supplied.
pub fn mode_skips_cli_capture(mode_id: &str, has_project_path: bool) -> bool {
    mode_id.trim().eq_ignore_ascii_case("concept") && !has_project_path
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioPolicy {
    Vo,
    VoSfx,
    MutedLoop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SafeZones {
    pub top_pct: u8,
    pub bottom_pct: u8,
    pub left_pct: u8,
    pub right_pct: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModeBlueprint {
    pub id: String,
    pub aspect: Vec<String>,
    pub min_sec: f64,
    pub max_sec: f64,
    pub max_beat_sec: f64,
    #[serde(default)]
    pub hook_max_sec: Option<f64>,
    pub audio_policy: AudioPolicy,
    pub caption_default: bool,
    pub style_default: String,
    #[serde(default)]
    pub max_size_mb: Option<f64>,
    #[serde(default)]
    pub max_features: Option<usize>,
    pub safe_zones: SafeZones,
    pub slot_skeleton: Vec<String>,
    pub allowed_primitives: Vec<String>,
    pub banned_primitives: Vec<String>,
}

/// Map legacy mode names (`marketing` -> `x-launch`, `presenter` -> `youtube-explainer`)
/// and normalize dashes/underscores. Returns `(canonical_id, was_alias)`.
pub fn resolve_mode_alias(raw: &str) -> (String, bool) {
    let norm = raw.trim().to_ascii_lowercase().replace('_', "-");
    match norm.as_str() {
        "marketing" | "marketer" | "launch" => ("x-launch".to_string(), true),
        "presenter" | "avatar" | "talking-head" => ("youtube-explainer".to_string(), true),
        "tech" | "deep-dive" => ("technical".to_string(), true),
        other => (other.to_string(), false),
    }
}

pub fn blueprint_id_for_mode(mode: VideoMode) -> &'static str {
    match mode {
        VideoMode::Marketing => "x-launch",
        VideoMode::Technical => "technical",
        VideoMode::Presenter => "youtube-explainer",
    }
}

/// Map a canonical blueprint id onto the legacy `VideoMode` used for pacing,
/// grounding ratios, and editorial-art caps inside the render pipeline.
pub fn video_mode_for_blueprint(id: &str) -> VideoMode {
    match id {
        "technical" => VideoMode::Technical,
        "youtube-explainer" => VideoMode::Presenter,
        _ => VideoMode::Marketing,
    }
}

pub fn all_builtin_blueprints() -> Vec<ModeBlueprint> {
    BUILTIN_MODE_JSONS
        .iter()
        .filter_map(|(_, raw)| serde_json::from_str::<ModeBlueprint>(raw).ok())
        .collect()
}

/// Load a `ModeBlueprint` by ID or legacy alias, checking
/// `<project>/.quel/video-modes/<id>.json` first so users can override built-ins.
pub fn load_blueprint(id_or_alias: &str, project_dir: Option<&Path>) -> Result<ModeBlueprint> {
    let (canonical, was_alias) = resolve_mode_alias(id_or_alias);
    if was_alias {
        eprintln!("[quel-video] mapped legacy mode alias `{id_or_alias}` -> `{canonical}`");
    }
    if let Some(proj) = project_dir {
        let override_path = proj
            .join(".quel/video-modes")
            .join(format!("{canonical}.json"));
        if override_path.is_file() {
            let raw = std::fs::read_to_string(&override_path)
                .with_context(|| format!("read mode blueprint override {}", override_path.display()))?;
            let bp: ModeBlueprint = serde_json::from_str(&raw)
                .with_context(|| format!("invalid mode blueprint JSON {}", override_path.display()))?;
            return Ok(bp);
        }
    }
    for (id, raw) in BUILTIN_MODE_JSONS {
        if *id == canonical {
            return serde_json::from_str::<ModeBlueprint>(raw)
                .with_context(|| format!("invalid built-in mode blueprint `{id}`"));
        }
    }
    bail!(
        "unknown video mode blueprint `{id_or_alias}` (available: x-launch, reels-short, landing-loop, youtube-explainer, technical, documentary, changelog, concept)"
    )
}

const EXTRA_META_PROMPT_PHRASES: &[&str] = &[
    "use terminaldriver",
    "render a ",
    "save clips to",
    "playwright dom qa",
    "capture real terminal",
    "mode: ",
];

/// Deterministically repair harmless LLM storyboard drift before blueprint validation:
/// 1. Deduplicate empty or duplicate scene IDs (`s1`, `s1_2`, ...).
/// 2. Auto-rotate consecutive duplicate layouts (preserving `title_hook` for Scene 0
///    and `kinetic_cta` for `end_card`) to the next allowed distinct layout.
/// 3. Auto-scale minor total-duration drift within `±25%` of `[bp.min_sec, bp.max_sec]`.
///
/// Does NOT weaken banned-primitive, empty-headline/narration, or meta-prompt leak guards.
pub fn auto_repair_storyboard_for_blueprint(board: &mut Storyboard, bp: &ModeBlueprint) {
    use crate::video::storyboard::{SceneKind, SceneLayout};

    let candidate_layouts: Vec<SceneLayout> = SceneLayout::ALL
        .iter()
        .copied()
        .filter(|l| *l != SceneLayout::KineticCta && !bp.banned_primitives.iter().any(|b| b == l.as_str()))
        .collect();

    let mut seen_ids = std::collections::HashSet::new();
    let mut prev_layout: Option<SceneLayout> = None;
    let total_scenes = board.scenes.len();

    for (idx, scene) in board.scenes.iter_mut().enumerate() {
        // 1. Dedupe empty / duplicate scene IDs.
        let base_id = if scene.id.trim().is_empty() {
            format!("s{}", idx + 1)
        } else {
            scene.id.trim().to_string()
        };
        let mut unique_id = base_id.clone();
        let mut suffix = 2usize;
        while !seen_ids.insert(unique_id.clone()) {
            unique_id = format!("{base_id}_{suffix}");
            suffix += 1;
        }
        scene.id = unique_id;

        // 2. Auto-rotate consecutive duplicate layouts (keep Scene 0 title_hook / end_card kinetic_cta).
        let is_first = idx == 0;
        let is_end = scene.kind == SceneKind::EndCard || idx + 1 == total_scenes && scene.layout == Some(SceneLayout::KineticCta);
        if let Some(cur) = scene.layout
            && prev_layout == Some(cur)
            && !is_end
        {
            if is_first && !bp.banned_primitives.iter().any(|b| b == "title_hook") {
                scene.layout = Some(SceneLayout::TitleHook);
            } else if let Some(next) = candidate_layouts
                .iter()
                .copied()
                .find(|l| *l != cur && Some(*l) != prev_layout)
            {
                scene.layout = Some(next);
            }
        }
        prev_layout = scene.layout;
    }

    // 3. Proportionally clamp minor total-duration drift within ±25% of [bp.min_sec, bp.max_sec].
    let all_have_dur = !board.scenes.is_empty() && board.scenes.iter().all(|s| s.duration_sec.is_some());
    if all_have_dur {
        let total: f64 = board.scenes.iter().filter_map(|s| s.duration_sec).sum();
        if total > 0.0 {
            let target = if total < bp.min_sec && total >= bp.min_sec * 0.75 {
                Some(bp.min_sec)
            } else if total > bp.max_sec && total <= bp.max_sec * 1.25 {
                Some(bp.max_sec)
            } else {
                None
            };
            if let Some(t) = target {
                let scale = t / total;
                for scene in &mut board.scenes {
                    if let Some(d) = scene.duration_sec.as_mut() {
                        *d = ((*d * scale) * 10.0).round() / 10.0;
                    }
                }
            }
        }
    }
}

/// Validate a generated `Storyboard` against a `ModeBlueprint` before rendering.
/// Returns a list of actionable errors (empty when valid).
pub fn validate_storyboard_against_blueprint(
    board: &Storyboard,
    bp: &ModeBlueprint,
) -> Vec<String> {
    let mut errors = Vec::new();
    if board.scenes.is_empty() {
        errors.push("storyboard contains zero scenes".into());
        return errors;
    }

    // 1. Meta-prompt narration leak guard.
    errors.extend(check_meta_prompt_narration(board));
    for scene in &board.scenes {
        for (field, text) in [
            ("voiceover", scene.voiceover.as_deref().unwrap_or("")),
            ("caption", scene.caption.as_deref().unwrap_or("")),
        ] {
            let low = text.to_ascii_lowercase();
            for phrase in EXTRA_META_PROMPT_PHRASES {
                if low.contains(phrase) {
                    errors.push(format!(
                        "scene `{}` {field} leaks meta-prompt instruction `{phrase}`",
                        scene.id
                    ));
                }
            }
        }
    }

    // 2. Empty/duplicate scene IDs + banned primitives + consecutive duplicate layouts.
    let mut seen_ids = std::collections::HashSet::new();
    let mut prev_layout: Option<String> = None;
    let mut total_dur = 0.0_f64;
    let mut all_have_dur = true;
    for scene in &board.scenes {
        if scene.id.trim().is_empty() {
            errors.push("scene has empty id".into());
        } else if !seen_ids.insert(scene.id.as_str()) {
            errors.push(format!("duplicate scene id `{}`", scene.id));
        }
        if scene.headline.trim().is_empty() {
            errors.push(format!("scene `{}` has empty headline", scene.id));
        }
        if let Some(vt) = scene.visual_type {
            let vt_s = vt.as_str();
            if bp.banned_primitives.iter().any(|b| b == vt_s) {
                errors.push(format!(
                    "scene `{}` uses banned primitive `{vt_s}` for blueprint `{}`",
                    scene.id, bp.id
                ));
            }
        }
        if let Some(layout) = scene.layout {
            let l_s = layout.as_str().to_string();
            if bp.banned_primitives.iter().any(|b| b == &l_s) {
                errors.push(format!(
                    "scene `{}` uses banned layout `{l_s}` for blueprint `{}`",
                    scene.id, bp.id
                ));
            }
            if prev_layout.as_deref() == Some(l_s.as_str()) {
                errors.push(format!(
                    "scene `{}` repeats consecutive layout `{l_s}` (anti-duplicate guard)",
                    scene.id
                ));
            }
            prev_layout = Some(l_s);
        } else {
            prev_layout = None;
        }
        if let Some(d) = scene.duration_sec {
            total_dur += d;
        } else {
            all_have_dur = false;
        }
    }

    // 3. Duration range check — only reject grossly out-of-range plans (< 50% min or > 150% max).
    // Minor drifts are auto-scaled by `auto_repair_storyboard_for_blueprint`.
    if all_have_dur
        && total_dur > 0.0
        && (total_dur < bp.min_sec * 0.50 || total_dur > bp.max_sec * 1.50)
    {
        errors.push(format!(
            "total duration {total_dur:.1}s grossly outside `{}` range ({:.0}–{:.0}s)",
            bp.id, bp.min_sec, bp.max_sec
        ));
    }

    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::storyboard::{Scene, SceneKind, SceneLayout, VisualType};

    #[test]
    fn loads_all_seven_builtin_blueprints_and_respects_project_overrides() {
        let all = all_builtin_blueprints();
        assert_eq!(all.len(), 8);
        for id in [
            "x-launch",
            "reels-short",
            "landing-loop",
            "youtube-explainer",
            "technical",
            "documentary",
            "changelog",
            "concept",
        ] {
            let bp = load_blueprint(id, None).expect("builtin blueprint loads");
            assert_eq!(bp.id, id);
            assert!(bp.min_sec < bp.max_sec);
            assert!(!bp.slot_skeleton.is_empty());
        }
        // Alias compatibility
        assert_eq!(load_blueprint("marketing", None).unwrap().id, "x-launch");
        assert_eq!(
            load_blueprint("presenter", None).unwrap().id,
            "youtube-explainer"
        );
        // Reels HUD safe zones
        let reels = load_blueprint("reels-short", None).unwrap();
        assert!(reels.safe_zones.bottom_pct >= 22);
        assert!(reels.safe_zones.right_pct >= 15);
        // Landing loop muted
        let loop_bp = load_blueprint("landing-loop", None).unwrap();
        assert_eq!(loop_bp.audio_policy, AudioPolicy::MutedLoop);
        assert!(!loop_bp.caption_default);

        // Concept mode skips CLI capture when no project path is set.
        let concept = load_blueprint("concept", None).unwrap();
        assert_eq!(concept.style_default, "editorial-concept");
        assert!(mode_skips_cli_capture("concept", false));
        assert!(!mode_skips_cli_capture("concept", true));
        assert!(!mode_skips_cli_capture("technical", false));

        // User override precedence under .quel/video-modes/
        let tmp = std::env::temp_dir().join(format!("quel-bp-override-{}", uuid::Uuid::new_v4()));
        let ov_dir = tmp.join(".quel/video-modes");
        std::fs::create_dir_all(&ov_dir).unwrap();
        let mut custom = load_blueprint("changelog", None).unwrap();
        custom.max_sec = 42.0;
        std::fs::write(
            ov_dir.join("changelog.json"),
            serde_json::to_string_pretty(&custom).unwrap(),
        )
        .unwrap();
        let loaded = load_blueprint("changelog", Some(&tmp)).unwrap();
        assert_eq!(loaded.max_sec, 42.0);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn validator_rejects_banned_primitives_meta_leaks_and_duplicate_layouts() {
        let bp = load_blueprint("technical", None).unwrap();
        let scene = |id: &str, vt: VisualType, layout: SceneLayout, vo: &str, dur: f64| Scene {
            id: id.into(),
            kind: SceneKind::Beat,
            eyebrow: None,
            headline: "Test".into(),
            body: None,
            points: Vec::new(),
            annotations: Vec::new(),
            cta: None,
            under_development: false,
            status_badge: None,
            caption: None,
            voiceover: Some(vo.into()),
            voice_wav: None,
            media: None,
            visual_type: Some(vt),
            layout: Some(layout),
            shot_id: None,
            features: Vec::new(),
            metrics: Vec::new(),
            duration_sec: Some(dur),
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
        let board = Storyboard {
            project: None,
            title: "Bad".into(),
            archetype: "product_launch".into(),
            aspect_ratio: "16:9".into(),
            fps: 30,
            mode: Some(VideoMode::Technical),
            brand: None,
            target_url: None,
            palette: None,
            shots_dir: None,
            status_badge: None,
            tts: Default::default(),
            scenes: vec![
                scene("s1", VisualType::EditorialArt, SceneLayout::SplitFeature, "Use TerminalDriver to render a clip.", 25.0),
                scene("s2", VisualType::ProductDiagram, SceneLayout::SplitFeature, "Clean second scene.", 25.0),
            ],
        };
        let errs = validate_storyboard_against_blueprint(&board, &bp);
        assert!(errs.iter().any(|e| e.contains("banned primitive `editorial_art`")));
        assert!(errs.iter().any(|e| e.contains("meta-prompt")));
        assert!(errs.iter().any(|e| e.contains("repeats consecutive layout")));
    }

    #[test]
    fn auto_repair_rotates_layouts_dedupes_ids_and_clamps_minor_duration_drift() {
        let bp = load_blueprint("x-launch", None).unwrap(); // 30-60s
        let make_scene = |id: &str, layout: SceneLayout, dur: f64| Scene {
            id: id.into(),
            kind: SceneKind::Beat,
            eyebrow: None,
            headline: "Headline".into(),
            body: None,
            points: Vec::new(),
            annotations: Vec::new(),
            cta: None,
            under_development: false,
            status_badge: None,
            caption: None,
            voiceover: Some("Clean spoken narration line.".into()),
            voice_wav: None,
            media: None,
            visual_type: Some(VisualType::LiveTuiMockup),
            layout: Some(layout),
            shot_id: None,
            features: Vec::new(),
            metrics: Vec::new(),
            duration_sec: Some(dur),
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
        let mut board = Storyboard {
            project: None,
            title: "Launch".into(),
            archetype: "product_launch".into(),
            aspect_ratio: "16:9".into(),
            fps: 30,
            mode: Some(VideoMode::Marketing),
            brand: None,
            target_url: None,
            palette: None,
            shots_dir: None,
            status_badge: None,
            tts: Default::default(),
            scenes: vec![
                make_scene("s1", SceneLayout::SplitFeature, 14.0),
                make_scene("s1", SceneLayout::SplitFeature, 14.0), // duplicate id + duplicate layout
                make_scene("", SceneLayout::SplitFeature, 34.0),   // empty id + total 62.0s (+2s drift)
            ],
        };
        auto_repair_storyboard_for_blueprint(&mut board, &bp);
        assert_eq!(board.scenes[0].id, "s1");
        assert_eq!(board.scenes[1].id, "s1_2");
        assert_eq!(board.scenes[2].id, "s3");
        assert_ne!(board.scenes[0].layout, board.scenes[1].layout);
        assert_ne!(board.scenes[1].layout, board.scenes[2].layout);
        let repaired_total: f64 = board.scenes.iter().filter_map(|s| s.duration_sec).sum();
        assert!((repaired_total - bp.max_sec).abs() <= 0.5, "got {repaired_total}");
        assert!(validate_storyboard_against_blueprint(&board, &bp).is_empty());

        // Gross duration drift (> 150% max_sec) is still hard-rejected.
        board.scenes[2].duration_sec = Some(120.0);
        let gross_errs = validate_storyboard_against_blueprint(&board, &bp);
        assert!(gross_errs.iter().any(|e| e.contains("grossly outside")));
    }
}
