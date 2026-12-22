use crate::exec::{BackendError, ExecOutput, ExecRequest, ExecutionBackend};
use async_trait::async_trait;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;

/// Snapshot of local Colab / `uv` bootstrap readiness for 1-click GPU setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColabBootstrapPlan {
    pub has_uv: bool,
    pub has_colab: bool,
    pub install_cmd: (&'static str, Vec<&'static str>),
    pub login_cmd: (&'static str, Vec<&'static str>),
}

impl ColabBootstrapPlan {
    pub fn detect() -> Self {
        let has_uv = crate::runtime::find_in_path("uv").is_some();
        let has_colab = crate::runtime::find_in_path("colab").is_some();
        let install_cmd = if has_uv {
            ("uv", vec!["tool", "install", "google-colab-cli"])
        } else {
            ("pip", vec!["install", "google-colab-cli"])
        };
        Self {
            has_uv,
            has_colab,
            install_cmd,
            login_cmd: ("colab", vec!["login"]),
        }
    }
}

/// 1-click install `google-colab-cli` via `uv tool install google-colab-cli` (or `pip` fallback).
pub async fn bootstrap_install_colab_cli(
    cancel: CancellationToken,
) -> Result<String, BackendError> {
    let plan = ColabBootstrapPlan::detect();
    if plan.has_colab {
        return Ok("google-colab-cli (`colab`) is already installed".into());
    }
    let (bin, args) = plan.install_cmd;
    let mut cmd = Command::new(bin);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd
        .spawn()
        .map_err(|e| BackendError::ExecFailed(format!("failed to launch `{bin}`: {e}")))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut out) = stdout_pipe {
            use tokio::io::AsyncReadExt;
            let _ = out.read_to_string(&mut buf).await;
        }
        buf
    });
    let err_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut err) = stderr_pipe {
            use tokio::io::AsyncReadExt;
            let _ = err.read_to_string(&mut buf).await;
        }
        buf
    });

    let status = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            crate::exec::terminate_process_group(&mut child, Duration::from_millis(500)).await;
            out_task.abort();
            err_task.abort();
            return Err(BackendError::ExecFailed("colab install cancelled".into()));
        }
        st = child.wait() => st.map_err(|e| BackendError::ExecFailed(e.to_string()))?,
    };
    let (_stdout_str, stderr_str) = tokio::join!(out_task, err_task);
    let stderr_str = stderr_str.unwrap_or_default();
    if !status.success() {
        let detail = stderr_str.trim();
        let suffix = if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        };
        return Err(BackendError::ExecFailed(format!(
            "`{bin} {}` exited with {:?}{suffix}",
            args.join(" "),
            status.code()
        )));
    }
    Ok(format!("Installed google-colab-cli via `{bin}`"))
}

/// Live status snapshot for the `/connect colab` wizard.
#[derive(Debug, Clone, Default)]
pub struct ColabStatus {
    pub installed: bool,
    pub authenticated: bool,
    pub usage_summary: String,
    pub active_sessions: Vec<String>,
}

/// Recommended install command for `google-colab-cli` (prefers `uv`, falls back to `pip`).
pub fn colab_install_command() -> (&'static str, Vec<&'static str>) {
    if crate::runtime::find_in_path("uv").is_some() {
        ("uv", vec!["tool", "install", "google-colab-cli"])
    } else {
        ("pip", vec!["install", "google-colab-cli"])
    }
}

/// Interactive browser OAuth2 login command for BYO Colab (`colab login`).
pub fn colab_auth_command() -> (&'static str, Vec<&'static str>) {
    ("colab", vec!["login"])
}

/// Probe local `colab` CLI installation, OAuth status, and active sessions.
pub async fn probe_colab_status() -> ColabStatus {
    if crate::runtime::find_in_path("colab").is_none() {
        return ColabStatus {
            installed: false,
            authenticated: false,
            usage_summary: "google-colab-cli not installed".into(),
            active_sessions: Vec::new(),
        };
    }

    let usage_out = Command::new("colab").arg("usage").output().await;
    let (authenticated, usage_summary) = match usage_out {
        Ok(out) if out.status.success() => {
            let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (
                true,
                if txt.is_empty() {
                    "Authenticated (ready)".into()
                } else {
                    txt.lines().take(2).collect::<Vec<_>>().join(" · ")
                },
            )
        }
        Ok(out) => (
            false,
            format!(
                "Not authenticated ({})",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        ),
        Err(e) => (false, format!("Probe error: {e}")),
    };

    let active_sessions = if authenticated {
        match Command::new("colab").arg("sessions").output().await {
            Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect(),
            _ => Vec::new(),
        }
    } else {
        Vec::new()
    };

    ColabStatus {
        installed: true,
        authenticated,
        usage_summary,
        active_sessions,
    }
}

/// Mandatory 5-minute (300s) idle auto-stop ceiling to prevent burning Google AI Pro CUs.
pub const COLAB_IDLE_STOP_SECS: u64 = 300;

/// ToS-safe BYO Google AI Pro Colab Burst backend (`googlecolab/google-colab-cli`):
/// - Single-VM `Semaphore(1)` burst lane (never 20-agent parallel fan-out).
/// - User owns auth (`colab usage` / `--auth oauth2`); Quel never embeds credentials or keep-alives.
/// - Mandatory 5-minute idle auto-stop watchdog (`colab stop -s <session>`).
pub struct ColabBurst {
    colab_bin: String,
    session_name: String,
    gpu_type: String,
    single_vm_sem: Arc<Semaphore>,
    last_activity: Arc<Mutex<Option<Instant>>>,
    session_active: Arc<AtomicBool>,
}

impl ColabBurst {
    pub fn new(session_name: impl Into<String>, gpu_type: impl Into<String>) -> Self {
        Self {
            colab_bin: "colab".into(),
            session_name: session_name.into(),
            gpu_type: gpu_type.into(),
            single_vm_sem: Arc::new(Semaphore::new(1)),
            last_activity: Arc::new(Mutex::new(None)),
            session_active: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn session_name(&self) -> &str {
        &self.session_name
    }

    pub fn is_session_active(&self) -> bool {
        self.session_active.load(Ordering::SeqCst)
    }

    /// Evaluate whether the 5-minute idle watchdog should terminate the active Colab VM.
    pub async fn should_auto_stop(&self, now: Instant, idle_limit: Duration) -> bool {
        if !self.is_session_active() {
            return false;
        }
        let guard = self.last_activity.lock().await;
        match *guard {
            Some(last) => now.saturating_duration_since(last) >= idle_limit,
            None => false,
        }
    }

    /// Record activity timestamp (used by execute/upload/download and deterministic tests).
    pub async fn mark_active(&self, at: Instant) {
        *self.last_activity.lock().await = Some(at);
        self.session_active.store(true, Ordering::SeqCst);
    }

    /// Execute an ephemeral zero-leak one-shot script (`colab run --gpu <gpu> <script> ...`).
    /// Auto-tears down on exit or cancellation so zero compute units leak.
    pub async fn run_oneshot(
        &self,
        script_path: &str,
        extra_args: &[String],
    ) -> Result<ExecOutput, BackendError> {
        self.run_oneshot_cancellable(script_path, extra_args, CancellationToken::new())
            .await
    }

    /// Execute an ephemeral one-shot GPU job with immediate `CancellationToken` support
    /// and guaranteed session teardown on exit so zero compute units leak.
    pub async fn run_oneshot_cancellable(
        &self,
        script_path: &str,
        extra_args: &[String],
        cancel: CancellationToken,
    ) -> Result<ExecOutput, BackendError> {
        let _permit = self
            .single_vm_sem
            .clone()
            .try_acquire_owned()
            .map_err(|_| BackendError::QuotaExhausted("ColabBurst Semaphore(1) busy".into()))?;
        self.preflight().await?;
        let t0 = Instant::now();
        let mut args = vec![
            "run".to_string(),
            "--gpu".to_string(),
            self.gpu_type.clone(),
            script_path.to_string(),
        ];
        args.extend(extra_args.iter().cloned());

        let mut cmd = Command::new(&self.colab_bin);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);

        let mut child = cmd
            .spawn()
            .map_err(|e| BackendError::ExecFailed(e.to_string()))?;

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let out_task = tokio::spawn(async move {
            let mut buf = String::new();
            if let Some(mut out) = stdout_pipe {
                use tokio::io::AsyncReadExt;
                let _ = out.read_to_string(&mut buf).await;
            }
            buf
        });
        let err_task = tokio::spawn(async move {
            let mut buf = String::new();
            if let Some(mut err) = stderr_pipe {
                use tokio::io::AsyncReadExt;
                let _ = err.read_to_string(&mut buf).await;
            }
            buf
        });

        let status = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                crate::exec::terminate_process_group(&mut child, Duration::from_millis(500)).await;
                out_task.abort();
                err_task.abort();
                let _ = self.shutdown().await;
                return Err(BackendError::ExecFailed("Colab GPU job cancelled (session torn down)".into()));
            }
            res = child.wait() => res.map_err(|e| BackendError::ExecFailed(e.to_string()))?,
        };
        let (out_res, err_res) = tokio::join!(out_task, err_task);
        let stdout = out_res.unwrap_or_default();
        let stderr = err_res.unwrap_or_default();

        // Auto-teardown on exit so zero compute units leak
        let _ = self.shutdown().await;

        Ok(ExecOutput {
            exit_code: status.code().unwrap_or(-1),
            stdout,
            stderr,
            duration: t0.elapsed(),
            backend_id: "colab-oneshot",
        })
    }

    /// Check watchdog and unconditionally stop the Colab VM if idle >= `idle_limit`.
    /// Returns `true` if a stop was triggered.
    pub async fn check_idle_watchdog(&self, now: Instant, idle_limit: Duration) -> bool {
        if self.should_auto_stop(now, idle_limit).await {
            let _ = self.shutdown().await;
            return true;
        }
        false
    }
}

#[async_trait]
impl ExecutionBackend for ColabBurst {
    fn id(&self) -> &'static str {
        "colab-burst"
    }

    async fn preflight(&self) -> Result<(), BackendError> {
        let out = Command::new(&self.colab_bin)
            .arg("usage")
            .output()
            .await
            .map_err(|e| {
                BackendError::AuthRequired(format!(
                    "google-colab-cli (`colab`) not found ({e}). Install via `uv tool install google-colab-cli` and run `colab usage`."
                ))
            })?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(BackendError::AuthRequired(format!(
                "Colab CLI not authenticated: {}",
                err.trim()
            )));
        }
        Ok(())
    }

    async fn execute(&self, req: ExecRequest) -> Result<ExecOutput, BackendError> {
        // Single-VM burst gate (prevents 20-agent fan-out & quota bans)
        let _permit = self
            .single_vm_sem
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                BackendError::QuotaExhausted(
                    "ColabBurst Semaphore(1) busy — route to SshQuelBox or wait".into(),
                )
            })?;

        self.preflight().await?;
        let t0 = Instant::now();

        if !self.is_session_active() {
            let prov = Command::new(&self.colab_bin)
                .args(["new", "-s", &self.session_name, "--gpu", &self.gpu_type])
                .output()
                .await
                .map_err(|e| BackendError::ExecFailed(e.to_string()))?;
            if !prov.status.success() {
                return Err(BackendError::QuotaExhausted(
                    String::from_utf8_lossy(&prov.stderr).trim().to_string(),
                ));
            }
        }

        self.mark_active(Instant::now()).await;

        let remote_cmd = req
            .command
            .iter()
            .map(|a| crate::exec::posix_single_quote(a))
            .collect::<Vec<_>>()
            .join(" ");
        let out = Command::new(&self.colab_bin)
            .args(["ssh", "-s", &self.session_name, "--", &remote_cmd])
            .output()
            .await
            .map_err(|e| BackendError::ExecFailed(e.to_string()))?;

        self.mark_active(Instant::now()).await;

        Ok(ExecOutput {
            exit_code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            duration: t0.elapsed(),
            backend_id: self.id(),
        })
    }

    async fn shutdown(&self) -> Result<(), BackendError> {
        self.session_active.store(false, Ordering::SeqCst);
        *self.last_activity.lock().await = None;
        // Never block watchdog teardown on an interactive `colab login` prompt.
        let _ = tokio::time::timeout(
            Duration::from_secs(5),
            Command::new(&self.colab_bin)
                .args(["stop", "-s", &self.session_name])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .output(),
        )
        .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn idle_watchdog_stops_vm_at_300s() {
        let mut burst = ColabBurst::new("quel-test-burst", "T4");
        // Fake missing CLI: the test must not run real `colab stop` or wait on a login prompt.
        burst.colab_bin = "quel-missing-colab-for-test".into();
        let t0 = Instant::now();
        burst.mark_active(t0).await;
        assert!(burst.is_session_active());

        // At 299s: still active
        assert!(
            !burst
                .check_idle_watchdog(
                    t0 + Duration::from_secs(299),
                    Duration::from_secs(COLAB_IDLE_STOP_SECS)
                )
                .await
        );
        assert!(burst.is_session_active());

        // At 300s: watchdog triggers stop and marks session inactive
        assert!(
            burst
                .check_idle_watchdog(
                    t0 + Duration::from_secs(300),
                    Duration::from_secs(COLAB_IDLE_STOP_SECS)
                )
                .await
        );
        assert!(!burst.is_session_active());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_oneshot_drains_large_stdout_and_stderr_without_pipe_deadlock() {
        // Fake `colab` script that succeeds on `usage` / `stop` and writes >128 KiB to both
        // stdout and stderr on `run` (which deadlocks if child.wait() runs before draining pipes).
        let dir = std::env::temp_dir().join(format!("quel-colab-pipe-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_colab = dir.join("colab");
        let script = r#"#!/bin/sh
if [ "$1" = "usage" ] || [ "$1" = "stop" ]; then
  exit 0
fi
python3 -c 'import sys; sys.stdout.write("A"*140000); sys.stdout.flush(); sys.stderr.write("B"*140000); sys.stderr.flush()'
"#;
        std::fs::write(&fake_colab, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_colab, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut burst = ColabBurst::new("quel-pipe-test", "T4");
        burst.colab_bin = fake_colab.to_string_lossy().into_owned();
        let out = tokio::time::timeout(Duration::from_secs(10), burst.run_oneshot("dummy.py", &[]))
            .await
            .expect("must not deadlock on >64KiB stdout/stderr")
            .unwrap();
        assert_eq!(out.exit_code, 0);
        assert_eq!(out.stdout.len(), 140_000);
        assert_eq!(out.stderr.len(), 140_000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
