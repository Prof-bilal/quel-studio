use crate::video::archetypes::{ArchetypeSpec, AspectLayout};
use crate::video::frame::{FrameBuild, Timeline};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LintFailure {
    pub check: String,
    #[serde(default)]
    pub time: f64,
    pub message: String,
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default)]
    pub beat: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LintReport {
    pub passed: bool,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub total_duration: f64,
    #[serde(default)]
    pub samples_checked: u32,
    #[serde(default)]
    pub checks_run: Vec<String>,
    #[serde(default)]
    pub first_frame: Option<serde_json::Value>,
    #[serde(default)]
    pub failures: Vec<LintFailure>,
}

pub const CHECK_NAMES: &[&str] = &[
    "three_zone_grid",
    "overlap",
    "caption_lane",
    "overflow",
    "clipped_text",
    "font_size",
    "blank_first_frame",
    "end_card_hold",
    "caption_present",
];

fn intersect(a: &crate::video::frame::FrameBox, b: &crate::video::frame::FrameBox) -> (f32, f32) {
    let ix = a.x2.min(b.x2) - a.x1.max(b.x1);
    let iy = a.y2.min(b.y2) - a.y1.max(b.y1);
    (ix, iy)
}

/// Pure-Rust pre-render QA (`check_frames`): inspects the exact frame geometry
/// before any PNG is written. It fails the render on:
/// (a) overlapping text/card boxes,
/// (b) stage/header elements colliding with the reserved caption lane (82–96%),
/// (c) viewport overflow or clipped text,
/// (d) font sizes below 24px body / 28px caption at 1080p,
/// (e) blank first frame or an end card held less than 2.0s,
/// plus the strict 3-zone grid and non-empty captions.
pub fn check_frames(
    frames: &[FrameBuild],
    timeline: &Timeline,
    layout: &AspectLayout,
    archetype: &ArchetypeSpec,
) -> LintReport {
    let w = layout.width as f32;
    let h = layout.height as f32;
    let scale = w.min(h) / 1080.0;
    let header_bottom = h * archetype.layout.header_pct[1] as f32 / 100.0;
    let stage_top = h * archetype.layout.stage_pct[0] as f32 / 100.0;
    let stage_bottom = h * archetype.layout.stage_pct[1] as f32 / 100.0;
    let lane_top = h * archetype.layout.caption_lane_pct[0] as f32 / 100.0;
    let lane_bottom = h * archetype.layout.caption_lane_pct[1] as f32 / 100.0;
    let tol = 2.0;

    let mut failures: Vec<LintFailure> = Vec::new();
    for (frame_idx, frame) in frames.iter().enumerate() {
        let beat = timeline.beats.get(frame_idx);
        let (t, scene_id, beat_idx) = beat
            .map(|b| {
                (
                    (b.start + b.end) / 2.0,
                    timeline.scenes.get(b.scene_index).map(|s| s.id.clone()),
                    Some(b.beat_index),
                )
            })
            .unwrap_or((0.0, None, Some(frame_idx)));
        let push = |f: &mut Vec<LintFailure>, check: &str, msg: String| {
            f.push(LintFailure {
                check: check.to_string(),
                time: t,
                message: msg,
                scene: scene_id.clone(),
                beat: beat_idx,
            });
        };

        // Strict 3-zone grid: header 0–18%, stage 18–80%, caption lane 82–96%.
        let expected = [
            ("header", archetype.layout.header_pct, 0.0_f32, 0.18_f32),
            ("stage", archetype.layout.stage_pct, 0.18_f32, 0.80_f32),
            ("caption", archetype.layout.caption_lane_pct, 0.82_f32, 0.96_f32),
        ];
        for (name, pct, exp_top, exp_bottom) in expected {
            if (pct[0] as f32 / 100.0 - exp_top).abs() > 1e-6
                || (pct[1] as f32 / 100.0 - exp_bottom).abs() > 1e-6
            {
                push(
                    &mut failures,
                    "three_zone_grid",
                    format!("{name} zone tokens must be {:.0}%–{:.0}%", exp_top * 100.0, exp_bottom * 100.0),
                );
            }
        }
        for b in &frame.boxes {
            if b.role == "header" {
                if b.y1 < -tol || b.y2 > header_bottom + tol {
                    push(
                        &mut failures,
                        "three_zone_grid",
                        format!("header box leaves 0–18% zone (y1={:.1}, y2={:.1})", b.y1, b.y2),
                    );
                }
            } else if b.role == "caption" {
                if b.y1 < lane_top - tol || b.y2 > lane_bottom + tol {
                    push(
                        &mut failures,
                        "caption_lane",
                        format!(
                            "caption pill leaves the 82%–96% lane (y1={:.1}, y2={:.1})",
                            b.y1, b.y2
                        ),
                    );
                }
            } else if b.y1 < stage_top - tol || b.y2 > stage_bottom + tol {
                push(
                    &mut failures,
                    "three_zone_grid",
                    format!(
                        "{} box leaves the 18%–80% stage (y1={:.1}, y2={:.1})",
                        b.role, b.y1, b.y2
                    ),
                );
            }
        }

        // (a) overlapping visible text/card/media boxes.
        for i in 0..frame.boxes.len() {
            for j in (i + 1)..frame.boxes.len() {
                let a = &frame.boxes[i];
                let b = &frame.boxes[j];
                let (ix, iy) = intersect(a, b);
                if ix > 2.0 && iy > 2.0 {
                    let min_area = ((a.x2 - a.x1) * (a.y2 - a.y1)).min((b.x2 - b.x1) * (b.y2 - b.y1));
                    if ix * iy > (16.0_f32).max(min_area * 0.01) {
                        push(
                            &mut failures,
                            "overlap",
                            format!(
                                "{} box overlaps {} box by {:.0}x{:.0}px",
                                a.role, b.role, ix, iy
                            ),
                        );
                    }
                }
            }
        }

        // (b) caption lane collisions (only caption pill may occupy 82–96%).
        for b in &frame.boxes {
            if b.role == "caption" {
                continue;
            }
            let hits_lane = b.y2 > lane_top + 0.5 && b.y1 < lane_bottom - 0.5;
            if hits_lane {
                push(
                    &mut failures,
                    "caption_lane",
                    format!("{} box collides with the reserved caption lane (82%–96%)", b.role),
                );
            }
        }

        // (c) viewport overflow and clipped text.
        for b in &frame.boxes {
            if b.x1 < -0.5 || b.y1 < -0.5 || b.x2 > w + 0.5 || b.y2 > h + 0.5 {
                push(
                    &mut failures,
                    "overflow",
                    format!(
                        "{} box extends outside the viewport ({:.0},{:.0}..{:.0},{:.0})",
                        b.role, b.x1, b.y1, b.x2, b.y2
                    ),
                );
            }
        }
        for msg in &frame.clipped {
            push(&mut failures, "clipped_text", msg.clone());
        }

        // (d) readable minimums: 24px body / 28px caption at 1080p.
        for meta in &frame.texts {
            let min = (if meta.role == "caption" { 28.0 } else { 24.0 }) * scale;
            if meta.font_px + 0.01 < min {
                push(
                    &mut failures,
                    "font_size",
                    format!(
                        "{} text font-size {:.1}px is below {:.1}px minimum",
                        meta.role, meta.font_px, min
                    ),
                );
            }
        }

        // Caption must be present for every beat.
        let caption_box = frame.boxes.iter().find(|b| b.role == "caption");
        let caption_ok = caption_box.is_some() && !frame.clipped.iter().any(|c| c.contains("caption"));
        if !caption_ok {
            push(
                &mut failures,
                "caption_present",
                "caption pill is missing or empty".into(),
            );
        }
    }

    // (e) blank first frame.
    let first_ok = frames
        .first()
        .map(|f| f.has_content && f.has_media || f.boxes.iter().any(|b| b.role != "caption" && b.role != "header"))
        .unwrap_or(false);
    if !first_ok {
        failures.push(LintFailure {
            check: "blank_first_frame".into(),
            time: 0.0,
            message: "first frame has no visible text or media".into(),
            scene: timeline.scenes.first().map(|s| s.id.clone()),
            beat: Some(0),
        });
    }

    // (e) end card hold >= 2.0s (and >= archetype end-card minimum).
    let end_card_scene = timeline.scenes.iter().rev().find(|s| s.kind == "end_card");
    if let Some(end_scene) = end_card_scene {
        let hold = (timeline.total_duration - end_scene.start).max(0.0);
        let min_hold = archetype.motion.end_card_min_sec.max(2.0);
        if hold + 1e-6 < min_hold {
            failures.push(LintFailure {
                check: "end_card_hold".into(),
                time: end_scene.start,
                message: format!("end card held {hold:.2}s (< {min_hold:.2}s minimum)"),
                scene: Some(end_scene.id.clone()),
                beat: None,
            });
        }
        if (timeline.total_duration - end_scene.end).abs() > 1e-3 {
            failures.push(LintFailure {
                check: "end_card_hold".into(),
                time: timeline.total_duration,
                message: "timeline does not end on the end card scene".into(),
                scene: Some(end_scene.id.clone()),
                beat: None,
            });
        }
    } else {
        failures.push(LintFailure {
            check: "end_card_hold".into(),
            time: timeline.total_duration,
            message: "timeline has no end_card scene".into(),
            scene: None,
            beat: None,
        });
    }

    let first_frame = frames.first().map(|f| {
        serde_json::json!({
            "boxes": f.boxes.len(),
            "has_media": f.has_media,
            "has_content": f.has_content,
        })
    });

    LintReport {
        passed: failures.is_empty(),
        width: layout.width,
        height: layout.height,
        total_duration: timeline.total_duration,
        samples_checked: frames.len() as u32,
        checks_run: CHECK_NAMES.iter().map(|s| s.to_string()).collect(),
        first_frame,
        failures,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::archetypes;
    use crate::video::frame::{FrameBuild, FrameBox, TextMeta, TimelineBeat, TimelineScene};

    fn sample_frame() -> FrameBuild {
        FrameBuild {
            svg: "<svg/>".into(),
            boxes: vec![
                FrameBox {
                    role: "header".into(),
                    x1: 96.0,
                    y1: 40.0,
                    x2: 400.0,
                    y2: 70.0,
                },
                FrameBox {
                    role: "headline".into(),
                    x1: 96.0,
                    y1: 300.0,
                    x2: 800.0,
                    y2: 420.0,
                },
                FrameBox {
                    role: "caption".into(),
                    x1: 500.0,
                    y1: 900.0,
                    x2: 1420.0,
                    y2: 1020.0,
                },
            ],
            texts: vec![
                TextMeta {
                    role: "headline".into(),
                    font_px: 70.0,
                },
                TextMeta {
                    role: "caption".into(),
                    font_px: 40.0,
                },
            ],
            clipped: vec![],
            has_media: false,
            has_content: true,
        }
    }

    fn sample_timeline(end_hold: f64) -> Timeline {
        Timeline {
            width: 1920,
            height: 1080,
            fps: 30,
            total_duration: 4.0 + end_hold,
            archetype: "product_launch".into(),
            scenes: vec![
                TimelineScene {
                    id: "s1".into(),
                    kind: "beat".into(),
                    start: 0.0,
                    end: 4.0,
                    media_is_video: false,
                },
                TimelineScene {
                    id: "s2".into(),
                    kind: "end_card".into(),
                    start: 4.0,
                    end: 4.0 + end_hold,
                    media_is_video: false,
                },
            ],
            beats: vec![TimelineBeat {
                scene_index: 0,
                beat_index: 0,
                start: 0.0,
                end: 4.0,
                caption_lines: vec!["Hello".into()],
            }],
        }
    }

    #[test]
    fn linter_passes_clean_frame_and_fails_known_defects() {
        let spec = archetypes::load("product_launch").unwrap();
        let layout = spec.aspect("16:9").unwrap();
        let timeline = sample_timeline(3.0);
        let frame = sample_frame();
        let report = check_frames(&[frame.clone()], &timeline, layout, &spec);
        assert!(report.passed, "{:?}", report.failures);

        let mut bad = frame.clone();
        bad.boxes[1].x1 = 50.0; // overlaps header horizontally? add another overlapping text
        bad.boxes.push(FrameBox {
            role: "body".into(),
            x1: 100.0,
            y1: 310.0,
            x2: 500.0,
            y2: 400.0,
        });
        bad.boxes.push(FrameBox {
            role: "body".into(),
            x1: 100.0,
            y1: 940.0,
            x2: 600.0,
            y2: 1000.0,
        });
        bad.texts.push(TextMeta {
            role: "body".into(),
            font_px: 10.0,
        });
        bad.clipped.push("body text truncated".into());
        let short_tl = sample_timeline(1.0);
        let report = check_frames(&[bad], &short_tl, layout, &spec);
        assert!(!report.passed);
        let checks: std::collections::HashSet<&str> =
            report.failures.iter().map(|f| f.check.as_str()).collect();
        assert!(checks.contains("overlap"));
        assert!(checks.contains("caption_lane"));
        assert!(checks.contains("font_size"));
        assert!(checks.contains("clipped_text"));
        assert!(checks.contains("end_card_hold"));

        let mut blank = frame;
        blank.has_content = false;
        blank.boxes.clear();
        let report = check_frames(&[blank], &timeline, layout, &spec);
        assert!(report.failures.iter().any(|f| f.check == "blank_first_frame"));
    }
}
