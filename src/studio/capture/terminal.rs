use crate::studio::capture::{
    AbortFlag, CaptureApproval, CaptureDriver, CapturePlan, CaptureTargetType, FocusRect,
    ShotEntry, ShotManifest, ShotMediaKind, probe_duration_s, require_approval, run_cancelable,
};
use crate::studio::render_svg_to_png_file;
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const PTY_DRIVER_PY: &str = include_str!("../../../assets/studio/capture/pty_driver.py");

#[derive(Debug, Deserialize)]
struct TerminalSnapshot {
    t: f64,
    text: String,
}

#[derive(Debug, Deserialize)]
struct TerminalResult {
    duration_s: f64,
    #[serde(default)]
    exit_code: i32,
    snapshots: Vec<TerminalSnapshot>,
}

/// Text cue matched strictly against the visible terminal viewport (scrollback == 0).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TerminalCue {
    pub id: String,
    pub pattern: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_cue_pad_rows")]
    pub pad_rows: usize,
    #[serde(default = "default_cue_hold_sec")]
    pub hold_sec: f64,
}

fn default_cue_pad_rows() -> usize {
    1
}

fn default_cue_hold_sec() -> f64 {
    2.0
}

/// Match `cues` strictly against the visible viewport rows (never scrolled-off history)
/// and emit normalized `[0.0..=1.0]` `FocusRect`s covering the matched row ± `pad_rows`.
pub fn match_visible_terminal_cues(
    visible_rows: &[String],
    cues: &[TerminalCue],
    at_sec: f64,
) -> Vec<FocusRect> {
    let total_rows = visible_rows.len();
    if total_rows == 0 || cues.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for cue in cues {
        let needle = cue.pattern.trim();
        if needle.is_empty() {
            continue;
        }
        if let Some(row_idx) = visible_rows.iter().position(|row| row.contains(needle)) {
            let start = row_idx.saturating_sub(cue.pad_rows);
            let end = (row_idx + cue.pad_rows + 1).min(total_rows);
            let y = start as f32 / total_rows as f32;
            let h = ((end - start) as f32 / total_rows as f32).clamp(0.05, 1.0 - y);
            let label = if cue.label.trim().is_empty() {
                cue.id.clone()
            } else {
                cue.label.clone()
            };
            hits.push(FocusRect {
                t: at_sec,
                x: 0.0,
                y,
                w: 1.0,
                h,
                label,
            });
        }
    }
    hits
}

/// Controlled-PTY TerminalDriver. Launches the target CLI/TUI in a real PTY,
/// drives scripted keystrokes with a realistic typing cadence, and renders
/// crisp 1080p frames from the captured terminal state (no blurry desktop
/// capture, no external `vhs`/`xterm.js` requirement).
pub struct TerminalDriver {
    pub python_bin: String,
    pub fps: u32,
}

impl TerminalDriver {
    pub fn new() -> Self {
        Self {
            python_bin: "python3".to_string(),
            fps: 30,
        }
    }
}

impl Default for TerminalDriver {
    fn default() -> Self {
        Self::new()
    }
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn normalize_terminal_lines(text: &str, max_cols: usize, max_rows: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        let expanded = raw.replace('\t', "    ");
        let mut current = String::new();
        let mut count = 0usize;
        for ch in expanded.chars() {
            if count >= max_cols {
                lines.push(std::mem::take(&mut current));
                count = 0;
            }
            current.push(ch);
            count += 1;
        }
        lines.push(current);
    }
    // Drop trailing empty lines, then keep the last screenful.
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.len() > max_rows {
        lines = lines.split_off(lines.len() - max_rows);
    }
    lines
}

fn terminal_frame_svg(text: &str, title: &str, progress: f32) -> String {
    let w = 1920u32;
    let h = 1080u32;
    let lines = normalize_terminal_lines(text, 104, 26);
    let mut svg = String::new();
    svg.push_str(&format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"##
    ));
    svg.push_str(
        r##"<defs>
        <radialGradient id="bg" cx="50%" cy="30%" r="80%">
          <stop offset="0%" stop-color="#151a23"/>
          <stop offset="100%" stop-color="#07090d"/>
        </radialGradient>
        <linearGradient id="glow" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#F59E0B" stop-opacity="0.20"/>
          <stop offset="100%" stop-color="#38BDF8" stop-opacity="0.0"/>
        </linearGradient>
      </defs>"##,
    );
    svg.push_str(&format!(
        r##"<rect width="{w}" height="{h}" fill="url(#bg)"/><rect width="{w}" height="{h}" fill="url(#glow)"/>"##
    ));
    // Window chrome
    svg.push_str(r##"<rect x="80" y="64" width="1760" height="952" rx="26" fill="#0b0e14" stroke="#2a3240" stroke-width="2"/>"##);
    svg.push_str(r##"<rect x="80" y="64" width="1760" height="64" rx="26" fill="#111621"/>"##);
    svg.push_str(r##"<rect x="80" y="102" width="1760" height="26" fill="#111621"/>"##);
    for (i, color) in ["#ff5f57", "#febc2e", "#28c840"].iter().enumerate() {
        svg.push_str(&format!(
            r##"<circle cx="{}" cy="96" r="10" fill="{color}"/>"##,
            124 + i * 34
        ));
    }
    svg.push_str(&format!(
        r##"<text x="960" y="102" text-anchor="middle" font-family="Inter, DejaVu Sans, sans-serif" font-size="24" font-weight="600" fill="#94a3b8">{}</text>"##,
        xml_escape(title)
    ));
    // Terminal text
    let mut y = 178.0_f32;
    for (idx, line) in lines.iter().enumerate() {
        let fill = if line.starts_with("$ ") || line.starts_with("❯ ") {
            "#fbbf24"
        } else if idx == lines.len().saturating_sub(1) && !line.is_empty() {
            "#f8fafc"
        } else {
            "#cbd5e1"
        };
        svg.push_str(&format!(
            r##"<text x="132" y="{y:.1}" font-family="JetBrains Mono, DejaVu Sans Mono, monospace" font-size="25" fill="{fill}" xml:space="preserve">{}</text>"##,
            xml_escape(line)
        ));
        y += 30.0;
    }
    // Blinking-style cursor at end of last line
    if let Some(last) = lines.last() {
        let cursor_x = 132.0 + last.chars().count() as f32 * 15.0;
        let cursor_y = y - 35.0;
        svg.push_str(&format!(
            r##"<rect x="{cursor_x:.1}" y="{:.1}" width="12" height="24" rx="3" fill="#F59E0B" opacity="0.9"/>"##,
            cursor_y - 20.0
        ));
    }
    // Progress bar at bottom of window
    let bar_w = 1600.0;
    svg.push_str(&format!(
        r##"<rect x="160" y="956" width="{bar_w}" height="6" rx="3" fill="#1e293b"/><rect x="160" y="956" width="{:.1}" height="6" rx="3" fill="#F59E0B"/>"##,
        (bar_w * progress.clamp(0.02, 1.0))
    ));
    svg.push_str("</svg>");
    svg
}

fn sanitize_terminal_title(command: &str, cwd: Option<&str>) -> String {
    let bin = std::path::Path::new(command.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("terminal");
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
    let sanitize_dir = |raw: &str| -> String {
        let trimmed = raw.trim();
        if let Some(ref h) = home
            && let Some(rest) = trimmed.strip_prefix(h.as_str())
        {
            if rest.is_empty() {
                return "~".to_string();
            }
            return format!("~{rest}");
        }
        // Strip arbitrary /home/<user>/ prefix even if HOME differs.
        if let Some(rest) = trimmed.strip_prefix("/home/")
            && let Some((_user, after)) = rest.split_once('/')
        {
            return format!("~/{after}");
        }
        trimmed.to_string()
    };
    if let Some(dir) = cwd.filter(|d| !d.trim().is_empty()) {
        format!("{bin} — {}", sanitize_dir(dir))
    } else if bin.eq_ignore_ascii_case("quel") {
        "quel — ~/workspace/quel".to_string()
    } else {
        format!("{bin} — Quel Terminal Capture")
    }
}

#[async_trait]
impl CaptureDriver for TerminalDriver {
    fn target_type(&self) -> CaptureTargetType {
        CaptureTargetType::Terminal
    }

    fn preflight(&self) -> Vec<String> {
        let mut missing = Vec::new();
        if crate::runtime::find_in_path(&self.python_bin).is_none() {
            missing.push(format!(
                "{} (required for controlled PTY TerminalDriver)",
                self.python_bin
            ));
        }
        if crate::runtime::find_in_path("ffmpeg").is_none() {
            missing.push("ffmpeg (required to encode the terminal clip)".to_string());
        }
        missing
    }

    async fn capture(
        &self,
        plan: &CapturePlan,
        approval: &CaptureApproval,
        abort: &AbortFlag,
    ) -> Result<Vec<ShotEntry>> {
        require_approval(plan, approval)?;
        if plan.app_command.is_empty() {
            bail!("terminal capture plan needs `app_command` (argv array)");
        }
        if abort.is_triggered() {
            bail!("Capture aborted by kill switch before launching the terminal.");
        }
        let shots_dir = absolute_dir(&plan.shots_dir)?;
        let work_dir = shots_dir.join(".capture-work").join(&plan.id);
        std::fs::create_dir_all(&work_dir)?;
        let script_path = work_dir.join("pty_driver.py");
        std::fs::write(&script_path, PTY_DRIVER_PY)?;

        // Resolve relative `app_command[0]` (e.g. `target/debug/quel`) against ancestor
        // project directories since `pty_driver.py` runs with `cwd = shots_dir`.
        let mut resolved_command = plan.app_command.clone();
        if let Some(bin) = resolved_command.first_mut() {
            let bin_path = Path::new(bin.as_str());
            if !bin_path.is_absolute() {
                let mut found: Option<PathBuf> = None;
                let mut cursor = Some(shots_dir.as_path());
                for _ in 0..6 {
                    let Some(dir) = cursor else { break };
                    let cand = dir.join(bin_path);
                    if cand.is_file() {
                        found = Some(cand);
                        break;
                    }
                    if bin == "quel" {
                        for rel in ["target/release/quel", "target/debug/quel"] {
                            let c2 = dir.join(rel);
                            if c2.is_file() {
                                found = Some(c2);
                                break;
                            }
                        }
                        if found.is_some() {
                            break;
                        }
                    }
                    cursor = dir.parent();
                }
                if let Some(abs) = found {
                    *bin = abs.display().to_string();
                }
            }
        }

        let mut pty_plan = serde_json::json!({
            "app_command": resolved_command,
            "steps": plan.steps,
            "min_duration_s": plan.min_duration_s.unwrap_or(3.5),
            "terminal_cols": plan.terminal_cols,
            "terminal_rows": plan.terminal_rows,
        });
        // Allow terminal geometry overrides via plan.output_path? Keep defaults.
        if let Some(min) = plan.min_duration_s {
            pty_plan["min_duration_s"] = serde_json::json!(min);
        }
        let plan_path = work_dir.join("pty_plan.json");
        std::fs::write(&plan_path, serde_json::to_string_pretty(&pty_plan)?)?;
        let result_path = work_dir.join("pty_result.json");
        let log_path = work_dir.join("pty_driver.log");

        let args = vec![
            script_path.display().to_string(),
            plan_path.display().to_string(),
            result_path.display().to_string(),
        ];
        let out = run_cancelable(
            &self.python_bin,
            &args,
            &[],
            Some(&shots_dir),
            &log_path,
            abort,
        )
        .await?;
        if !out.success {
            bail!(
                "TerminalDriver PTY run failed (exit {:?}):\n{}",
                out.code,
                out.log
            );
        }
        let raw = std::fs::read_to_string(&result_path)
            .with_context(|| format!("PTY driver did not write {}", result_path.display()))?;
        let result: TerminalResult = serde_json::from_str(&raw)
            .with_context(|| format!("invalid terminal capture JSON {}", result_path.display()))?;
        let min_duration = plan.min_duration_s.unwrap_or(3.5);
        let duration = result
            .duration_s
            .max(min_duration)
            .max(0.8)
            .min(60.0);
        let fps = self.fps.max(10);
        let total_frames = ((duration * fps as f64).ceil() as usize).max(2);

        let frames_dir = work_dir.join("frames");
        let _ = std::fs::remove_dir_all(&frames_dir);
        std::fs::create_dir_all(&frames_dir)?;

        let title = plan
            .steps
            .first()
            .and_then(|s| s.label.clone())
            .filter(|s| !s.trim().is_empty())
            .map(|s| {
                if s.contains("/home/") || s.contains("/target/") {
                    sanitize_terminal_title(
                        plan.app_command.first().map(String::as_str).unwrap_or("terminal"),
                        None,
                    )
                } else {
                    s
                }
            })
            .unwrap_or_else(|| {
                sanitize_terminal_title(
                    plan.app_command.first().map(String::as_str).unwrap_or("terminal"),
                    None,
                )
            });

        let mut snapshots = result.snapshots;
        snapshots.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));
        if snapshots.is_empty() {
            snapshots.push(TerminalSnapshot {
                t: 0.0,
                text: String::new(),
            });
        }

        // Render each unique terminal state once and reuse the PNG for every
        // frame that holds that state. Long holds/static screens stay instant
        // and the SVG rasterizer is not called 30x/second for unchanged text.
        let states_dir = work_dir.join("states");
        let _ = std::fs::remove_dir_all(&states_dir);
        std::fs::create_dir_all(&states_dir)?;
        let mut state_cache: std::collections::HashMap<String, std::path::PathBuf> =
            std::collections::HashMap::new();
        for frame_idx in 0..total_frames {
            if abort.is_triggered() {
                bail!("Capture aborted by kill switch while rendering terminal frames.");
            }
            let t = frame_idx as f64 / fps as f64;
            let snap_idx = snapshots
                .iter()
                .rposition(|s| s.t <= t + 1e-6)
                .unwrap_or(0);
            let snap = &snapshots[snap_idx];
            let png = frames_dir.join(format!("frame-{:05}.png", frame_idx + 1));
            if let Some(cached) = state_cache.get(&snap.text) {
                std::fs::copy(cached, &png)?;
                continue;
            }
            let svg = terminal_frame_svg(
                &snap.text,
                &title,
                (snap_idx as f32 + 1.0) / snapshots.len().max(1) as f32,
            );
            let state_png = states_dir.join(format!("state-{:04}.png", state_cache.len() + 1));
            render_svg_to_png_file(&svg, &state_png)?;
            std::fs::copy(&state_png, &png)?;
            state_cache.insert(snap.text.clone(), state_png);
        }
        // Keyframe = middle frame.
        let key_src = frames_dir.join(format!("frame-{:05}.png", (total_frames / 2).max(1)));
        let key_name = format!("{}-key.png", plan.id);
        let key_dst = shots_dir.join(&key_name);
        std::fs::copy(&key_src, &key_dst)?;

        let clip_name = format!("{}.mp4", plan.id);
        let clip_path = shots_dir.join(&clip_name);
        let encode_log = work_dir.join("encode.log");
        let encode_args = vec![
            "-y".to_string(),
            "-hide_banner".to_string(),
            "-loglevel".to_string(),
            "error".to_string(),
            "-framerate".to_string(),
            fps.to_string(),
            "-i".to_string(),
            frames_dir.join("frame-%05d.png").display().to_string(),
            "-c:v".to_string(),
            "libx264".to_string(),
            "-preset".to_string(),
            "veryfast".to_string(),
            // Sandboxed environments cap concurrent encoder threads;
            // libx264's default thread count fails to open there.
            "-x264-params".to_string(),
            "threads=4".to_string(),
            "-crf".to_string(),
            "19".to_string(),
            "-pix_fmt".to_string(),
            "yuv420p".to_string(),
            "-movflags".to_string(),
            "+faststart".to_string(),
            clip_path.display().to_string(),
        ];
        let enc = run_cancelable("ffmpeg", &encode_args, &[], None, &encode_log, abort).await?;
        if !enc.success {
            bail!("ffmpeg failed encoding terminal clip:\n{}", enc.log);
        }
        let probed = probe_duration_s(&clip_path);
        let final_duration = if probed > 0.0 { probed } else { duration };

        let summary = format!(
            "Controlled PTY capture of `{}` ({} frame(s) at {fps}fps, exit {})",
            plan.app_command.join(" "),
            total_frames,
            result.exit_code
        );
        let video_entry = ShotEntry {
            id: plan.id.clone(),
            target_type: CaptureTargetType::Terminal,
            path: clip_name,
            media_kind: ShotMediaKind::Video,
            duration_s: final_duration,
            focus_rects: Vec::<FocusRect>::new(),
            summary: summary.clone(),
        };
        let key_entry = ShotEntry {
            id: format!("{}-key", plan.id),
            target_type: CaptureTargetType::Terminal,
            path: key_name,
            media_kind: ShotMediaKind::Image,
            duration_s: 0.0,
            focus_rects: Vec::new(),
            summary: format!("Keyframe screenshot from `{}`", plan.app_command.join(" ")),
        };
        ShotManifest::upsert(&shots_dir, video_entry.clone())?;
        ShotManifest::upsert(&shots_dir, key_entry.clone())?;
        Ok(vec![video_entry, key_entry])
    }
}

fn absolute_dir(dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("failed creating shots dir {}", dir.display()))?;
    std::fs::canonicalize(dir)
        .with_context(|| format!("failed resolving shots dir {}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_frames_wrap_and_tail_long_output() {
        let text = (1..=60)
            .map(|i| format!("line {i:02} {}", "x".repeat(10)))
            .collect::<Vec<_>>()
            .join("\n");
        let lines = normalize_terminal_lines(&text, 104, 27);
        assert_eq!(lines.len(), 27);
        assert!(lines.last().unwrap().contains("line 60"));
    }

    #[tokio::test]
    async fn terminal_driver_records_real_pty_clip_and_manifest() {
        let tmp = std::env::temp_dir().join(format!("quel-term-cap-{}", uuid::Uuid::new_v4()));
        let plan = CapturePlan {
            id: "term-test".into(),
            target_type: CaptureTargetType::Terminal,
            shots_dir: tmp.clone(),
            app_command: vec![
                "/bin/sh".into(),
                "-c".into(),
                "printf 'Quel Studio ready\\n'; read line; printf 'got: %s\\n' \"$line\"".into(),
            ],
            url: None,
            steps: vec![crate::studio::capture::CaptureStep {
                action: "type".into(),
                value: Some("render".into()),
                ms: Some(120),
                ..Default::default()
            }, crate::studio::capture::CaptureStep {
                action: "enter".into(),
                ..Default::default()
            }],
            window: None,
            input_actions: Vec::new(),
            output_path: None,
            manual_guided: false,
            min_duration_s: Some(0.9),
            terminal_cols: None,
            terminal_rows: None,
        };
        let approval = CaptureApproval::grant(&plan);
        let abort = AbortFlag::new();
        let driver = TerminalDriver::new();
        let entries = driver
            .capture(&plan, &approval, &abort)
            .await
            .expect("terminal capture runs");
        assert!(entries.iter().any(|e| e.media_kind == ShotMediaKind::Video));
        assert!(tmp.join("term-test.mp4").is_file());
        assert!(tmp.join("term-test-key.png").is_file());
        let manifest = ShotManifest::load(&tmp);
        assert!(manifest.find("term-test").is_some());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sanitize_terminal_title_strips_raw_paths() {
        assert_eq!(
            sanitize_terminal_title("/home/abullah/Documents/agent-lean/quel/target/debug/quel", None),
            "quel — ~/workspace/quel"
        );
        assert_eq!(
            sanitize_terminal_title("/usr/bin/cargo", Some("/home/alice/repo/quel")),
            "cargo — ~/repo/quel"
        );
    }

    #[test]
    fn terminal_cue_matches_only_visible_rows_and_emits_normalized_rects() {
        // Simulated full history + visible viewport slice (scrollback == 0).
        let history_and_screen = vec![
            "OLD_SCROLLED_OFF_ERROR".to_string(),
            "header".to_string(),
            "warden doctor: OK".to_string(),
            "policy.yaml loaded".to_string(),
            "ready>".to_string(),
        ];
        let visible_viewport = &history_and_screen[1..];
        let cues = vec![
            TerminalCue {
                id: "stale".into(),
                pattern: "OLD_SCROLLED_OFF_ERROR".into(),
                label: "Should not match".into(),
                pad_rows: 1,
                hold_sec: 1.5,
            },
            TerminalCue {
                id: "doctor".into(),
                pattern: "warden doctor: OK".into(),
                label: "Doctor check".into(),
                pad_rows: 1,
                hold_sec: 2.0,
            },
        ];
        let rects = match_visible_terminal_cues(visible_viewport, &cues, 1.25);
        assert_eq!(rects.len(), 1, "scrolled-off cue must be ignored");
        let r = &rects[0];
        assert_eq!(r.label, "Doctor check");
        assert!((r.t - 1.25).abs() < 1e-6);
        assert!((0.0..=1.0).contains(&r.x));
        assert!((0.0..=1.0).contains(&r.y));
        assert!((0.0..=1.0).contains(&r.w));
        assert!((0.0..=1.0).contains(&r.h));
        assert!(r.y + r.h <= 1.0001);
        // Row 1 ± 1 pad over 4 visible rows => rows 0..3 => y=0.0, h=0.75.
        assert!((r.y - 0.0).abs() < 1e-5);
        assert!((r.h - 0.75).abs() < 1e-5);
    }
}
