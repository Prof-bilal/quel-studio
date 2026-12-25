//! Universal stdio MCP server for Quel Studio.
//!
//! Any client (Quel, Claude Code, Cursor, OpenCode, Devin) can connect with
//! `quel-studio mcp`. The process exits after 60 seconds with no stdin input.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::studio::capture::{
    AbortFlag, CaptureApproval, CapturePlan, CaptureTargetType, ShotManifest, driver_for,
};
use crate::studio::{
    ImageCredentials, ImageGenOptions, ImageGenProvider, ImageGenRequest, generate_image,
};
use crate::video::brand::StyleKitId;
use crate::video::critic::CriticReport;
use crate::video::modes::{all_builtin_blueprints, load_blueprint, resolve_mode_alias};
use crate::video::planner::{
    DirectorLlmConfig, VIDEO_PLANNER_UNAVAILABLE_MSG, detect_git_origin_url, plan_video_with_llm,
};
use crate::video::product_context::{ProductContextInput, build_product_context};
use crate::video::render::{RenderOptions, render_storyboard};
use crate::video::storyboard::Storyboard;
use crate::video::{auto_repair_storyboard_for_blueprint, video_mode_for_blueprint};

pub const MCP_IDLE_SECS: u64 = 60;

const TOOLS: &[(&str, &str)] = &[
    (
        "studio_list_modes",
        "Return all 8 video mode blueprints and supported style kits.",
    ),
    (
        "studio_plan_storyboard",
        "Ground a repo/URL/prompt and return a validated storyboard plus capture plan.",
    ),
    (
        "studio_capture_app",
        "Run pty_driver.py or web_capture.mjs. Failures are returned as readable errors (never swallowed).",
    ),
    (
        "studio_render_video",
        "Render a storyboard/prompt to MP4/WebM with mode, style_kit, and optional mascot_path.",
    ),
    (
        "studio_generate_image",
        "Generate an image through the existing local/BYOK image provider flow.",
    ),
    (
        "studio_critic_report",
        "Return a QA/critic verdict and overlay paths from critic_report.json.",
    ),
    (
        "run_launch_pack",
        "Run a schema_version 1 launch_pack.json and write outputs plus manifest.json.",
    ),
];

pub async fn run_mcp() -> Result<()> {
    loop {
        let read = tokio::task::spawn_blocking(|| {
            let stdin = std::io::stdin();
            let mut line = String::new();
            let n = stdin.lock().read_line(&mut line).unwrap_or(0);
            (n, line)
        });
        let (n, input) = match tokio::time::timeout(Duration::from_secs(MCP_IDLE_SECS), read).await {
            Ok(Ok(v)) => v,
            Ok(Err(_)) => break,
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        let input = input.trim();
        if input.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(input) {
            Ok(v) => v,
            Err(err) => {
                write_rpc(&json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": format!("parse error: {err}") }
                }))?;
                continue;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        if method == "notifications/initialized" || method == "notifications/cancelled" {
            continue;
        }
        let is_notification = req.get("id").is_none() && method.starts_with("notifications/");
        if is_notification {
            continue;
        }
        let result = match method {
            "initialize" => json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "quel-studio", "version": env!("CARGO_PKG_VERSION") }
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tool_schemas() }),
            "tools/call" => match call_tool(req.get("params").cloned().unwrap_or_default()).await {
                Ok(value) => json!({
                    "content": [{ "type": "text", "text": serde_json::to_string_pretty(&value)? }],
                    "isError": false
                }),
                Err(err) => json!({
                    "content": [{ "type": "text", "text": format!("{err:#}") }],
                    "isError": true
                }),
            },
            other => {
                write_rpc(&json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": format!("Method not found: {other}") }
                }))?;
                continue;
            }
        };
        write_rpc(&json!({ "jsonrpc": "2.0", "id": id, "result": result }))?;
    }
    Ok(())
}

fn write_rpc(value: &Value) -> Result<()> {
    let mut out = std::io::stdout();
    writeln!(out, "{}", serde_json::to_string(value)?)?;
    out.flush()?;
    Ok(())
}

fn tool_schemas() -> Vec<Value> {
    TOOLS
        .iter()
        .map(|(name, description)| {
            json!({
                "name": name,
                "description": description,
                "inputSchema": input_schema(name)
            })
        })
        .collect()
}

fn input_schema(name: &str) -> Value {
    match name {
        "studio_list_modes" => json!({ "type": "object", "properties": {} }),
        "studio_plan_storyboard" => json!({
            "type": "object",
            "properties": {
                "prompt": { "type": "string" },
                "mode": { "type": "string" },
                "project_dir": { "type": "string" },
                "url": { "type": "string" },
                "storyboard": { "description": "Inline storyboard JSON or a path to storyboard.json" },
                "llm_endpoint": { "type": "string" },
                "llm_model": { "type": "string" },
                "llm_api_key": { "type": "string" }
            }
        }),
        "studio_capture_app" => json!({
            "type": "object",
            "properties": {
                "target_type": { "type": "string", "enum": ["terminal", "web", "desktop"] },
                "app_command": { "type": "array", "items": { "type": "string" } },
                "url": { "type": "string" },
                "shots_dir": { "type": "string" },
                "id": { "type": "string" },
                "steps": { "type": "array" },
                "min_duration_s": { "type": "number" },
                "capture_plan": { "type": "object" }
            }
        }),
        "studio_render_video" => json!({
            "type": "object",
            "properties": {
                "storyboard": { "description": "Inline storyboard JSON or a path to storyboard.json" },
                "prompt": { "type": "string" },
                "mode": { "type": "string" },
                "style_kit": { "type": "string" },
                "mascot_path": { "type": "string", "description": ".png / .svg / .jpg / .jpeg / .webp" },
                "project_dir": { "type": "string" },
                "out_dir": { "type": "string" }
            }
        }),
        "studio_generate_image" => json!({
            "type": "object",
            "properties": {
                "prompt": { "type": "string" },
                "provider": { "type": "string" },
                "out_dir": { "type": "string" },
                "width": { "type": "integer" },
                "height": { "type": "integer" },
                "aspect_ratio": { "type": "string" }
            },
            "required": ["prompt"]
        }),
        "studio_critic_report" => json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Path to critic_report.json or an output directory" }
            },
            "required": ["path"]
        }),
        "run_launch_pack" => json!({
            "type": "object",
            "properties": {
                "spec": { "type": "string" },
                "out": { "type": "string" }
            },
            "required": ["spec"]
        }),
        _ => json!({ "type": "object" }),
    }
}

async fn call_tool(params: Value) -> Result<Value> {
    let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    match name {
        "studio_list_modes" => Ok(list_modes()),
        "studio_plan_storyboard" => plan_storyboard(&args).await,
        "studio_capture_app" => capture_app(&args).await,
        "studio_render_video" => render_video(&args).await,
        "studio_generate_image" => generate_image_tool(&args).await,
        "studio_critic_report" => critic_report(&args),
        "run_launch_pack" => {
            let spec = args
                .get("spec")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing `spec`"))?;
            let out = args
                .get("out")
                .and_then(|v| v.as_str())
                .map(PathBuf::from)
                .unwrap_or_else(crate::launch_pack::default_out_dir);
            let manifest = crate::launch_pack::run_pack(Path::new(spec), &out).await?;
            Ok(serde_json::to_value(manifest)?)
        }
        "" => bail!("missing tool name"),
        other => bail!("unknown tool `{other}`"),
    }
}

fn list_modes() -> Value {
    let modes: Vec<Value> = all_builtin_blueprints()
        .into_iter()
        .map(|bp| serde_json::to_value(bp).unwrap_or(json!({})))
        .collect();
    json!({
        "modes": modes,
        "style_kits": StyleKitId::ALL.iter().map(|k| k.as_str()).collect::<Vec<_>>(),
    })
}

fn arg_path(args: &Value, key: &str) -> Option<PathBuf> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn load_storyboard_arg(args: &Value, project_dir: &Path) -> Result<Option<Storyboard>> {
    if let Some(path) = arg_path(args, "storyboard").or_else(|| arg_path(args, "storyboard_path")) {
        if path.is_file() {
            let raw = std::fs::read_to_string(&path)
                .with_context(|| format!("cannot read storyboard {}", path.display()))?;
            return Ok(Some(serde_json::from_str(&raw).context("invalid storyboard.json")?));
        }
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            let candidate = project_dir.join(&path);
            if candidate.is_file() {
                let raw = std::fs::read_to_string(&candidate)?;
                return Ok(Some(serde_json::from_str(&raw)?));
            }
        }
    }
    if let Some(obj) = args.get("storyboard").filter(|v| v.is_object()) {
        return Ok(Some(serde_json::from_value(obj.clone()).context("invalid inline storyboard")?));
    }
    Ok(None)
}

fn llm_from_args(args: &Value) -> Option<DirectorLlmConfig> {
    let endpoint = arg_str(args, "llm_endpoint")
        .or_else(|| std::env::var("QUEL_STUDIO_LLM_ENDPOINT").ok())
        .or_else(|| std::env::var("OPENAI_BASE_URL").ok());
    let model = arg_str(args, "llm_model")
        .or_else(|| std::env::var("QUEL_STUDIO_LLM_MODEL").ok())
        .or_else(|| std::env::var("OPENAI_MODEL").ok());
    let api_key = arg_str(args, "llm_api_key")
        .or_else(|| std::env::var("QUEL_STUDIO_LLM_API_KEY").ok())
        .or_else(|| std::env::var("OPENAI_API_KEY").ok())
        .or_else(|| std::env::var("GEMINI_API_KEY").ok());
    match (endpoint, model) {
        (Some(endpoint), Some(model)) => Some(DirectorLlmConfig {
            endpoint,
            api_key,
            model,
        }),
        _ => None,
    }
}

async fn plan_storyboard(args: &Value) -> Result<Value> {
    let project_dir = arg_path(args, "project_dir").unwrap_or_else(|| {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    });
    let mode_raw = arg_str(args, "mode").unwrap_or_else(|| "x-launch".into());
    let (canonical, _) = resolve_mode_alias(&mode_raw);
    let blueprint = load_blueprint(&canonical, Some(&project_dir))?;
    let mode = video_mode_for_blueprint(&blueprint.id);
    let prompt = arg_str(args, "prompt").unwrap_or_default();
    let url = arg_str(args, "url");
    let mut ctx = build_product_context(&ProductContextInput {
        project_dir: project_dir.clone(),
        shots_dir: project_dir.join(".quel/media/shots"),
        brand_override: None,
        target_url: url.clone(),
        palette: None,
        extra_metrics: Vec::new(),
    })?;
    if let Some(git_url) = detect_git_origin_url(&project_dir) {
        ctx.repo_url = Some(git_url);
    }

    if let Some(mut board) = load_storyboard_arg(args, &project_dir)? {
        auto_repair_storyboard_for_blueprint(&mut board, &blueprint);
        let errs = crate::video::modes::validate_storyboard_against_blueprint(&board, &blueprint);
        if !errs.is_empty() {
            bail!("storyboard failed blueprint validation:\n{}", errs.join("\n"));
        }
        return Ok(json!({
            "mode": blueprint.id,
            "blueprint": blueprint,
            "product_context": ctx,
            "storyboard": board,
            "capture_plan": []
        }));
    }

    if prompt.trim().is_empty() {
        bail!("studio_plan_storyboard needs `prompt` or `storyboard`");
    }

    let llm = llm_from_args(args);
    match plan_video_with_llm(&prompt, mode, &project_dir, &ctx, llm.as_ref()).await {
        Ok(plan) => {
            let mut board = plan.storyboard;
            auto_repair_storyboard_for_blueprint(&mut board, &blueprint);
            let errs = crate::video::modes::validate_storyboard_against_blueprint(&board, &blueprint);
            if !errs.is_empty() {
                bail!("planned storyboard failed validation:\n{}", errs.join("\n"));
            }
            Ok(json!({
                "mode": blueprint.id,
                "blueprint": blueprint,
                "product_context": ctx,
                "storyboard": board,
                "capture_plan": plan.capture_plan
            }))
        }
        Err(err) => {
            Ok(json!({
                "mode": blueprint.id,
                "blueprint": blueprint,
                "product_context": ctx,
                "planner_error": format!("{err:#}"),
                "hint": VIDEO_PLANNER_UNAVAILABLE_MSG,
                "storyboard": null,
                "capture_plan": []
            }))
        }
    }
}

fn parse_target_type(raw: &str) -> Result<CaptureTargetType> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "terminal" | "pty" | "cli" => Ok(CaptureTargetType::Terminal),
        "web" | "browser" | "playwright" => Ok(CaptureTargetType::Web),
        "desktop" => Ok(CaptureTargetType::Desktop),
        other => bail!("unsupported capture target_type `{other}` (expected terminal, web, desktop)"),
    }
}

async fn capture_app(args: &Value) -> Result<Value> {
    let mut plan: CapturePlan = if let Some(obj) = args.get("capture_plan").filter(|v| v.is_object()) {
        serde_json::from_value(obj.clone()).context("invalid capture_plan")?
    } else {
        CapturePlan {
            id: arg_str(args, "id").unwrap_or_else(|| "shot-1".into()),
            target_type: parse_target_type(&arg_str(args, "target_type").unwrap_or_else(|| "terminal".into()))?,
            shots_dir: arg_path(args, "shots_dir").unwrap_or_else(|| PathBuf::from(".quel/video/shots")),
            app_command: args
                .get("app_command")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            url: arg_str(args, "url"),
            steps: args
                .get("steps")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            window: arg_str(args, "window"),
            input_actions: Vec::new(),
            output_path: arg_str(args, "output_path"),
            manual_guided: false,
            min_duration_s: args.get("min_duration_s").and_then(|v| v.as_f64()),
            terminal_cols: None,
            terminal_rows: None,
        }
    };
    if plan.shots_dir.as_os_str().is_empty() {
        plan.shots_dir = PathBuf::from(".quel/video/shots");
    }
    std::fs::create_dir_all(&plan.shots_dir)
        .with_context(|| format!("cannot create shots dir {}", plan.shots_dir.display()))?;
    let abort = AbortFlag::new();
    let approval = CaptureApproval::grant(&plan);
    let driver = driver_for(plan.target_type);
    let missing = driver.preflight();
    if !missing.is_empty() {
        bail!(
            "{} capture preflight failed for `{}`: missing {}",
            plan.target_type.as_str(),
            plan.id,
            missing.join(", ")
        );
    }
    let entries = driver
        .capture(&plan, &approval, &abort)
        .await
        .with_context(|| {
            format!(
                "{} capture `{}` failed (driver errors are never swallowed)",
                plan.target_type.as_str(),
                plan.id
            )
        })?;
    let manifest = ShotManifest::load(&plan.shots_dir);
    Ok(json!({
        "shots_dir": plan.shots_dir,
        "shots": entries,
        "manifest": manifest,
    }))
}

fn validate_mascot_path(raw: &str) -> Result<PathBuf> {
    let path = PathBuf::from(raw.trim());
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "png" | "svg" | "jpg" | "jpeg" | "webp") {
        bail!("mascot_path must be .png, .svg, .jpg, .jpeg, or .webp (got `{ext}`)");
    }
    if !path.is_file() {
        bail!("mascot_path does not exist: {}", path.display());
    }
    Ok(path)
}

async fn render_video(args: &Value) -> Result<Value> {
    let project_dir = arg_path(args, "project_dir").unwrap_or_else(|| {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    });
    let mode_raw = arg_str(args, "mode").unwrap_or_else(|| "x-launch".into());
    let (canonical, _) = resolve_mode_alias(&mode_raw);
    let blueprint = load_blueprint(&canonical, Some(&project_dir))?;
    let mode = video_mode_for_blueprint(&blueprint.id);
    let out_dir = arg_path(args, "out_dir").unwrap_or_else(|| project_dir.join(".quel/media/videos"));
    std::fs::create_dir_all(&out_dir)?;

    let board = if let Some(board) = load_storyboard_arg(args, &project_dir)? {
        board
    } else {
        let planned = plan_storyboard(args).await?;
        planned
            .get("storyboard")
            .cloned()
            .filter(|v| !v.is_null())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "studio_render_video needs a storyboard.json (or a planner LLM). {}",
                    planned
                        .get("planner_error")
                        .and_then(|v| v.as_str())
                        .unwrap_or(VIDEO_PLANNER_UNAVAILABLE_MSG)
                )
            })
            .and_then(|v| serde_json::from_value(v).context("planner returned an invalid storyboard"))?
    };

    let storyboard_path = out_dir.join("storyboard.json");
    std::fs::write(&storyboard_path, serde_json::to_string_pretty(&board)?)?;

    let mascot_path = match arg_str(args, "mascot_path") {
        Some(raw) => Some(validate_mascot_path(&raw)?),
        None => None,
    };
    let style_kit = arg_str(args, "style_kit");
    let options = RenderOptions {
        project_dir: project_dir.clone(),
        out_dir: Some(out_dir.clone()),
        mode: Some(mode),
        blueprint_id: Some(blueprint.id.clone()),
        style_kit,
        mascot_path,
        image_credentials: ImageCredentials::from_env(),
        ..Default::default()
    };
    let report = render_storyboard(&storyboard_path, options).await?;
    let critic_path = out_dir.join("critic_report.json");
    let webm = PathBuf::from(&report.output_mp4).with_extension("webm");
    Ok(json!({
        "output": report.output_mp4,
        "webm": webm.is_file().then_some(webm),
        "critic_report": critic_path.is_file().then_some(critic_path),
        "report": report,
    }))
}

async fn generate_image_tool(args: &Value) -> Result<Value> {
    let prompt = arg_str(args, "prompt").ok_or_else(|| anyhow::anyhow!("missing `prompt`"))?;
    let provider = arg_str(args, "provider")
        .and_then(|s| ImageGenProvider::from_str_loose(&s))
        .unwrap_or(ImageGenProvider::LocalSvg);
    let out_dir = arg_path(args, "out_dir").unwrap_or_else(|| {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(".quel/media/images")
    });
    let mut req = ImageGenRequest::new(prompt, out_dir);
    req.width = args.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    req.height = args.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    req.options = ImageGenOptions {
        aspect_ratio: arg_str(args, "aspect_ratio"),
        ..Default::default()
    };
    let mut creds = ImageCredentials::from_env();
    creds.overlay(&ImageCredentials {
        cloudflare_account_id: arg_str(args, "cloudflare_account_id"),
        cloudflare_api_token: arg_str(args, "cloudflare_api_token"),
        hf_token: arg_str(args, "hf_token"),
        gemini_api_key: arg_str(args, "gemini_api_key"),
        openai_api_key: arg_str(args, "openai_api_key"),
        fal_api_key: arg_str(args, "fal_api_key"),
        openrouter_api_key: arg_str(args, "openrouter_api_key"),
    });
    let result = generate_image(provider, &req, &creds).await?;
    Ok(json!({
        "path": result.path,
        "model": result.model,
        "caption": result.caption,
        "bytes_written": result.bytes_written,
        "provider": provider.key(),
    }))
}

fn critic_report(args: &Value) -> Result<Value> {
    let path = arg_path(args, "path").ok_or_else(|| anyhow::anyhow!("missing `path`"))?;
    let file = if path.is_dir() {
        path.join("critic_report.json")
    } else {
        path
    };
    let raw = std::fs::read_to_string(&file)
        .with_context(|| format!("cannot read critic report {}", file.display()))?;
    let report: CriticReport = serde_json::from_str(&raw).context("invalid critic_report.json")?;
    Ok(json!({
        "path": file,
        "passed": report.passed,
        "verdict": report.verdict,
        "issues": report.issues,
        "overlay_paths": report.overlay_paths,
        "contact_sheet_path": report.contact_sheet_path,
        "retries_used": report.retries_used,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_list_covers_required_studio_tools() {
        let names: Vec<_> = TOOLS.iter().map(|(n, _)| *n).collect();
        for required in [
            "studio_list_modes",
            "studio_plan_storyboard",
            "studio_capture_app",
            "studio_render_video",
            "studio_generate_image",
            "studio_critic_report",
        ] {
            assert!(names.contains(&required), "missing {required}");
        }
        assert_eq!(tool_schemas().len(), TOOLS.len());
    }
}
