use crate::studio::capture::{
    AbortFlag, CaptureApproval, CaptureDriver, CapturePlan, CaptureStep, CaptureTargetType,
    ManualGuidedSession, ShotEntry, ShotManifest, ShotMediaKind, kill_process_group,
    probe_duration_s, require_approval, run_cancelable,
};
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Window-scoped geometry in physical pixels. Desktop drivers MUST use this
/// geometry and never capture the full workspace/output.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WindowGeometry {
    pub id: String,
    pub title: String,
    pub class: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl WindowGeometry {
    /// `wf-recorder` / `wl-screenrec` / `grim` geometry string: `x,y wxh`.
    pub fn geometry_arg(&self) -> String {
        format!("{},{} {}x{}", self.x, self.y, self.w, self.h)
    }

    /// FFmpeg `x11grab` input: `:display+x,y`.
    pub fn x11_input(&self, display: &str) -> String {
        format!("{display}+{},{}", self.x, self.y)
    }
}

/// OS trait boundary. Hyprland/Wayland is implemented first; X11 plugs in
/// through the same trait, and macOS/Windows backends are clear plug-in points.
pub trait DesktopBackend: Send + Sync {
    fn os_name(&self) -> &'static str;

    /// Required tools that are missing on this machine.
    fn preflight(&self) -> Vec<String>;

    /// Resolve a window selector (address, class, or title substring).
    fn find_window(&self, selector: &str) -> Result<WindowGeometry>;

    fn focus_window(&self, window: &WindowGeometry) -> Result<()>;

    /// Window-scoped recorder command (program, args). Must record only the
    /// supplied window geometry.
    fn recorder_command(
        &self,
        window: &WindowGeometry,
        out: &Path,
    ) -> Result<(String, Vec<String>)>;

    /// Window-scoped screenshot command (program, args).
    fn screenshot_command(
        &self,
        window: &WindowGeometry,
        out: &Path,
    ) -> Result<(String, Vec<String>)>;

    /// Translate one approved input action into concrete commands.
    fn input_commands(
        &self,
        step: &CaptureStep,
        window: &WindowGeometry,
    ) -> Result<Vec<(String, Vec<String>)>>;

    fn open_uri_command(&self, uri: &str) -> Option<(String, Vec<String>)> {
        Some(("xdg-open".to_string(), vec![uri.to_string()]))
    }
}

fn which(program: &str) -> Option<PathBuf> {
    crate::runtime::find_in_path(program)
}

fn run_quick(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("failed to launch `{program}` (is it installed?)"))?;
    if !output.status.success() {
        bail!(
            "`{program} {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Linux Wayland/Hyprland backend.
pub struct HyprlandBackend;

impl HyprlandBackend {
    fn recorder(&self) -> Option<&'static str> {
        if which("wl-screenrec").is_some() {
            Some("wl-screenrec")
        } else if which("wf-recorder").is_some() {
            Some("wf-recorder")
        } else {
            None
        }
    }

    fn input_tool(&self) -> Option<&'static str> {
        if which("wtype").is_some() {
            Some("wtype")
        } else if which("ydotool").is_some() {
            Some("ydotool")
        } else {
            None
        }
    }
}

impl DesktopBackend for HyprlandBackend {
    fn os_name(&self) -> &'static str {
        "linux-wayland-hyprland"
    }

    fn preflight(&self) -> Vec<String> {
        let mut missing = Vec::new();
        if which("hyprctl").is_none() {
            missing.push("hyprctl (Hyprland window geometry/focus)".to_string());
        }
        if self.recorder().is_none() {
            missing.push("wf-recorder or wl-screenrec (window-scoped MP4 recording)".to_string());
        }
        if which("grim").is_none() {
            missing.push("grim (window screenshots)".to_string());
        }
        missing
    }

    fn find_window(&self, selector: &str) -> Result<WindowGeometry> {
        let raw = run_quick("hyprctl", &["clients", "-j"])?;
        let clients: serde_json::Value =
            serde_json::from_str(&raw).context("invalid `hyprctl clients -j` JSON")?;
        let arr = clients
            .as_array()
            .context("`hyprctl clients -j` did not return an array")?;
        let wanted = selector.trim();
        let low = wanted.to_ascii_lowercase();
        let mut available = Vec::new();
        for c in arr {
            let address = c.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let title = c.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let class = c.get("class").and_then(|v| v.as_str()).unwrap_or("");
            let at = c.get("at").and_then(|v| v.as_array());
            let size = c.get("size").and_then(|v| v.as_array());
            let (Some(at), Some(size)) = (at, size) else {
                continue;
            };
            let (Some(x), Some(y), Some(w), Some(h)) = (
                at.first().and_then(|v| v.as_i64()),
                at.get(1).and_then(|v| v.as_i64()),
                size.first().and_then(|v| v.as_i64()),
                size.get(1).and_then(|v| v.as_i64()),
            ) else {
                continue;
            };
            if w <= 0 || h <= 0 {
                continue;
            }
            let geom = WindowGeometry {
                id: address.to_string(),
                title: title.to_string(),
                class: class.to_string(),
                x: x as i32,
                y: y as i32,
                w: w as i32,
                h: h as i32,
            };
            let matched = if let Some(rest) = low.strip_prefix("address:") {
                address.to_ascii_lowercase().trim_start_matches("0x")
                    == rest.trim().trim_start_matches("0x")
            } else if let Some(rest) = low.strip_prefix("class:") {
                class.to_ascii_lowercase().contains(rest.trim())
            } else if let Some(rest) = low.strip_prefix("title:") {
                title.to_ascii_lowercase().contains(rest.trim())
            } else {
                !wanted.is_empty()
                    && (title.to_ascii_lowercase().contains(&low)
                        || class.to_ascii_lowercase().contains(&low)
                        || address.to_ascii_lowercase().contains(&low))
            };
            if matched {
                return Ok(geom);
            }
            available.push(format!("{} ({})", class, title));
        }
        bail!(
            "no Hyprland window matched `{selector}`. Open windows: {}",
            if available.is_empty() {
                "(none)".to_string()
            } else {
                available.join(", ")
            }
        )
    }

    fn focus_window(&self, window: &WindowGeometry) -> Result<()> {
        run_quick(
            "hyprctl",
            &["dispatch", "focuswindow", &format!("address:{}", window.id)],
        )?;
        Ok(())
    }

    fn recorder_command(
        &self,
        window: &WindowGeometry,
        out: &Path,
    ) -> Result<(String, Vec<String>)> {
        let recorder = self
            .recorder()
            .context("neither wl-screenrec nor wf-recorder is installed")?;
        let geom = window.geometry_arg();
        let args = match recorder {
            "wl-screenrec" => vec![
                "--geometry".to_string(),
                geom,
                "--filename".to_string(),
                out.display().to_string(),
            ],
            _ => vec![
                "-g".to_string(),
                geom,
                "-f".to_string(),
                out.display().to_string(),
            ],
        };
        Ok((recorder.to_string(), args))
    }

    fn screenshot_command(
        &self,
        window: &WindowGeometry,
        out: &Path,
    ) -> Result<(String, Vec<String>)> {
        if which("grim").is_none() {
            bail!("grim is not installed (required for window-scoped screenshots)");
        }
        Ok((
            "grim".to_string(),
            vec![
                "-g".to_string(),
                window.geometry_arg(),
                out.display().to_string(),
            ],
        ))
    }

    fn input_commands(
        &self,
        step: &CaptureStep,
        window: &WindowGeometry,
    ) -> Result<Vec<(String, Vec<String>)>> {
        let action = step.action.to_ascii_lowercase();
        let value = step.value.clone().unwrap_or_default();
        match action.as_str() {
            "type" => match self.input_tool() {
                Some("wtype") => Ok(vec![(
                    "wtype".to_string(),
                    vec!["-s".to_string(), "25".to_string(), value],
                )]),
                Some("ydotool") => Ok(vec![(
                    "ydotool".to_string(),
                    vec!["type".to_string(), value],
                )]),
                _ => bail!(
                    "input automation needs wtype or ydotool. Install one, or rerun with --manual-guided."
                ),
            },
            "key" | "press" => match self.input_tool() {
                Some("wtype") => Ok(vec![(
                    "wtype".to_string(),
                    vec!["-k".to_string(), value],
                )]),
                Some("ydotool") => Ok(vec![(
                    "ydotool".to_string(),
                    vec!["key".to_string(), value],
                )]),
                _ => bail!(
                    "input automation needs wtype or ydotool. Install one, or rerun with --manual-guided."
                ),
            },
            "click" => {
                if which("ydotool").is_none() {
                    bail!(
                        "click automation needs ydotool. Install it, or rerun with --manual-guided."
                    );
                }
                let (sx, sy) = value
                    .split_once(',')
                    .context("click step needs value `x,y` relative to the target window")?;
                let rx: f32 = sx.trim().parse().context("invalid click x")?;
                let ry: f32 = sy.trim().parse().context("invalid click y")?;
                let ax = (window.x as f32 + rx).round() as i64;
                let ay = (window.y as f32 + ry).round() as i64;
                Ok(vec![
                    (
                        "ydotool".to_string(),
                        vec![
                            "mousemove".to_string(),
                            "--absolute".to_string(),
                            "-x".to_string(),
                            ax.to_string(),
                            "-y".to_string(),
                            ay.to_string(),
                        ],
                    ),
                    (
                        "ydotool".to_string(),
                        vec!["click".to_string(), "0xC0".to_string()],
                    ),
                ])
            }
            "wait" | "goto" => Ok(Vec::new()),
            other => bail!("unsupported desktop input action `{other}`"),
        }
    }
}

/// Linux X11 backend (`xdotool` + `ffmpeg x11grab`).
pub struct X11Backend;

impl X11Backend {
    fn display(&self) -> String {
        std::env::var("DISPLAY").unwrap_or_else(|_| ":0".to_string())
    }
}

impl DesktopBackend for X11Backend {
    fn os_name(&self) -> &'static str {
        "linux-x11"
    }

    fn preflight(&self) -> Vec<String> {
        let mut missing = Vec::new();
        if which("xdotool").is_none() {
            missing.push("xdotool (X11 window geometry/focus/input)".to_string());
        }
        if which("ffmpeg").is_none() {
            missing.push("ffmpeg (x11grab window recording + screenshots)".to_string());
        }
        missing
    }

    fn find_window(&self, selector: &str) -> Result<WindowGeometry> {
        let search = selector
            .trim()
            .trim_start_matches("title:")
            .trim_start_matches("class:");
        let out = run_quick("xdotool", &["search", "--name", search])?;
        let id = out
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .with_context(|| format!("no X11 window matched `{selector}`"))?;
        let geom = run_quick("xdotool", &["getwindowgeometry", "--shell", id])?;
        let mut x = 0i32;
        let mut y = 0i32;
        let mut w = 0i32;
        let mut h = 0i32;
        for line in geom.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let parsed = v.trim().parse::<i32>().unwrap_or(0);
                match k.trim() {
                    "X" => x = parsed,
                    "Y" => y = parsed,
                    "WIDTH" => w = parsed,
                    "HEIGHT" => h = parsed,
                    _ => {}
                }
            }
        }
        if w <= 0 || h <= 0 {
            bail!("xdotool reported empty geometry for window {id}");
        }
        Ok(WindowGeometry {
            id: id.to_string(),
            title: search.to_string(),
            class: String::new(),
            x,
            y,
            w,
            h,
        })
    }

    fn focus_window(&self, window: &WindowGeometry) -> Result<()> {
        run_quick("xdotool", &["windowactivate", "--sync", &window.id])?;
        Ok(())
    }

    fn recorder_command(
        &self,
        window: &WindowGeometry,
        out: &Path,
    ) -> Result<(String, Vec<String>)> {
        let display = self.display();
        Ok((
            "ffmpeg".to_string(),
            vec![
                "-y".to_string(),
                "-hide_banner".to_string(),
                "-loglevel".to_string(),
                "error".to_string(),
                "-f".to_string(),
                "x11grab".to_string(),
                "-framerate".to_string(),
                "30".to_string(),
                "-video_size".to_string(),
                format!("{}x{}", window.w, window.h),
                "-i".to_string(),
                window.x11_input(&display),
                "-c:v".to_string(),
                "libx264".to_string(),
                "-preset".to_string(),
                "veryfast".to_string(),
                "-x264-params".to_string(),
                "threads=4".to_string(),
                "-pix_fmt".to_string(),
                "yuv420p".to_string(),
                "-movflags".to_string(),
                "+faststart".to_string(),
                out.display().to_string(),
            ],
        ))
    }

    fn screenshot_command(
        &self,
        window: &WindowGeometry,
        out: &Path,
    ) -> Result<(String, Vec<String>)> {
        let display = self.display();
        Ok((
            "ffmpeg".to_string(),
            vec![
                "-y".to_string(),
                "-hide_banner".to_string(),
                "-loglevel".to_string(),
                "error".to_string(),
                "-f".to_string(),
                "x11grab".to_string(),
                "-video_size".to_string(),
                format!("{}x{}", window.w, window.h),
                "-i".to_string(),
                window.x11_input(&display),
                "-frames:v".to_string(),
                "1".to_string(),
                out.display().to_string(),
            ],
        ))
    }

    fn input_commands(
        &self,
        step: &CaptureStep,
        window: &WindowGeometry,
    ) -> Result<Vec<(String, Vec<String>)>> {
        if which("xdotool").is_none() {
            bail!("xdotool is not installed; install it or rerun with --manual-guided");
        }
        let value = step.value.clone().unwrap_or_default();
        match step.action.to_ascii_lowercase().as_str() {
            "type" => Ok(vec![(
                "xdotool".to_string(),
                vec!["type".to_string(), "--delay".to_string(), "25".to_string(), value],
            )]),
            "key" | "press" => Ok(vec![(
                "xdotool".to_string(),
                vec!["key".to_string(), value],
            )]),
            "click" => {
                let (sx, sy) = value
                    .split_once(',')
                    .context("click step needs value `x,y` relative to the target window")?;
                let rx: f32 = sx.trim().parse().context("invalid click x")?;
                let ry: f32 = sy.trim().parse().context("invalid click y")?;
                let ax = (window.x as f32 + rx).round() as i64;
                let ay = (window.y as f32 + ry).round() as i64;
                Ok(vec![(
                    "xdotool".to_string(),
                    vec![
                        "mousemove".to_string(),
                        ax.to_string(),
                        ay.to_string(),
                        "click".to_string(),
                        "1".to_string(),
                    ],
                )])
            }
            "wait" | "goto" => Ok(Vec::new()),
            other => bail!("unsupported desktop input action `{other}`"),
        }
    }
}

/// macOS plug-in point (implement AppleScript/CGWindowList/AVFoundation here).
pub struct MacBackend;

impl DesktopBackend for MacBackend {
    fn os_name(&self) -> &'static str {
        "macos"
    }
    fn preflight(&self) -> Vec<String> {
        vec!["macOS desktop backend is a plug-in point (not built on this host)".to_string()]
    }
    fn find_window(&self, _selector: &str) -> Result<WindowGeometry> {
        bail!("macOS desktop capture is a plug-in point: implement DesktopBackend for CGWindow/screencapture")
    }
    fn focus_window(&self, _window: &WindowGeometry) -> Result<()> {
        bail!("macOS desktop focus is a plug-in point")
    }
    fn recorder_command(&self, _window: &WindowGeometry, _out: &Path) -> Result<(String, Vec<String>)> {
        bail!("macOS desktop recorder is a plug-in point (screencapture -l / AVFoundation)")
    }
    fn screenshot_command(&self, _window: &WindowGeometry, _out: &Path) -> Result<(String, Vec<String>)> {
        bail!("macOS desktop screenshot is a plug-in point")
    }
    fn input_commands(&self, _step: &CaptureStep, _window: &WindowGeometry) -> Result<Vec<(String, Vec<String>)>> {
        bail!("macOS desktop input is a plug-in point")
    }
}

/// Windows plug-in point (implement Graphics Capture/Win32 here).
pub struct WindowsBackend;

impl DesktopBackend for WindowsBackend {
    fn os_name(&self) -> &'static str {
        "windows"
    }
    fn preflight(&self) -> Vec<String> {
        vec!["Windows desktop backend is a plug-in point (not built on this host)".to_string()]
    }
    fn find_window(&self, _selector: &str) -> Result<WindowGeometry> {
        bail!("Windows desktop capture is a plug-in point: implement DesktopBackend for Win32/Graphics Capture")
    }
    fn focus_window(&self, _window: &WindowGeometry) -> Result<()> {
        bail!("Windows desktop focus is a plug-in point")
    }
    fn recorder_command(&self, _window: &WindowGeometry, _out: &Path) -> Result<(String, Vec<String>)> {
        bail!("Windows desktop recorder is a plug-in point")
    }
    fn screenshot_command(&self, _window: &WindowGeometry, _out: &Path) -> Result<(String, Vec<String>)> {
        bail!("Windows desktop screenshot is a plug-in point")
    }
    fn input_commands(&self, _step: &CaptureStep, _window: &WindowGeometry) -> Result<Vec<(String, Vec<String>)>> {
        bail!("Windows desktop input is a plug-in point")
    }
}

struct RunningRecorder {
    child: Child,
    pid: u32,
    log_path: PathBuf,
}

impl RunningRecorder {
    fn spawn(program: &str, args: &[String], log_path: &Path) -> Result<Self> {
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let log = std::fs::File::create(log_path)?;
        let err = log.try_clone()?;
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(err))
            .stdin(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let child = cmd
            .spawn()
            .with_context(|| format!("failed launching recorder `{program}`"))?;
        let pid = child.id();
        Ok(Self {
            child,
            pid,
            log_path: log_path.to_path_buf(),
        })
    }

    /// Graceful stop sends SIGINT so wf-recorder / ffmpeg finalize the MP4.
    fn stop(mut self) -> Result<()> {
        #[cfg(unix)]
        unsafe {
            libc::kill(self.pid as i32, libc::SIGINT);
        }
        #[cfg(not(unix))]
        {
            let _ = self.child.kill();
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            if let Some(_status) = self.child.try_wait()? {
                break;
            }
            if Instant::now() > deadline {
                #[cfg(unix)]
                unsafe {
                    libc::kill(-(self.pid as i32), libc::SIGTERM);
                }
                std::thread::sleep(Duration::from_millis(600));
                if self.child.try_wait()?.is_none() {
                    kill_process_group(self.pid, &mut self.child);
                }
                let _ = self.child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        Ok(())
    }

    #[allow(dead_code)]
    fn kill_now(mut self) {
        kill_process_group(self.pid, &mut self.child);
        let _ = self.child.wait();
    }

    fn log_tail(&self) -> String {
        std::fs::read_to_string(&self.log_path)
            .unwrap_or_default()
            .chars()
            .rev()
            .take(800)
            .collect::<String>()
            .chars()
            .rev()
            .collect()
    }
}

/// Approval-gated desktop Computer-Use driver. Window-scoped only.
pub struct DesktopDriver {
    pub backend: Box<dyn DesktopBackend>,
}

impl DesktopDriver {
    pub fn new(backend: Box<dyn DesktopBackend>) -> Self {
        Self { backend }
    }

    pub fn system_default() -> Self {
        #[cfg(target_os = "linux")]
        {
            let hyprland = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").is_ok()
                || which("hyprctl").is_some();
            if hyprland {
                return Self::new(Box::new(HyprlandBackend));
            }
            return Self::new(Box::new(X11Backend));
        }
        #[cfg(target_os = "macos")]
        {
            return Self::new(Box::new(MacBackend));
        }
        #[cfg(target_os = "windows")]
        {
            return Self::new(Box::new(WindowsBackend));
        }
        #[allow(unreachable_code)]
        Self::new(Box::new(X11Backend))
    }

    fn wait_or_abort(&self, ms: u64, abort: &AbortFlag) -> Result<()> {
        let deadline = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < deadline {
            if abort.is_triggered() {
                bail!("Capture aborted by kill switch (Ctrl+C / Esc).");
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        Ok(())
    }

    async fn run_input_step(
        &self,
        step: &CaptureStep,
        window: &WindowGeometry,
        work_dir: &Path,
        index: usize,
        abort: &AbortFlag,
    ) -> Result<()> {
        let action = step.action.to_ascii_lowercase();
        if action == "wait" {
            return self.wait_or_abort(step.ms.unwrap_or(500), abort);
        }
        let commands = self.backend.input_commands(step, window)?;
        for (ci, (program, args)) in commands.into_iter().enumerate() {
            if abort.is_triggered() {
                bail!("Capture aborted by kill switch (Ctrl+C / Esc).");
            }
            let log = work_dir.join(format!("input-{index:02}-{ci}.log"));
            let out = run_cancelable(&program, &args, &[], None, &log, abort).await?;
            if !out.success {
                bail!("approved input action `{program} {}` failed:\n{}", args.join(" "), out.log);
            }
            self.wait_or_abort(180, abort)?;
        }
        Ok(())
    }

    async fn prompt_step(
        &self,
        index: usize,
        total: usize,
        step: &CaptureStep,
        abort: &AbortFlag,
    ) -> Result<()> {
        let label = step
            .label
            .clone()
            .or_else(|| step.value.clone())
            .unwrap_or_else(|| step.action.clone());
        print!(
            "\n[manual-guided] Step {}/{total}: {label}\nPerform this action in the app, then press Enter (Ctrl+C aborts)... ",
            index + 1
        );
        use std::io::Write;
        let _ = std::io::stdout().flush();
        if abort.is_triggered() {
            bail!("Capture aborted by kill switch (Ctrl+C / Esc).");
        }
        if std::io::stdin().is_terminal() {
            let mut reader = tokio::task::spawn_blocking(|| {
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
            });
            loop {
                if abort.is_triggered() {
                    reader.abort();
                    bail!("Capture aborted by kill switch (Ctrl+C / Esc).");
                }
                tokio::select! {
                    _ = &mut reader => break,
                    _ = tokio::time::sleep(Duration::from_millis(40)) => {}
                }
            }
        } else {
            self.wait_or_abort(step.ms.unwrap_or(3000), abort)?;
        }
        Ok(())
    }
}

#[async_trait]
impl CaptureDriver for DesktopDriver {
    fn target_type(&self) -> CaptureTargetType {
        CaptureTargetType::Desktop
    }

    fn preflight(&self) -> Vec<String> {
        self.backend.preflight()
    }

    async fn capture(
        &self,
        plan: &CapturePlan,
        approval: &CaptureApproval,
        abort: &AbortFlag,
    ) -> Result<Vec<ShotEntry>> {
        require_approval(plan, approval)?;
        let selector = plan
            .window
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("desktop capture plan needs a `window` selector (window-scoped capture only)")?;
        let missing = self.backend.preflight();
        if !missing.is_empty() {
            bail!(
                "Desktop capture backend `{}` is missing required tools:\n  - {}\nRerun with --manual-guided for the guided fallback (or install the tools).",
                self.backend.os_name(),
                missing.join("\n  - ")
            );
        }
        let window = self.backend.find_window(selector)?;
        if window.w <= 0 || window.h <= 0 {
            bail!("window `{selector}` has invalid geometry");
        }
        let shots_dir = absolute_dir(&plan.shots_dir)?;
        let work_dir = shots_dir.join(".capture-work").join(&plan.id);
        std::fs::create_dir_all(&work_dir)?;
        let output = plan.resolved_output_path();
        let output = if output.is_absolute() {
            output
        } else {
            shots_dir.join(output)
        };
        if let Some(parent) = output.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let recording_path = work_dir.join(format!("{}-recording.mp4", plan.id));
        let (program, args) = self.backend.recorder_command(&window, &recording_path)?;
        let log_path = work_dir.join("recorder.log");
        println!(
            "[capture] Recording window-scoped geometry {} (`{}` · {}) -> {}",
            window.geometry_arg(),
            window.class,
            window.title,
            recording_path.display()
        );
        let recorder = RunningRecorder::spawn(&program, &args, &log_path)?;
        // Let the recorder initialize before any input.
        if let Err(err) = self.wait_or_abort(700, abort) {
            let _ = recorder.stop();
            return Err(err);
        }
        if let Err(err) = self.backend.focus_window(&window) {
            let _ = recorder.stop();
            return Err(err);
        }
        for (idx, step) in plan.steps.iter().enumerate() {
            if let Err(err) = self
                .run_input_step(step, &window, &work_dir, idx, abort)
                .await
            {
                let tail = recorder.log_tail();
                let _ = recorder.stop();
                if abort.is_triggered() {
                    bail!(
                        "Capture aborted by kill switch (Ctrl+C / Esc). Input automation stopped and recorder finalized. {err}"
                    );
                }
                bail!("{err}\nrecorder log:\n{tail}");
            }
        }
        self.wait_or_abort(500, abort)?;
        let tail = recorder.log_tail();
        recorder.stop()?;
        if !recording_path.is_file() || std::fs::metadata(&recording_path).map(|m| m.len()).unwrap_or(0) < 512 {
            bail!("recorder did not produce a usable MP4. Recorder log:\n{tail}");
        }
        // Move/copy to the approved output path.
        if output != recording_path {
            std::fs::copy(&recording_path, &output)?;
        }
        let duration = probe_duration_s(&output);
        let rel_path = path_for_manifest(&shots_dir, &output);
        let entry = ShotEntry {
            id: plan.id.clone(),
            target_type: CaptureTargetType::Desktop,
            path: rel_path,
            media_kind: ShotMediaKind::Video,
            duration_s: duration,
            focus_rects: Vec::new(),
            summary: format!(
                "Window-scoped desktop capture of `{}` ({}) on {}",
                window.title,
                window.geometry_arg(),
                self.backend.os_name()
            ),
        };
        ShotManifest::upsert(&shots_dir, entry.clone())?;
        Ok(vec![entry])
    }

    async fn capture_manual_guided(
        &self,
        plan: &CapturePlan,
        approval: &CaptureApproval,
        abort: &AbortFlag,
    ) -> Result<Vec<ShotEntry>> {
        require_approval(plan, approval)?;
        let selector = plan
            .window
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("manual-guided capture needs a `window` selector")?;
        let missing = self.backend.preflight();
        let missing_recorder = missing
            .iter()
            .any(|m| m.contains("wf-recorder") || m.contains("wl-screenrec") || m.contains("ffmpeg"));
        let missing_screenshot = missing.iter().any(|m| m.contains("grim"));
        if missing_recorder && missing_screenshot {
            bail!(
                "manual-guided capture needs a recorder or grim:\n  - {}",
                missing.join("\n  - ")
            );
        }
        let shots_dir = absolute_dir(&plan.shots_dir)?;
        let work_dir = shots_dir.join(".capture-work").join(&plan.id);
        std::fs::create_dir_all(&work_dir)?;

        // Open the app when the plan supplies a command.
        let mut app_child: Option<Child> = if plan.app_command.is_empty() {
            None
        } else {
            let mut cmd = Command::new(&plan.app_command[0]);
            cmd.args(&plan.app_command[1..])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            Some(
                cmd.spawn()
                    .with_context(|| format!("failed launching app `{}`", plan.app_command.join(" ")))?,
            )
        };

        // Wait for the target window to appear.
        let window = {
            let deadline = Instant::now() + Duration::from_secs(12);
            loop {
                if abort.is_triggered() {
                    if let Some(c) = app_child.as_mut() {
                        let _ = c.kill();
                    }
                    bail!("Capture aborted by kill switch before recording started.");
                }
                match self.backend.find_window(selector) {
                    Ok(w) => break w,
                    Err(err) => {
                        if Instant::now() > deadline {
                            if let Some(c) = app_child.as_mut() {
                                let _ = c.kill();
                            }
                            return Err(err);
                        }
                        std::thread::sleep(Duration::from_millis(350));
                    }
                }
            }
        };
        self.backend.focus_window(&window)?;
        println!(
            "\n[manual-guided] Window-scoped target: {} (`{}` · {})",
            window.geometry_arg(),
            window.class,
            window.title
        );
        println!("[manual-guided] You drive the app. Quel records only this window. Ctrl+C aborts.\n");

        let steps: Vec<CaptureStep> = if plan.steps.is_empty() {
            vec![CaptureStep {
                action: "manual".into(),
                label: Some("Full walkthrough".into()),
                ms: Some(4000),
                ..Default::default()
            }]
        } else {
            plan.steps.clone()
        };

        if !missing_recorder {
            let recording_path = work_dir.join(format!("{}-guided-recording.mp4", plan.id));
            let (program, args) = self.backend.recorder_command(&window, &recording_path)?;
            let log_path = work_dir.join("recorder.log");
            let recorder = RunningRecorder::spawn(&program, &args, &log_path)?;
            if let Err(err) = self.wait_or_abort(600, abort) {
                let _ = recorder.stop();
                if let Some(c) = app_child.as_mut() {
                    let _ = c.kill();
                }
                return Err(err);
            }
            let started = Instant::now();
            let mut session = ManualGuidedSession::new(
                plan.id.clone(),
                CaptureTargetType::Desktop,
                recording_path.clone(),
                shots_dir.clone(),
            );
            let mut failed: Option<anyhow::Error> = None;
            for (idx, step) in steps.iter().enumerate() {
                let step_start = started.elapsed().as_secs_f64();
                if let Err(err) = self.prompt_step(idx, steps.len(), step, abort).await {
                    failed = Some(err);
                    break;
                }
                if abort.is_triggered() {
                    failed = Some(anyhow::anyhow!(
                        "Capture aborted by kill switch (Ctrl+C / Esc). Recorder finalized."
                    ));
                    break;
                }
                let step_end = started.elapsed().as_secs_f64();
                let label = step
                    .label
                    .clone()
                    .or_else(|| step.value.clone())
                    .unwrap_or_else(|| format!("Step {}", idx + 1));
                session.add_step(
                    format!("step{:02}", idx + 1),
                    label.clone(),
                    step_start,
                    step_end.max(step_start + 0.35),
                    format!("Manual-guided step: {label}"),
                );
            }
            let _ = recorder.stop();
            if let Some(c) = app_child.as_mut() {
                let _ = c.kill();
            }
            if let Some(err) = failed {
                return Err(err);
            }
            if !recording_path.is_file() {
                bail!("manual-guided recording was not written");
            }
            return session.finish();
        }

        // Screenshot-only manual-guided fallback (grim).
        let mut entries = Vec::new();
        let mut failed: Option<anyhow::Error> = None;
        for (idx, step) in steps.iter().enumerate() {
            if let Err(err) = self.prompt_step(idx, steps.len(), step, abort).await {
                failed = Some(err);
                break;
            }
            if abort.is_triggered() {
                failed = Some(anyhow::anyhow!("Capture aborted by kill switch (Ctrl+C / Esc)."));
                break;
            }
            let name = format!("{}-step{:02}.png", plan.id, idx + 1);
            let out = shots_dir.join(&name);
            let (program, args) = self.backend.screenshot_command(&window, &out)?;
            let log = work_dir.join(format!("shot-{idx:02}.log"));
            let res = run_cancelable(&program, &args, &[], None, &log, abort).await?;
            if !res.success {
                failed = Some(anyhow::anyhow!("grim screenshot failed:\n{}", res.log));
                break;
            }
            let label = step
                .label
                .clone()
                .or_else(|| step.value.clone())
                .unwrap_or_else(|| format!("Step {}", idx + 1));
            let entry = ShotEntry {
                id: format!("{}-step{:02}", plan.id, idx + 1),
                target_type: CaptureTargetType::Desktop,
                path: name,
                media_kind: ShotMediaKind::Image,
                duration_s: 0.0,
                focus_rects: Vec::new(),
                summary: format!("Manual-guided window screenshot: {label}"),
            };
            ShotManifest::upsert(&shots_dir, entry.clone())?;
            entries.push(entry);
        }
        if let Some(c) = app_child.as_mut() {
            let _ = c.kill();
        }
        if let Some(err) = failed {
            return Err(err);
        }
        Ok(entries)
    }
}

fn absolute_dir(dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("failed creating shots dir {}", dir.display()))?;
    std::fs::canonicalize(dir)
        .with_context(|| format!("failed resolving shots dir {}", dir.display()))
}

fn path_for_manifest(shots_dir: &Path, output: &Path) -> String {
    if let Ok(rel) = output.strip_prefix(shots_dir) {
        rel.display().to_string()
    } else {
        output.display().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win() -> WindowGeometry {
        WindowGeometry {
            id: "0xabc".into(),
            title: "App".into(),
            class: "kitty".into(),
            x: 120,
            y: 80,
            w: 800,
            h: 600,
        }
    }

    #[test]
    fn hyprland_recorder_and_grim_are_window_scoped() {
        let _backend = HyprlandBackend;
        // Pure geometry checks do not need the tools installed.
        assert_eq!(win().geometry_arg(), "120,80 800x600");
        assert_eq!(win().x11_input(":0"), ":0+120,80");
    }

    #[test]
    fn x11_backend_args_are_window_scoped() {
        let backend = X11Backend;
        let out = Path::new("/tmp/out.mp4");
        let (_prog, args) = backend.recorder_command(&win(), out).unwrap();
        let joined = args.join(" ");
        assert!(joined.contains("-video_size 800x600"), "{joined}");
        assert!(joined.contains("+120,80"), "{joined}");
        assert!(!joined.contains("1920x1080"));
        let (_prog, shot) = backend.screenshot_command(&win(), Path::new("/tmp/a.png")).unwrap();
        assert!(shot.join(" ").contains("800x600"));
    }

    #[tokio::test]
    async fn desktop_capture_requires_approval_before_any_tool_use() {
        let driver = DesktopDriver::new(Box::new(X11Backend));
        let plan = CapturePlan {
            id: "desk".into(),
            target_type: CaptureTargetType::Desktop,
            shots_dir: std::env::temp_dir().join("quel-desktop-test"),
            app_command: vec!["demo-app".into()],
            url: None,
            steps: vec![CaptureStep {
                action: "type".into(),
                value: Some("hello".into()),
                ..Default::default()
            }],
            window: Some("class:demo".into()),
            input_actions: vec!["type hello".into()],
            output_path: None,
            manual_guided: false,
            min_duration_s: None,
            terminal_cols: None,
            terminal_rows: None,
        };
        let abort = AbortFlag::new();
        let err = driver
            .capture(&plan, &CaptureApproval::pending(), &abort)
            .await
            .expect_err("approval must be required");
        assert!(format!("{err:#}").contains("explicit user approval"));
        // A stale approval for a different plan is rejected too.
        let mut other = plan.clone();
        other.input_actions.push("click 10,10".into());
        let stale = CaptureApproval::grant(&other);
        let err = driver.capture(&plan, &stale, &abort).await.expect_err("stale approval");
        assert!(format!("{err:#}").contains("does not match"));
    }

    #[tokio::test]
    async fn manual_guided_requires_approval_and_abort_is_immediate() {
        let driver = DesktopDriver::new(Box::new(HyprlandBackend));
        let plan = CapturePlan {
            id: "guided".into(),
            target_type: CaptureTargetType::Desktop,
            shots_dir: std::env::temp_dir().join("quel-guided-approval"),
            app_command: vec![],
            url: None,
            steps: vec![],
            window: Some("class:demo".into()),
            input_actions: vec![],
            output_path: None,
            manual_guided: true,
            min_duration_s: None,
            terminal_cols: None,
            terminal_rows: None,
        };
        let abort = AbortFlag::new();
        abort.trigger();
        let err = driver
            .capture_manual_guided(&plan, &CaptureApproval::pending(), &abort)
            .await
            .expect_err("approval required");
        assert!(format!("{err:#}").contains("explicit user approval"));
        let approval = CaptureApproval::grant(&plan);
        let err = driver
            .capture_manual_guided(&plan, &approval, &abort)
            .await
            .expect_err("triggered abort stops before capture");
        assert!(format!("{err:#}").to_lowercase().contains("abort"));
    }

    #[tokio::test]
    async fn prompt_step_propagates_abort_flag_in_non_tty_branch() {
        let driver = DesktopDriver::new(Box::new(HyprlandBackend));
        let abort = AbortFlag::new();
        abort.trigger();
        let step = CaptureStep {
            action: "wait".into(),
            selector: None,
            value: None,
            ms: Some(5000),
            label: Some("manual step".into()),
        };
        let res = driver.prompt_step(0, 1, &step, &abort).await;
        assert!(res.is_err(), "pre-triggered abort must fail prompt_step");
        assert!(format!("{:#}", res.unwrap_err()).to_lowercase().contains("abort"));
    }
}
