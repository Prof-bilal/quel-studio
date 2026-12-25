use crate::studio::capture::{
    AbortFlag, CaptureApproval, CaptureDriver, CapturePlan, CaptureTargetType, ShotEntry,
    ShotManifest, find_chromium, playwright_node_path, require_approval, run_cancelable,
};
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::Deserialize;
use std::path::{Path, PathBuf};

const WEB_CAPTURE_JS: &str = include_str!("../../../assets/studio/capture/web_capture.mjs");

#[derive(Debug, Deserialize)]
struct WebCaptureResult {
    #[serde(default)]
    shots: Vec<ShotEntry>,
}

/// Playwright-backed WebDriver: 1080p `recordVideo`, keyframe screenshots, and
/// exact DOM bounding boxes (`focus_rects`) for every interacted element.
pub struct WebDriver {
    pub node_bin: String,
}

impl WebDriver {
    pub fn new() -> Self {
        Self {
            node_bin: "node".to_string(),
        }
    }
}

impl Default for WebDriver {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl CaptureDriver for WebDriver {
    fn target_type(&self) -> CaptureTargetType {
        CaptureTargetType::Web
    }

    fn preflight(&self) -> Vec<String> {
        let mut missing = Vec::new();
        if crate::runtime::find_in_path(&self.node_bin).is_none() {
            missing.push("node (required for Playwright WebDriver)".to_string());
        }
        if find_chromium().is_none() {
            missing.push("chromium/chrome (set QUEL_CHROMIUM or install chromium)".to_string());
        }
        if playwright_node_path().is_none() {
            missing.push(
                "playwright node module (install with `npm i -g playwright` or set QUEL_PLAYWRIGHT_NODE_MODULES)"
                    .to_string(),
            );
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
        let url = plan
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("web capture plan needs `url`")?;
        if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file://")) {
            bail!("web capture `url` must start with http://, https://, or file:// (got `{url}`)");
        }
        if abort.is_triggered() {
            bail!("Capture aborted by kill switch before launching Playwright.");
        }
        let shots_dir = absolute_dir(&plan.shots_dir)?;
        let work_dir = shots_dir.join(".capture-work").join(&plan.id);
        std::fs::create_dir_all(&work_dir)?;
        let script_path = work_dir.join("web_capture.mjs");
        std::fs::write(&script_path, WEB_CAPTURE_JS)?;

        // The script receives an absolute shots dir so relative media paths stay stable.
        let mut script_plan = plan.clone();
        script_plan.shots_dir = shots_dir.clone();
        let plan_path = work_dir.join("plan.json");
        std::fs::write(&plan_path, serde_json::to_string_pretty(&script_plan)?)?;
        let result_path = work_dir.join("result.json");
        let log_path = work_dir.join("web_capture.log");

        let mut envs: Vec<(String, String)> = Vec::new();
        if let Some(node_path) = playwright_node_path() {
            let existing = std::env::var("NODE_PATH").unwrap_or_default();
            let merged = if existing.trim().is_empty() {
                node_path
            } else {
                format!("{node_path}:{existing}")
            };
            envs.push(("NODE_PATH".into(), merged));
        }
        if let Some(chromium) = find_chromium() {
            envs.push(("QUEL_CHROMIUM".into(), chromium.display().to_string()));
        }
        let args = vec![
            script_path.display().to_string(),
            plan_path.display().to_string(),
            result_path.display().to_string(),
        ];
        let out = run_cancelable(
            &self.node_bin,
            &args,
            &envs,
            Some(&shots_dir),
            &log_path,
            abort,
        )
        .await?;
        if !out.success {
            bail!(
                "Playwright WebDriver capture failed (exit {:?}):\n{}",
                out.code,
                out.log.chars().rev().take(1600).collect::<String>().chars().rev().collect::<String>()
            );
        }
        let raw = std::fs::read_to_string(&result_path)
            .with_context(|| format!("web capture did not write {}", result_path.display()))?;
        let parsed: WebCaptureResult = serde_json::from_str(&raw)
            .with_context(|| format!("invalid web capture result JSON from {}", result_path.display()))?;
        if parsed.shots.is_empty() {
            bail!("Playwright WebDriver produced no shots for {url}");
        }
        for entry in &parsed.shots {
            ShotManifest::upsert(&shots_dir, entry.clone())?;
        }
        Ok(parsed.shots)
    }
}

fn absolute_dir(dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("failed creating shots dir {}", dir.display()))?;
    std::fs::canonicalize(dir)
        .with_context(|| format!("failed resolving shots dir {}", dir.display()))
}
