//! Approval-gated 3-tier computer-use capture (`capture_director`).
//!
//! Records real product footage into `shots/` and updates `shots/manifest.json`
//! with `{ id, target_type, path, media_kind, duration_s, focus_rects, summary }`.
//!
//! Drivers:
//! - `web::WebDriver` (Playwright): 1080p `recordVideo`, keyframe screenshots,
//!   and exact DOM bounding boxes (`focus_rects`) for every interacted element.
//! - `terminal::TerminalDriver`: controlled PTY recording rendered as crisp
//!   1080p frames (no blurry desktop capture).
//! - `desktop::DesktopDriver`: OS-trait desktop capture. Linux Hyprland/Wayland
//!   first (`hyprctl`, `wf-recorder`/`wl-screenrec`, `grim`, optional
//!   `ydotool`/`wtype`). X11, macOS, and Windows plug in through the same trait.
//!
//! Safety guardrails (mandatory):
//! - `require_approval` must pass before any launch, click, type, or record.
//! - `AbortFlag` is the kill-switch (`Ctrl+C` / `Esc`); drivers poll it and
//!   terminate child processes / finalize recorders cleanly.
//! - Desktop capture is window-scoped geometry only.
//! - `manual_guided` mode opens the app, starts window recording, and lets the
//!   user step through the flow; clips are sliced and tagged automatically.

pub mod desktop;
pub mod terminal;
pub mod web;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureTargetType {
    Web,
    Terminal,
    Desktop,
}

impl CaptureTargetType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Terminal => "terminal",
            Self::Desktop => "desktop",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShotMediaKind {
    Video,
    Image,
}

/// Exact DOM/window bounding box of an interacted element, in recorded pixels.
/// `t` is the offset in seconds from the start of the clip.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FocusRect {
    pub t: f64,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShotEntry {
    pub id: String,
    pub target_type: CaptureTargetType,
    /// Path relative to `shots/` (or absolute when external).
    pub path: String,
    pub media_kind: ShotMediaKind,
    #[serde(default)]
    pub duration_s: f64,
    #[serde(default)]
    pub focus_rects: Vec<FocusRect>,
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ShotManifest {
    #[serde(default)]
    pub shots: Vec<ShotEntry>,
}

impl ShotManifest {
    pub fn load(shots_dir: &Path) -> Self {
        let path = shots_dir.join("manifest.json");
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, shots_dir: &Path) -> Result<PathBuf> {
        std::fs::create_dir_all(shots_dir)?;
        let path = shots_dir.join("manifest.json");
        std::fs::write(&path, serde_json::to_string_pretty(self)?)?;
        Ok(path)
    }

    /// Insert or replace a shot entry (matched by `id`), then save.
    pub fn upsert(shots_dir: &Path, entry: ShotEntry) -> Result<PathBuf> {
        let mut manifest = Self::load(shots_dir);
        if let Some(existing) = manifest.shots.iter_mut().find(|s| s.id == entry.id) {
            *existing = entry;
        } else {
            manifest.shots.push(entry);
        }
        manifest.save(shots_dir)
    }

    pub fn find(&self, id: &str) -> Option<&ShotEntry> {
        self.shots.iter().find(|s| s.id == id)
    }
}

/// One scripted capture step. Used by WebDriver (`goto`, `click`, `fill`,
/// `hover`, `scroll`, `wait`), TerminalDriver (`type`, `key`, `enter`,
/// `wait`), and DesktopDriver input actions (`click`, `type`, `key`, `wait`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CaptureStep {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub selector: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub ms: Option<u64>,
    #[serde(default)]
    pub label: Option<String>,
}

impl CaptureStep {
    pub fn summary(&self) -> String {
        let mut out = self.action.clone();
        if let Some(sel) = &self.selector {
            out.push(' ');
            out.push_str(sel);
        }
        if let Some(val) = &self.value {
            let preview: String = val.chars().take(40).collect();
            out.push_str(&format!(" = `{preview}`"));
        }
        if let Some(ms) = self.ms {
            out.push_str(&format!(" ({ms}ms)"));
        }
        out
    }
}

/// The exact capture plan shown to the user before approval.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturePlan {
    pub id: String,
    pub target_type: CaptureTargetType,
    /// Directory where clips/screenshots and `manifest.json` are written.
    #[serde(default = "default_shots_dir")]
    pub shots_dir: PathBuf,
    /// App command to launch (terminal command or desktop app).
    #[serde(default)]
    pub app_command: Vec<String>,
    /// Target URL (WebDriver).
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub steps: Vec<CaptureStep>,
    /// Desktop window selector (address, class, or title substring).
    #[serde(default)]
    pub window: Option<String>,
    /// Human-readable approved input actions (desktop).
    #[serde(default)]
    pub input_actions: Vec<String>,
    /// Final output path (default `<shots_dir>/<id>.mp4`).
    #[serde(default)]
    pub output_path: Option<String>,
    /// Open the app, start window recording, and guide the user step by step.
    #[serde(default)]
    pub manual_guided: bool,
    /// Minimum clip duration in seconds (terminal output may finish early).
    #[serde(default)]
    pub min_duration_s: Option<f64>,
    /// PTY geometry for terminal captures (defaults: 120x34 in the driver).
    #[serde(default)]
    pub terminal_cols: Option<u32>,
    #[serde(default)]
    pub terminal_rows: Option<u32>,
}

fn default_shots_dir() -> PathBuf {
    PathBuf::from("shots")
}

impl CapturePlan {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed reading capture plan {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("invalid capture plan JSON {}", path.display()))
    }

    pub fn resolved_output_path(&self) -> PathBuf {
        if let Some(p) = self.output_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            PathBuf::from(p)
        } else {
            self.shots_dir.join(format!("{}.mp4", self.id))
        }
    }

    /// Exact plan text shown to the user for approval.
    pub fn describe(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!("Capture id: {}", self.id));
        lines.push(format!("Target type: {}", self.target_type.as_str()));
        if self.manual_guided {
            lines.push("Mode: manual-guided (you drive the app; Quel records the window)".into());
        }
        let cmd = if self.app_command.is_empty() {
            "(none)".to_string()
        } else {
            self.app_command.join(" ")
        };
        lines.push(format!("App command: {cmd}"));
        if let Some(url) = &self.url {
            lines.push(format!("Target URL: {url}"));
        }
        lines.push(format!(
            "Target window: {}",
            self.window.as_deref().unwrap_or("(not set)")
        ));
        if !self.steps.is_empty() {
            let steps: Vec<String> = self.steps.iter().map(CaptureStep::summary).collect();
            lines.push(format!("Scripted steps: {}", steps.join(" -> ")));
        }
        if !self.input_actions.is_empty() {
            lines.push(format!("Input actions: {}", self.input_actions.join(" -> ")));
        }
        lines.push(format!("Shots dir: {}", self.shots_dir.display()));
        lines.push(format!(
            "Output path: {}",
            self.resolved_output_path().display()
        ));
        lines.join("\n")
    }
}

/// Explicit approval token bound to the exact plan digest. Any plan change
/// invalidates the approval.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CaptureApproval {
    pub approved: bool,
    #[serde(default)]
    pub approved_by: Option<String>,
    #[serde(default)]
    pub plan_digest: Option<String>,
}

impl CaptureApproval {
    pub fn pending() -> Self {
        Self::default()
    }

    pub fn grant(plan: &CapturePlan) -> Self {
        Self {
            approved: true,
            approved_by: Some("user".into()),
            plan_digest: Some(plan_digest(plan)),
        }
    }
}

pub fn plan_digest(plan: &CapturePlan) -> String {
    let json = serde_json::to_string(plan).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(json.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Mandatory gate. Fails closed with the exact plan text.
pub fn require_approval(plan: &CapturePlan, approval: &CaptureApproval) -> Result<()> {
    if !approval.approved {
        bail!(
            "Capture requires explicit user approval before launch, click, type, or record.\n\
             --- CAPTURE PLAN ---\n{}\n---------------------\n\
             Approve this exact plan to continue (use `--approve` or the TUI approve key).",
            plan.describe()
        );
    }
    if let Some(digest) = approval.plan_digest.as_deref()
        && digest != plan_digest(plan)
    {
        bail!(
            "Capture approval does not match the current plan. The plan changed after approval.\n\
             --- CAPTURE PLAN ---\n{}\n---------------------",
            plan.describe()
        );
    }
    Ok(())
}

/// Default per-shot hard timeout during automated capture-before-render.
pub const DEFAULT_SHOT_TIMEOUT_SECS: u64 = 30;

/// Execute a single capture shot with a hard timeout and fail-soft warning.
/// Propagates `parent_abort` (e.g. TUI `[x] cancel` / `Esc`) and guarantees the
/// child process group is killed via `AbortFlag` on timeout or cancellation.
pub async fn capture_shot_with_timeout(
    plan: &CapturePlan,
    parent_abort: &AbortFlag,
    timeout: Duration,
) -> (Vec<ShotEntry>, Option<String>) {
    if parent_abort.is_triggered() {
        return (
            Vec::new(),
            Some(format!("{} cancelled before start", plan.id)),
        );
    }
    let shot_abort = AbortFlag::new();
    let plan_clone = plan.clone();
    let shot_abort_task = shot_abort.clone();
    let mut handle = tokio::spawn(async move {
        let approval = CaptureApproval::grant(&plan_clone);
        let driver = driver_for(plan_clone.target_type);
        driver.capture(&plan_clone, &approval, &shot_abort_task).await
    });
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        tokio::select! {
            res = &mut handle => {
                return match res {
                    Ok(Ok(entries)) => (entries, None),
                    Ok(Err(err)) => (
                        Vec::new(),
                        Some(format!("{} failed ({err:#}) — skipping capture", plan.id)),
                    ),
                    Err(join_err) => (
                        Vec::new(),
                        Some(format!("{} task failed ({join_err}) — skipping capture", plan.id)),
                    ),
                };
            }
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                if parent_abort.is_triggered() {
                    shot_abort.trigger();
                    let _ = tokio::time::timeout(Duration::from_secs(2), &mut handle).await;
                    return (
                        Vec::new(),
                        Some(format!("{} cancelled", plan.id)),
                    );
                }
                if tokio::time::Instant::now() >= deadline {
                    shot_abort.trigger();
                    let _ = tokio::time::timeout(Duration::from_secs(2), &mut handle).await;
                    return (
                        Vec::new(),
                        Some(format!(
                            "{} timed out after {}s — skipping capture",
                            plan.id,
                            timeout.as_secs()
                        )),
                    );
                }
            }
        }
    }
}

/// Immediate abort kill-switch (`Ctrl+C` / `Esc`). Cloneable and shared by
/// the CLI signal handler, TUI key handler, and every driver child process.
#[derive(Debug, Clone, Default)]
pub struct AbortFlag {
    flag: Arc<AtomicBool>,
}

impl AbortFlag {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn trigger(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    pub fn reset(&self) {
        self.flag.store(false, Ordering::SeqCst);
    }

    pub fn is_triggered(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// Install `Ctrl+C` (SIGINT) as an immediate kill-switch for capture jobs.
/// The TUI also triggers the same `AbortFlag` on `Esc`.
pub fn install_ctrl_c_abort(flag: AbortFlag) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            flag.trigger();
        }
    })
}

pub struct CmdOutput {
    pub success: bool,
    pub code: Option<i32>,
    pub log: String,
}

/// Run a short-lived command with the abort kill-switch attached. On abort the
/// whole process group is killed and the call returns an error. Logs go to
/// `log_path` (stdout + stderr) to avoid pipe deadlocks.
pub async fn run_cancelable(
    program: &str,
    args: &[String],
    envs: &[(String, String)],
    cwd: Option<&Path>,
    log_path: &Path,
    abort: &AbortFlag,
) -> Result<CmdOutput> {
    use std::os::unix::process::CommandExt;
    if abort.is_triggered() {
        bail!("Capture aborted by kill switch before launching `{program}`.");
    }
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let log_file = std::fs::File::create(log_path)
        .with_context(|| format!("failed creating log {}", log_path.display()))?;
    let err_file = log_file
        .try_clone()
        .with_context(|| format!("failed cloning log {}", log_path.display()))?;
    let mut cmd = std::process::Command::new(program);
    cmd.args(args)
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(err_file))
        .stdin(Stdio::null());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to launch `{program}` (is it installed?)"))?;
    let pid = child.id();
    loop {
        if abort.is_triggered() {
            kill_process_group(pid, &mut child);
            let _ = child.wait();
            bail!(
                "Capture aborted by kill switch (Ctrl+C / Esc). Stopped `{program}` cleanly."
            );
        }
        match child.try_wait()? {
            Some(status) => {
                let log = std::fs::read_to_string(log_path).unwrap_or_default();
                return Ok(CmdOutput {
                    success: status.success(),
                    code: status.code(),
                    log,
                });
            }
            None => tokio::time::sleep(Duration::from_millis(60)).await,
        }
    }
}

pub fn kill_process_group(pid: u32, child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill();
}

/// Locate a Playwright `node_modules` directory so shipped renderer/capture
/// scripts can `require('playwright')` without a local npm install.
pub fn playwright_node_path() -> Option<String> {
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Ok(existing) = std::env::var("NODE_PATH") {
        for p in existing.split(':').filter(|s| !s.trim().is_empty()) {
            paths.push(PathBuf::from(p));
        }
    }
    if let Ok(explicit) = std::env::var("QUEL_PLAYWRIGHT_NODE_MODULES") {
        paths.push(PathBuf::from(explicit));
    }
    if let Some(home) = dirs::home_dir() {
        let base = home.join(".local/share/mise/installs/playwright");
        if let Ok(entries) = std::fs::read_dir(&base) {
            for entry in entries.filter_map(|e| e.ok()) {
                let nm = entry.path().join("node_modules");
                if nm.is_dir() {
                    paths.push(nm);
                }
            }
        }
        paths.push(home.join(".npm-global/lib/node_modules"));
    }
    paths.push(PathBuf::from("/usr/lib/node_modules"));
    paths.push(PathBuf::from("/usr/local/lib/node_modules"));
    for p in &paths {
        let candidate = p.join("playwright");
        if candidate.exists()
            || p.join(".mise/playwright@").exists()
            || p.file_name().and_then(|n| n.to_str()) == Some("node_modules")
        {
            if p.join("playwright-core").exists() || candidate.exists() {
                return Some(
                    paths
                        .iter()
                        .filter(|d| d.join("playwright").exists() || d.join("playwright-core").exists())
                        .map(|d| d.display().to_string())
                        .collect::<Vec<_>>()
                        .join(":"),
                );
            }
        }
    }
    None
}

pub fn find_chromium() -> Option<PathBuf> {
    for candidate in [
        std::env::var("QUEL_CHROMIUM").ok(),
        std::env::var("CHROME_PATH").ok(),
    ]
    .into_iter()
    .flatten()
    {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    for name in [
        "chromium",
        "chromium-browser",
        "google-chrome",
        "google-chrome-stable",
        "chrome",
    ] {
        if let Some(found) = which(name) {
            return Some(found);
        }
    }
    None
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[async_trait]
pub trait CaptureDriver: Send + Sync {
    fn target_type(&self) -> CaptureTargetType;

    /// Tools or conditions that need attention before capture runs.
    fn preflight(&self) -> Vec<String>;

    /// Execute scripted capture. Must call `require_approval` first and must
    /// honor `abort` as an immediate kill-switch.
    async fn capture(
        &self,
        plan: &CapturePlan,
        approval: &CaptureApproval,
        abort: &AbortFlag,
    ) -> Result<Vec<ShotEntry>>;

    /// `--manual-guided` fallback: open the app, start window recording, and
    /// let the user drive while each step is sliced/tagged into the manifest.
    async fn capture_manual_guided(
        &self,
        plan: &CapturePlan,
        approval: &CaptureApproval,
        abort: &AbortFlag,
    ) -> Result<Vec<ShotEntry>> {
        require_approval(plan, approval)?;
        let _ = abort;
        bail!(
            "manual-guided capture is not implemented for {} capture. Use desktop capture with --manual-guided.",
            self.target_type().as_str()
        )
    }
}

pub fn driver_for(target: CaptureTargetType) -> Box<dyn CaptureDriver> {
    match target {
        CaptureTargetType::Web => Box::new(web::WebDriver::new()),
        CaptureTargetType::Terminal => Box::new(terminal::TerminalDriver::new()),
        CaptureTargetType::Desktop => Box::new(desktop::DesktopDriver::system_default()),
    }
}

/// Run any capture plan through the right driver with approval + kill switch.
pub async fn run_capture(
    plan: &CapturePlan,
    approval: &CaptureApproval,
    abort: &AbortFlag,
) -> Result<Vec<ShotEntry>> {
    require_approval(plan, approval)?;
    if abort.is_triggered() {
        bail!("Capture aborted by kill switch before starting.");
    }
    let driver = driver_for(plan.target_type);
    let entries = if plan.manual_guided {
        driver.capture_manual_guided(plan, approval, abort).await?
    } else {
        driver.capture(plan, approval, abort).await?
    };
    Ok(entries)
}

/// One manual-guided step: a label and the wall-clock window in the recording.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualGuidedStep {
    pub id: String,
    pub label: String,
    pub start_s: f64,
    pub end_s: f64,
    pub summary: String,
}

/// Manual-guided fallback helper: slices one window recording into tagged
/// clips in `shots/` and writes `manifest.json` entries. No input automation.
#[derive(Debug, Clone)]
pub struct ManualGuidedSession {
    pub id: String,
    pub target_type: CaptureTargetType,
    pub recording_path: PathBuf,
    pub shots_dir: PathBuf,
    pub steps: Vec<ManualGuidedStep>,
}

impl ManualGuidedSession {
    pub fn new(
        id: impl Into<String>,
        target_type: CaptureTargetType,
        recording_path: PathBuf,
        shots_dir: PathBuf,
    ) -> Self {
        Self {
            id: id.into(),
            target_type,
            recording_path,
            shots_dir,
            steps: Vec::new(),
        }
    }

    /// Tag a time range (seconds from recording start) as one step.
    pub fn add_step(
        &mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        start_s: f64,
        end_s: f64,
        summary: impl Into<String>,
    ) {
        self.steps.push(ManualGuidedStep {
            id: id.into(),
            label: label.into(),
            start_s: start_s.max(0.0),
            end_s: end_s.max(start_s),
            summary: summary.into(),
        });
    }

    /// Slice the recording with FFmpeg and upsert every step into the manifest.
    pub fn finish(&self) -> Result<Vec<ShotEntry>> {
        if self.steps.is_empty() {
            bail!("manual-guided session has no tagged steps to slice.");
        }
        if !self.recording_path.is_file() {
            bail!(
                "manual-guided recording not found: {}",
                self.recording_path.display()
            );
        }
        std::fs::create_dir_all(&self.shots_dir)?;
        let mut entries = Vec::new();
        for (idx, step) in self.steps.iter().enumerate() {
            let safe_id: String = step
                .id
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect();
            let safe_id = safe_id.trim_matches('-').to_string();
            let safe_id = if safe_id.is_empty() {
                format!("{}-step{:02}", self.id, idx + 1)
            } else {
                format!("{}-{}", self.id, safe_id)
            };
            let file_name = format!("{safe_id}.mp4");
            let out = self.shots_dir.join(&file_name);
            let start = step.start_s;
            let dur = (step.end_s - step.start_s).max(0.3);
            let log = self.shots_dir.join(format!(".{safe_id}.log"));
            let status = std::process::Command::new("ffmpeg")
                .args([
                    "-y",
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-ss",
                    &format!("{start:.3}"),
                    "-t",
                    &format!("{dur:.3}"),
                    "-i",
                ])
                .arg(&self.recording_path)
                .args([
                    "-c:v",
                    "libx264",
                    "-preset",
                    "veryfast",
                    "-x264-params",
                    "threads=4",
                    "-crf",
                    "20",
                    "-pix_fmt",
                    "yuv420p",
                    "-an",
                ])
                .arg(&out)
                .stderr(std::fs::File::create(&log)?)
                .status()
                .context("failed launching ffmpeg to slice manual-guided step")?;
            let _ = std::fs::remove_file(&log);
            if !status.success() {
                bail!("ffmpeg failed slicing step `{}`", step.id);
            }
            let entry = ShotEntry {
                id: safe_id,
                target_type: self.target_type,
                path: file_name,
                media_kind: ShotMediaKind::Video,
                duration_s: dur,
                focus_rects: Vec::new(),
                summary: if step.summary.trim().is_empty() {
                    step.label.clone()
                } else {
                    step.summary.clone()
                },
            };
            ShotManifest::upsert(&self.shots_dir, entry.clone())?;
            entries.push(entry);
        }
        Ok(entries)
    }
}

/// Helper: run `ffprobe` to read duration, returning 0 when unknown.
pub fn probe_duration_s(path: &Path) -> f64 {
    std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<f64>()
                .ok()
        })
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(target: CaptureTargetType) -> CapturePlan {
        CapturePlan {
            id: "demo".into(),
            target_type: target,
            shots_dir: PathBuf::from("/tmp/quel-shots"),
            app_command: vec!["quel".into(), "--help".into()],
            url: None,
            steps: vec![CaptureStep {
                action: "click".into(),
                selector: Some("#approve".into()),
                ..Default::default()
            }],
            window: Some("class:kitty".into()),
            input_actions: vec!["click Approve".into()],
            output_path: Some("/tmp/quel-shots/demo.mp4".into()),
            manual_guided: false,
            min_duration_s: None,
            terminal_cols: None,
            terminal_rows: None,
        }
    }

    #[test]
    fn approval_is_mandatory_and_bound_to_the_exact_plan() {
        let p = plan(CaptureTargetType::Desktop);
        let pending = CaptureApproval::pending();
        let err = require_approval(&p, &pending).expect_err("pending approval must fail");
        let msg = format!("{err:#}");
        assert!(msg.contains("CAPTURE PLAN"));
        assert!(msg.contains("App command: quel --help"));
        assert!(msg.contains("Target window: class:kitty"));
        assert!(msg.contains("Input actions: click Approve"));
        assert!(msg.contains("Output path: /tmp/quel-shots/demo.mp4"));

        let approval = CaptureApproval::grant(&p);
        require_approval(&p, &approval).expect("granted approval passes");

        let mut changed = p.clone();
        changed.app_command = vec!["rm".into(), "-rf".into(), "/".into()];
        let err = require_approval(&changed, &approval).expect_err("changed plan must fail");
        assert!(format!("{err:#}").contains("does not match"));
    }

    #[tokio::test]
    async fn run_abortable_cmd_kills_sleeping_process_on_abort_flag() {
        let abort = AbortFlag::new();
        let abort_trigger = abort.clone();
        let log_path = std::env::temp_dir().join(format!("quel-cap-abort-{}.log", std::process::id()));
        let start = std::time::Instant::now();
        let trigger_task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            abort_trigger.trigger();
        });
        let args = vec!["-c".to_string(), "sleep 5".to_string()];
        let res = run_cancelable("sh", &args, &[], None, &log_path, &abort).await;
        let _ = trigger_task.await;
        let _ = std::fs::remove_file(&log_path);
        assert!(res.is_err(), "sleeping command must abort when AbortFlag triggers");
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "abort must kill process promptly (took {:?})",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn capture_shot_with_timeout_skips_slow_shot_without_hanging() {
        let tmp = std::env::temp_dir().join(format!("quel-cap-to-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let plan = CapturePlan {
            id: "shot_sleep".into(),
            target_type: CaptureTargetType::Terminal,
            shots_dir: tmp.clone(),
            app_command: vec!["sh".into(), "-c".into(), "sleep 5".into()],
            url: None,
            steps: Vec::new(),
            window: None,
            input_actions: Vec::new(),
            output_path: None,
            manual_guided: false,
            min_duration_s: None,
            terminal_cols: None,
            terminal_rows: None,
        };
        let abort = AbortFlag::new();
        let start = std::time::Instant::now();
        let (entries, warn) =
            capture_shot_with_timeout(&plan, &abort, Duration::from_secs(1)).await;
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(entries.is_empty());
        assert!(
            warn.as_deref().is_some_and(|w| w.contains("timed out after 1s")),
            "expected clear timeout warning, got {warn:?}"
        );
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "capture_shot_with_timeout must return promptly (took {:?})",
            start.elapsed()
        );
    }

    #[test]
    fn abort_flag_is_shared_between_clones() {
        let a = AbortFlag::new();
        let b = a.clone();
        assert!(!a.is_triggered());
        b.trigger();
        assert!(a.is_triggered());
        a.reset();
        assert!(!b.is_triggered());
    }

    #[test]
    fn manifest_round_trips_typed_focus_rects() {
        let tmp = std::env::temp_dir().join(format!("quel-manifest-{}", uuid::Uuid::new_v4()));
        let entry = ShotEntry {
            id: "web-1".into(),
            target_type: CaptureTargetType::Web,
            path: "web-1.mp4".into(),
            media_kind: ShotMediaKind::Video,
            duration_s: 4.2,
            focus_rects: vec![FocusRect {
                t: 1.5,
                x: 120.0,
                y: 80.0,
                w: 320.0,
                h: 64.0,
                label: "Approve".into(),
            }],
            summary: "clicked approve".into(),
        };
        ShotManifest::upsert(&tmp, entry.clone()).unwrap();
        let loaded = ShotManifest::load(&tmp);
        let got = loaded.find("web-1").expect("entry present");
        assert_eq!(got.path, "web-1.mp4");
        assert_eq!(got.focus_rects[0].label, "Approve");
        assert_eq!(got.media_kind, ShotMediaKind::Video);
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(tmp.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(raw["shots"][0]["target_type"], "web");
        assert_eq!(raw["shots"][0]["media_kind"], "video");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn manual_guided_slices_and_tags_each_step() {
        let tmp = std::env::temp_dir().join(format!("quel-guided-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let recording = tmp.join("recording.mp4");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=640x360:r=30:d=4",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&recording)
            .status()
            .expect("ffmpeg available");
        assert!(status.success());
        let mut session = ManualGuidedSession::new(
            "demo",
            CaptureTargetType::Desktop,
            recording.clone(),
            tmp.clone(),
        );
        session.add_step("approve", "Approve diff", 0.2, 1.4, "Step 1: approve");
        session.add_step("merge", "Merge result", 1.8, 3.0, "Step 2: merge");
        let entries = session.finish().expect("slices");
        assert_eq!(entries.len(), 2);
        assert!(tmp.join(&entries[0].path).is_file());
        assert!(entries[0].id.contains("approve"));
        assert!(entries[0].duration_s > 0.5);
        let manifest = ShotManifest::load(&tmp);
        assert_eq!(manifest.shots.len(), 2);
        assert_eq!(manifest.shots[1].target_type, CaptureTargetType::Desktop);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
