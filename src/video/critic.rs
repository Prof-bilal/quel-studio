use anyhow::{Context, Result};
use image::{Rgba, RgbaImage, imageops};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Hard cap on automatic per-scene layout heal retries.
pub const MAX_AUTO_HEAL_RETRIES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublishVerdict {
    Approved,
    ApprovedWithWarnings,
    HoldForReview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CriticSeverity {
    Blocker,
    Warn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CriticFixAction {
    ShrinkFont,
    WrapText,
    SwapLayout,
    HoldCapture,
    #[default]
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CriticIssue {
    pub scene_id: String,
    /// `"tier1"` or `"tier2"`
    pub source: String,
    pub severity: CriticSeverity,
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub bbox_px: Option<[f32; 4]>,
    #[serde(default)]
    pub bbox_pct: Option<[f32; 4]>,
    #[serde(default)]
    pub fix_action: CriticFixAction,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CriticReport {
    pub passed: bool,
    pub verdict: PublishVerdict,
    #[serde(default)]
    pub issues: Vec<CriticIssue>,
    #[serde(default)]
    pub overlay_paths: Vec<PathBuf>,
    #[serde(default)]
    pub contact_sheet_path: Option<PathBuf>,
    #[serde(default)]
    pub retries_used: usize,
}

impl CriticReport {
    pub fn from_issues(
        issues: Vec<CriticIssue>,
        overlay_paths: Vec<PathBuf>,
        contact_sheet_path: Option<PathBuf>,
        retries_used: usize,
    ) -> Self {
        let verdict = finalize_verdict(&issues);
        let passed = verdict != PublishVerdict::HoldForReview;
        Self {
            passed,
            verdict,
            issues,
            overlay_paths,
            contact_sheet_path,
            retries_used,
        }
    }

    /// Gate helper for unattended / cron / Buffer publishing hooks.
    pub fn is_safe_to_autopublish(&self) -> bool {
        self.passed && self.verdict != PublishVerdict::HoldForReview
    }

    pub fn save_json(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("failed writing critic report {}", path.display()))
    }
}

pub fn finalize_verdict(issues: &[CriticIssue]) -> PublishVerdict {
    if issues.iter().any(|i| i.severity == CriticSeverity::Blocker) {
        PublishVerdict::HoldForReview
    } else if issues.iter().any(|i| i.severity == CriticSeverity::Warn) {
        PublishVerdict::ApprovedWithWarnings
    } else {
        PublishVerdict::Approved
    }
}

/// CSS patch returned by the bounded auto-heal loop (max 2 retries per scene).
#[derive(Debug, Clone, PartialEq)]
pub struct SceneHealPatch {
    pub font_scale: f32,
    pub force_wrap: bool,
    pub swap_layout: bool,
}

pub fn compute_heal_patch(issue: &CriticIssue, attempt: usize) -> Option<SceneHealPatch> {
    if attempt >= MAX_AUTO_HEAL_RETRIES {
        return None;
    }
    let healable = matches!(
        issue.code.as_str(),
        "overflow" | "horizontal_overflow" | "vertical_clip" | "collision" | "text_overlap" | "safe_zone"
    ) || matches!(
        issue.fix_action,
        CriticFixAction::ShrinkFont | CriticFixAction::WrapText | CriticFixAction::SwapLayout
    );
    if !healable {
        return None;
    }
    let font_scale = if attempt == 0 { 0.88 } else { 0.78 };
    Some(SceneHealPatch {
        font_scale,
        force_wrap: true,
        swap_layout: attempt == 1 && issue.fix_action == CriticFixAction::SwapLayout,
    })
}

/// Scan captured terminal transcript text for unhandled runtime crashes, host
/// path leaks, and secret token prefixes.
pub fn scan_terminal_capture(text: &str, scene_id: &str, expect_error: bool) -> Vec<CriticIssue> {
    let mut issues = Vec::new();
    let crash_patterns = [
        "Error: ENOENT",
        "Traceback (most recent call last):",
        "panic:",
        "at async ",
        "Segmentation fault",
        "command not found",
    ];
    if !expect_error {
        for pat in crash_patterns {
            if text.contains(pat) {
                issues.push(CriticIssue {
                    scene_id: scene_id.to_string(),
                    source: "tier1".into(),
                    severity: CriticSeverity::Blocker,
                    code: "terminal_crash".into(),
                    message: format!("unhandled terminal crash detected: `{pat}`"),
                    bbox_px: None,
                    bbox_pct: None,
                    fix_action: CriticFixAction::HoldCapture,
                });
            }
        }
        if text.contains("thread '") && text.contains("' panicked") {
            issues.push(CriticIssue {
                scene_id: scene_id.to_string(),
                source: "tier1".into(),
                severity: CriticSeverity::Blocker,
                code: "terminal_crash".into(),
                message: "unhandled Rust panic detected in terminal capture".into(),
                bbox_px: None,
                bbox_pct: None,
                fix_action: CriticFixAction::HoldCapture,
            });
        }
    }

    if text.contains("/home/") || text.contains("/Users/") {
        issues.push(CriticIssue {
            scene_id: scene_id.to_string(),
            source: "tier1".into(),
            severity: CriticSeverity::Blocker,
            code: "host_path_leak".into(),
            message: "raw host home path leak detected (`/home/...` or `/Users/...`)".into(),
            bbox_px: None,
            bbox_pct: None,
            fix_action: CriticFixAction::HoldCapture,
        });
    }

    for prefix in ["sk-", "AKIA", "ghp_", "xoxb-"] {
        if text.contains(prefix) {
            issues.push(CriticIssue {
                scene_id: scene_id.to_string(),
                source: "tier1".into(),
                severity: CriticSeverity::Blocker,
                code: "secret_leak".into(),
                message: format!("potential secret prefix `{prefix}` detected in capture"),
                bbox_px: None,
                bbox_pct: None,
                fix_action: CriticFixAction::HoldCapture,
            });
        }
    }

    issues
}

/// Fraction of pixels in an RGBA buffer matching the top-left pixel within a small tolerance.
pub fn detect_near_blank_uniform_ratio(pixels_rgba: &[u8]) -> f32 {
    if pixels_rgba.len() < 4 {
        return 1.0;
    }
    let (r0, g0, b0) = (
        pixels_rgba[0] as i32,
        pixels_rgba[1] as i32,
        pixels_rgba[2] as i32,
    );
    let total = pixels_rgba.len() / 4;
    let mut uniform = 0usize;
    for px in pixels_rgba.chunks_exact(4) {
        let dr = (px[0] as i32 - r0).abs();
        let dg = (px[1] as i32 - g0).abs();
        let db = (px[2] as i32 - b0).abs();
        if dr <= 6 && dg <= 6 && db <= 6 {
            uniform += 1;
        }
    }
    uniform as f32 / total as f32
}

pub fn is_near_blank_frame(pixels_rgba: &[u8], threshold: f32) -> bool {
    detect_near_blank_uniform_ratio(pixels_rgba) > threshold
}

#[derive(Debug, Deserialize)]
struct VisionCriticEnvelope {
    #[serde(default)]
    issues: Vec<VisionIssueRaw>,
}

#[derive(Debug, Deserialize)]
struct VisionIssueRaw {
    scene_id: String,
    #[serde(default)]
    bbox_pct: Option<[f32; 4]>,
    #[serde(default)]
    severity: Option<String>,
    issue: String,
    #[serde(default)]
    fix_action: Option<String>,
}

/// Parse Tier 2 AI-Vision contact-sheet JSON response safely. Returns an empty
/// vec on malformed output instead of crashing a healthy render.
pub fn parse_tier2_critic_json(raw: &str, frame_w: u32, frame_h: u32) -> Vec<CriticIssue> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(str::trim)
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(trimmed);
    let Ok(env) = serde_json::from_str::<VisionCriticEnvelope>(stripped) else {
        return Vec::new();
    };
    env.issues
        .into_iter()
        .map(|it| {
            let severity = match it.severity.as_deref().unwrap_or("warn") {
                "blocker" => CriticSeverity::Blocker,
                _ => CriticSeverity::Warn,
            };
            let fix_action = match it.fix_action.as_deref().unwrap_or("none") {
                "shrink_font" => CriticFixAction::ShrinkFont,
                "wrap_text" => CriticFixAction::WrapText,
                "swap_layout" => CriticFixAction::SwapLayout,
                "hold_capture" => CriticFixAction::HoldCapture,
                _ => CriticFixAction::None,
            };
            let bbox_px = it.bbox_pct.map(|[x, y, w, h]| {
                [
                    (x / 100.0) * frame_w as f32,
                    (y / 100.0) * frame_h as f32,
                    (w / 100.0) * frame_w as f32,
                    (h / 100.0) * frame_h as f32,
                ]
            });
            CriticIssue {
                scene_id: it.scene_id,
                source: "tier2".into(),
                severity,
                code: "vision_critic".into(),
                message: it.issue,
                bbox_px,
                bbox_pct: it.bbox_pct,
                fix_action,
            }
        })
        .collect()
}

/// Stitch up to 9 scene keyframes into a single `3×3` contact sheet image.
pub fn stitch_contact_sheet(keyframes: &[(String, PathBuf)], out_path: &Path) -> Result<PathBuf> {
    let cell_w = 480u32;
    let cell_h = 270u32;
    let cols = 3u32;
    let rows = 3u32;
    let mut sheet = RgbaImage::from_pixel(cell_w * cols, cell_h * rows, Rgba([10, 11, 14, 255]));
    for (idx, (_scene_id, path)) in keyframes.iter().take(9).enumerate() {
        if let Ok(img) = image::open(path) {
            let resized = imageops::resize(
                &img.to_rgba8(),
                cell_w,
                cell_h,
                imageops::FilterType::Triangle,
            );
            let x = (idx as u32 % cols) * cell_w;
            let y = (idx as u32 / cols) * cell_h;
            imageops::overlay(&mut sheet, &resized, x as i64, y as i64);
        }
    }
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    sheet
        .save(out_path)
        .with_context(|| format!("failed saving contact sheet {}", out_path.display()))?;
    Ok(out_path.to_path_buf())
}

/// Draw bright red (`#FF2D2D`, `3px`) highlight rectangles for every issue with
/// a bounding box onto `src_png` and save to `out_path`.
pub fn draw_red_box_overlay(
    src_png: &Path,
    issues: &[CriticIssue],
    out_path: &Path,
) -> Result<PathBuf> {
    let mut img = image::open(src_png)
        .with_context(|| format!("failed reading screenshot {}", src_png.display()))?
        .to_rgba8();
    let (w, h) = (img.width() as i32, img.height() as i32);
    let red = Rgba([255, 45, 45, 255]);
    for issue in issues {
        let Some([bx, by, bw, bh]) = issue.bbox_px else {
            continue;
        };
        let x0 = (bx.round() as i32).clamp(0, w.saturating_sub(1));
        let y0 = (by.round() as i32).clamp(0, h.saturating_sub(1));
        let x1 = ((bx + bw).round() as i32).clamp(x0 + 1, w.saturating_sub(1));
        let y1 = ((by + bh).round() as i32).clamp(y0 + 1, h.saturating_sub(1));
        for t in 0..3i32 {
            for x in x0..=x1 {
                if y0 + t < h {
                    img.put_pixel(x as u32, (y0 + t) as u32, red);
                }
                if y1 - t >= 0 {
                    img.put_pixel(x as u32, (y1 - t) as u32, red);
                }
            }
            for y in y0..=y1 {
                if x0 + t < w {
                    img.put_pixel((x0 + t) as u32, y as u32, red);
                }
                if x1 - t >= 0 {
                    img.put_pixel((x1 - t) as u32, y as u32, red);
                }
            }
        }
    }
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    img.save(out_path)
        .with_context(|| format!("failed saving overlay {}", out_path.display()))?;
    Ok(out_path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_crash_and_pii_scanner_blocks_leaks_and_honors_expect_error() {
        let raw = "Error: ENOENT: no such file /home/abullah/secret.txt\npanic: boom\nsktoken=sk-12345";
        let blocked = scan_terminal_capture(raw, "s2", false);
        assert!(blocked.iter().any(|i| i.code == "terminal_crash"));
        assert!(blocked.iter().any(|i| i.code == "host_path_leak"));
        assert!(blocked.iter().any(|i| i.code == "secret_leak"));

        let allowed_err = scan_terminal_capture("Error: ENOENT: demo", "s2", true);
        assert!(!allowed_err.iter().any(|i| i.code == "terminal_crash"));
    }

    #[test]
    fn tier2_json_parser_handles_valid_empty_and_malformed() {
        let valid = r#"```json
        {"issues":[{"scene_id":"S4","bbox_pct":[10,20,30,15],"severity":"blocker","issue":"clipped heading","fix_action":"shrink_font"}]}
        ```"#;
        let parsed = parse_tier2_critic_json(valid, 1920, 1080);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].scene_id, "S4");
        assert_eq!(parsed[0].severity, CriticSeverity::Blocker);
        assert_eq!(parsed[0].fix_action, CriticFixAction::ShrinkFont);
        assert_eq!(parsed[0].bbox_px, Some([192.0, 216.0, 576.0, 162.0]));

        assert!(parse_tier2_critic_json(r#"{"issues":[]}"#, 1920, 1080).is_empty());
        assert!(parse_tier2_critic_json("not valid json at all", 1920, 1080).is_empty());
    }

    #[test]
    fn auto_heal_cap_and_publish_gate_hold_persistent_blockers() {
        let issue = CriticIssue {
            scene_id: "s1".into(),
            source: "tier1".into(),
            severity: CriticSeverity::Blocker,
            code: "horizontal_overflow".into(),
            message: "discover_capabilities overflows".into(),
            bbox_px: Some([10.0, 10.0, 80.0, 24.0]),
            bbox_pct: None,
            fix_action: CriticFixAction::WrapText,
        };
        assert_eq!(compute_heal_patch(&issue, 0).unwrap().font_scale, 0.88);
        assert_eq!(compute_heal_patch(&issue, 1).unwrap().font_scale, 0.78);
        assert!(compute_heal_patch(&issue, 2).is_none());

        let report = CriticReport::from_issues(vec![issue.clone()], vec![], None, 2);
        assert_eq!(report.verdict, PublishVerdict::HoldForReview);
        assert!(!report.is_safe_to_autopublish());

        let tmp = std::env::temp_dir().join(format!("quel-critic-{}.json", uuid::Uuid::new_v4()));
        report.save_json(&tmp).unwrap();
        let reloaded: CriticReport =
            serde_json::from_str(&std::fs::read_to_string(&tmp).unwrap()).unwrap();
        assert!(!reloaded.is_safe_to_autopublish());
        let _ = std::fs::remove_file(&tmp);

        // Verify red-box overlay writes non-zero PNG bytes.
        let src = std::env::temp_dir().join(format!("quel-src-{}.png", uuid::Uuid::new_v4()));
        let out = std::env::temp_dir().join(format!("quel-ov-{}.png", uuid::Uuid::new_v4()));
        RgbaImage::from_pixel(120, 80, Rgba([20, 20, 24, 255]))
            .save(&src)
            .unwrap();
        draw_red_box_overlay(&src, &[issue], &out).unwrap();
        assert!(std::fs::metadata(&out).unwrap().len() > 0);
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn near_blank_detector_flags_uniform_buffers() {
        let blank = vec![10u8; 4 * 100];
        assert!(is_near_blank_frame(&blank, 0.95));
        let mut varied = blank.clone();
        for (i, px) in varied.chunks_exact_mut(4).enumerate() {
            px[0] = (i as u8).wrapping_mul(17);
        }
        assert!(!is_near_blank_frame(&varied, 0.95));
    }
}
