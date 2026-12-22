use anyhow::{Result, bail};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct WardenPolicySpec {
    pub command: Vec<String>,
    pub read_paths: Vec<PathBuf>,
    pub write_paths: Vec<PathBuf>,
    pub mask_secrets: bool,
    pub mask_paths: Vec<PathBuf>,
    pub allow_hosts: Vec<String>,
    pub allow_env: Vec<String>,
    pub run_shell: bool,
    pub memory_mb: u32,
    pub timeout_s: u64,
}

impl WardenPolicySpec {
    pub fn sanitize_mount_paths(&mut self) {}
}

#[derive(Debug, Clone)]
pub struct WardenExecResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Default)]
pub struct WardenRunner;

impl WardenRunner {
    pub fn default_runner() -> Self {
        Self
    }

    pub async fn run_sandboxed(
        &self,
        _run_id: &str,
        spec: &WardenPolicySpec,
    ) -> Result<WardenExecResult> {
        let Some((bin, args)) = spec.command.split_first() else {
            bail!("empty command");
        };
        let mut cmd = tokio::process::Command::new(bin);
        cmd.args(args);
        for key in ["PATH", "HOME", "TERM"] {
            if spec.allow_env.iter().any(|k| k == key)
                && let Ok(val) = std::env::var(key)
            {
                cmd.env(key, val);
            }
        }
        let out = tokio::time::timeout(
            std::time::Duration::from_secs(spec.timeout_s.max(1)),
            cmd.output(),
        )
        .await
        .map_err(|_| anyhow::anyhow!("command timed out"))??;
        Ok(WardenExecResult {
            exit_code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}
