//! Shared implementations for the four quel-studio MCP tools / CLI verbs.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

use crate::studio::capture::AbortFlag;
use crate::studio::{
    ImageCredentials, ImageGenOptions, ImageGenProvider, ImageGenRequest, generate_image,
    generate_pollinations_flux_image,
};
use crate::video::brand::StyleKitId;
use crate::video::modes::{all_builtin_blueprints, load_blueprint, resolve_mode_alias};
use crate::video::planner::{
    DirectorLlmConfig, VIDEO_PLANNER_UNAVAILABLE_MSG, detect_git_origin_url,
    execute_director_captures, plan_video_with_llm,
};
use crate::video::product_context::{ProductContextInput, build_product_context};
use crate::video::render::{RenderOptions, render_storyboard};
use crate::video::storyboard::Storyboard;
use crate::video::{auto_repair_storyboard_for_blueprint, video_mode_for_blueprint};

pub const MODE_IDS: &[&str] = &[
    "x-launch",
    "reels-short",
    "landing-loop",
    "youtube-explainer",
    "technical",
    "documentary",
    "changelog",
    "concept",
];

pub const STYLE_KITS: &[&str] = &[
    "swiss-mono",
    "terminal-noir",
    "editorial-concept",
    "editorial-cinema",
    "editorial-warm",
    "mascot-2d",
];

pub const IMAGE_PROVIDERS: &[&str] = &[
    "auto",
    "local_svg",
    "pollinations",
    "cloudflare",
    "cloudflare_workers_ai",
    "huggingface_inference",
    "gemini_nano_banana_3",
    "openai_gpt_image",
    "fal_ai",
    "openrouter_image",
    "manual_shots",
];

pub const TOOL_NAMES: [&str; 4] = [
    "list_video_modes",
    "generate_video",
    "generate_image",
    "run_launch_pack",
];

const TOOL_META: &[(&str, &str)] = &[
    (
        "list_video_modes",
        "List the 8 video mode blueprints and supported style kits.",
    ),
    (
        "generate_video",
        "Plan (optional), capture (optional), and render a video for a mode. Pass prompt and/or storyboard.",
    ),
    (
        "generate_image",
        "Generate an image through the local SVG or BYOK image provider flow.",
    ),
    (
        "run_launch_pack",
        "Run a schema_version 1 launch_pack.json and write outputs plus manifest.json.",
    ),
];

pub fn tool_schemas() -> Vec<Value> {
    TOOL_META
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

pub fn input_schema(name: &str) -> Value {
    match name {
        "list_video_modes" => json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        }),
        "generate_video" => json!({
            "type": "object",
            "properties": {
                "prompt": { "type": "string", "description": "Free-form brief used when storyboard is omitted." },
                "storyboard": {
                    "description": "Inline storyboard object or a path to storyboard.json.",
                    "oneOf": [
                        { "type": "string" },
                        { "type": "object" }
                    ]
                },
                "mode": { "type": "string", "enum": MODE_IDS },
                "style_kit": { "type": "string", "enum": STYLE_KITS },
                "mascot_path": {
                    "type": "string",
                    "description": "Path to a .png, .svg, .jpg, .jpeg, or .webp mascot."
                },
                "project_dir": { "type": "string" },
                "out_dir": { "type": "string" },
                "url": { "type": "string" },
                "llm_endpoint": { "type": "string" },
                "llm_model": { "type": "string" },
                "llm_api_key": { "type": "string" }
            },
            "additionalProperties": false,
            "anyOf": [
                { "required": ["prompt"] },
                { "required": ["storyboard"] }
            ]
        }),
        "generate_image" => json!({
            "type": "object",
            "properties": {
                "prompt": { "type": "string" },
                "provider": { "type": "string", "enum": IMAGE_PROVIDERS },
                "out_dir": { "type": "string" },
                "width": { "type": "integer", "minimum": 1 },
                "height": { "type": "integer", "minimum": 1 },
                "aspect_ratio": { "type": "string" }
            },
            "required": ["prompt"],
            "additionalProperties": false
        }),
        "run_launch_pack" => json!({
            "type": "object",
            "properties": {
                "spec": { "type": "string", "description": "Path to launch_pack.json (schema_version: 1)." },
                "out": { "type": "string", "description": "Output directory. Defaults to .quel/media/studio." }
            },
            "required": ["spec"],
            "additionalProperties": false
        }),
        _ => json!({
            "type": "object",
            "additionalProperties": false
        }),
    }
}

pub async fn call_tool(name: &str, args: &Value) -> Result<Value> {
    match name {
        "list_video_modes" => Ok(list_video_modes()),
        "generate_video" => generate_video(args).await,
        "generate_image" => generate_image_tool(args).await,
        "run_launch_pack" => run_launch_pack_tool(args).await,
        "" => bail!("missing tool name"),
        other => bail!("unknown tool `{other}` (expected list_video_modes, generate_video, generate_image, run_launch_pack)"),
    }
}

pub fn list_video_modes() -> Value {
    let modes: Vec<Value> = all_builtin_blueprints()
        .into_iter()
        .map(|bp| serde_json::to_value(bp).unwrap_or(json!({})))
        .collect();
    json!({
        "modes": modes,
        "style_kits": StyleKitId::ALL.iter().map(|k| k.as_str()).collect::<Vec<_>>(),
    })
}

pub fn arg_path(args: &Value, key: &str) -> Option<PathBuf> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

pub fn arg_str(args: &Value, key: &str) -> Option<String> {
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
            return Ok(Some(
                serde_json::from_str(&raw).context("invalid storyboard.json")?,
            ));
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
        return Ok(Some(
            serde_json::from_value(obj.clone()).context("invalid inline storyboard")?,
        ));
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

async fn resolve_storyboard(
    args: &Value,
    project_dir: &Path,
    mode: crate::video::storyboard::VideoMode,
    blueprint: &crate::video::modes::ModeBlueprint,
) -> Result<(Storyboard, Vec<crate::studio::capture::CapturePlan>)> {
    let url = arg_str(args, "url");
    let mut ctx = build_product_context(&ProductContextInput {
        project_dir: project_dir.to_path_buf(),
        shots_dir: project_dir.join(".quel/media/shots"),
        brand_override: None,
        target_url: url.clone(),
        palette: None,
        extra_metrics: Vec::new(),
    })?;
    if let Some(git_url) = detect_git_origin_url(project_dir) {
        ctx.repo_url = Some(git_url);
    }

    if let Some(mut board) = load_storyboard_arg(args, project_dir)? {
        auto_repair_storyboard_for_blueprint(&mut board, blueprint);
        let errs = crate::video::modes::validate_storyboard_against_blueprint(&board, blueprint);
        if !errs.is_empty() {
            bail!("storyboard failed blueprint validation:\n{}", errs.join("\n"));
        }
        return Ok((board, Vec::new()));
    }

    let prompt = arg_str(args, "prompt").unwrap_or_default();
    if prompt.trim().is_empty() {
        bail!("generate_video needs `prompt` or `storyboard`");
    }

    let llm = llm_from_args(args);
    match plan_video_with_llm(&prompt, mode, project_dir, &ctx, llm.as_ref()).await {
        Ok(plan) => {
            let mut board = plan.storyboard;
            auto_repair_storyboard_for_blueprint(&mut board, blueprint);
            let errs = crate::video::modes::validate_storyboard_against_blueprint(&board, blueprint);
            if !errs.is_empty() {
                bail!("planned storyboard failed validation:\n{}", errs.join("\n"));
            }
            Ok((board, plan.capture_plan))
        }
        Err(err) => {
            bail!(
                "generate_video needs a storyboard.json (or a planner LLM). {err:#} {VIDEO_PLANNER_UNAVAILABLE_MSG}"
            )
        }
    }
}

pub async fn generate_video(args: &Value) -> Result<Value> {
    let project_dir = arg_path(args, "project_dir").unwrap_or_else(|| {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    });
    let mode_raw = arg_str(args, "mode").unwrap_or_else(|| "x-launch".into());
    let (canonical, _) = resolve_mode_alias(&mode_raw);
    let blueprint = load_blueprint(&canonical, Some(&project_dir))?;
    let mode = video_mode_for_blueprint(&blueprint.id);
    let out_dir = arg_path(args, "out_dir").unwrap_or_else(|| project_dir.join(".quel/media/videos"));
    std::fs::create_dir_all(&out_dir)?;

    let (board, capture_plan) = resolve_storyboard(args, &project_dir, mode, &blueprint).await?;

    let mut captured = Vec::new();
    if !capture_plan.is_empty() {
        let abort = AbortFlag::new();
        match execute_director_captures(&capture_plan, &abort).await {
            Ok((shots, pending)) => {
                captured = shots;
                if !pending.is_empty() {
                    eprintln!(
                        "[quel-studio] skipped {} desktop capture(s) that need approval",
                        pending.len()
                    );
                }
            }
            Err(err) => {
                eprintln!("[quel-studio] capture failed (continuing to render): {err:#}");
            }
        }
    }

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
        "captures": captured.len(),
        "mode": blueprint.id,
        "report": report,
    }))
}

pub async fn generate_image_tool(args: &Value) -> Result<Value> {
    let prompt = arg_str(args, "prompt").ok_or_else(|| anyhow::anyhow!("missing `prompt`"))?;
    let provider_raw = arg_str(args, "provider").unwrap_or_else(|| "local_svg".into());
    let out_dir = arg_path(args, "out_dir").unwrap_or_else(|| {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(".quel/media/images")
    });
    std::fs::create_dir_all(&out_dir)?;
    let width = args.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let height = args.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;

    if provider_raw == "pollinations" {
        let res = generate_pollinations_flux_image(
            &prompt,
            if width == 0 { 1280 } else { width },
            if height == 0 { 720 } else { height },
            &out_dir,
        )
        .await?;
        return Ok(json!({
            "path": res.path,
            "model": res.model,
            "caption": res.caption,
            "bytes_written": res.bytes_written,
            "provider": "pollinations",
        }));
    }

    let provider = match provider_raw.as_str() {
        "auto" | "local" | "svg" => ImageGenProvider::LocalSvg,
        "cloudflare" => ImageGenProvider::CloudflareWorkersAi,
        other => ImageGenProvider::from_str_loose(other)
            .ok_or_else(|| anyhow::anyhow!("unknown image provider `{other}`"))?,
    };
    let mut req = ImageGenRequest::new(prompt, out_dir);
    req.width = width;
    req.height = height;
    req.options = ImageGenOptions {
        aspect_ratio: arg_str(args, "aspect_ratio"),
        ..Default::default()
    };
    let creds = ImageCredentials::from_env();
    let result = generate_image(provider, &req, &creds).await?;
    Ok(json!({
        "path": result.path,
        "model": result.model,
        "caption": result.caption,
        "bytes_written": result.bytes_written,
        "provider": provider.key(),
    }))
}

pub async fn run_launch_pack_tool(args: &Value) -> Result<Value> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_exactly_four_named_tools() {
        assert_eq!(TOOL_NAMES.len(), 4);
        let schemas = tool_schemas();
        assert_eq!(schemas.len(), 4);
        let names: Vec<_> = schemas
            .iter()
            .filter_map(|t| t.get("name").and_then(|v| v.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![
                "list_video_modes",
                "generate_video",
                "generate_image",
                "run_launch_pack"
            ]
        );
        for schema in &schemas {
            let input = schema.get("inputSchema").expect("inputSchema");
            assert_eq!(input.get("additionalProperties"), Some(&json!(false)));
        }
    }

    #[test]
    fn list_video_modes_returns_eight_blueprints() {
        let value = list_video_modes();
        let modes = value.get("modes").and_then(|v| v.as_array()).unwrap();
        assert_eq!(modes.len(), 8);
        let kits = value.get("style_kits").and_then(|v| v.as_array()).unwrap();
        assert_eq!(kits.len(), StyleKitId::ALL.len());
    }
}
