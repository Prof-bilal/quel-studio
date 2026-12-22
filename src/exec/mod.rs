pub mod colab;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub fn posix_single_quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\\''"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecRequest {
    pub command: Vec<String>,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone)]
pub struct ExecOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration: Duration,
    pub backend_id: &'static str,
}

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("sandbox unavailable (fail-closed): {0}")]
    SandboxUnavailable(String),
    #[error("auth required: {0}")]
    AuthRequired(String),
    #[error("quota/concurrency exhausted: {0}")]
    QuotaExhausted(String),
    #[error("execution failed: {0}")]
    ExecFailed(String),
    #[error("timeout after {0:?}")]
    Timeout(Duration),
}

pub async fn terminate_process_group(child: &mut tokio::process::Child, _grace: Duration) {
    let _ = child.start_kill();
    let _ = child.wait().await;
}

#[async_trait]
pub trait ExecutionBackend: Send + Sync {
    fn id(&self) -> &'static str;
    async fn preflight(&self) -> Result<(), BackendError>;
    async fn execute(&self, req: ExecRequest) -> Result<ExecOutput, BackendError>;
    async fn shutdown(&self) -> Result<(), BackendError>;
}
