//! CLI verbs: `run`, `modes`, `video`, `image`.

use anyhow::{Result, bail};
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;

use crate::tools::{generate_image_tool, generate_video, list_video_modes, run_launch_pack_tool};

pub fn usage() -> &'static str {
    "quel-studio

USAGE:
  quel-studio run --spec <launch_pack.json> [--out <dir>]
  quel-studio mcp [--idle-exit <seconds>]
  quel-studio modes
  quel-studio video [--mode <id>] [--prompt <text>] [--storyboard <path>] [--style-kit <id>] [--mascot-path <path>] [--project-dir <path>] [--out <dir>] [--url <url>]
  quel-studio image --prompt <text> [--provider <id>] [--out <dir>] [--width <n>] [--height <n>] [--aspect-ratio <r>]

Ephemeral CLI: `run` executes one launch pack, writes outputs and manifest.json, then exits.
`modes` prints the 8 video mode blueprints and style kits.
`video` / `image` run a single generation job then exit.
MCP mode: universal stdio JSON-RPC server (Claude Code, Cursor, Quel, OpenCode, Devin).
Stays alive until stdin EOF. Pass --idle-exit <seconds> only if you want a timeout."
}

pub fn parse_idle_exit(args: &[String]) -> Result<Option<Duration>> {
    let mut idle = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--idle-exit" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("missing value for --idle-exit"))?;
                let secs: u64 = raw
                    .parse()
                    .map_err(|_| anyhow::anyhow!("--idle-exit needs a positive integer (seconds)"))?;
                if secs == 0 {
                    bail!("--idle-exit must be greater than 0; omit the flag to stay alive until stdin EOF");
                }
                idle = Some(Duration::from_secs(secs));
            }
            "--help" | "-h" => {}
            other if other.starts_with("--idle-exit=") => {
                let raw = other.trim_start_matches("--idle-exit=");
                let secs: u64 = raw
                    .parse()
                    .map_err(|_| anyhow::anyhow!("--idle-exit needs a positive integer (seconds)"))?;
                if secs == 0 {
                    bail!("--idle-exit must be greater than 0; omit the flag to stay alive until stdin EOF");
                }
                idle = Some(Duration::from_secs(secs));
            }
            other => bail!("unknown mcp flag `{other}`\n\n{}", usage()),
        }
        i += 1;
    }
    Ok(idle)
}

pub async fn run_launch_pack_cmd(args: &[String]) -> Result<()> {
    let mut spec: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spec" => {
                i += 1;
                spec = args.get(i).map(PathBuf::from);
            }
            "--out" => {
                i += 1;
                out = args.get(i).map(PathBuf::from);
            }
            "--help" | "-h" => {
                println!("{}", usage());
                return Ok(());
            }
            other => bail!("unknown flag `{other}`\n\n{}", usage()),
        }
        i += 1;
    }
    let spec = spec.ok_or_else(|| anyhow::anyhow!("missing --spec <launch_pack.json>"))?;
    let mut payload = json!({ "spec": spec.display().to_string() });
    if let Some(out) = out {
        payload["out"] = json!(out.display().to_string());
    }
    let manifest = run_launch_pack_tool(&payload).await?;
    println!("{}", serde_json::to_string_pretty(&manifest)?);
    Ok(())
}

pub fn modes_cmd() -> Result<()> {
    println!("{}", serde_json::to_string_pretty(&list_video_modes())?);
    Ok(())
}

fn take_flag<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<Option<&'a str>> {
    if args[*i] == flag {
        *i += 1;
        let v = args
            .get(*i)
            .ok_or_else(|| anyhow::anyhow!("missing value for {flag}"))?;
        return Ok(Some(v.as_str()));
    }
    let prefix = format!("{flag}=");
    if let Some(rest) = args[*i].strip_prefix(&prefix) {
        return Ok(Some(rest));
    }
    Ok(None)
}

pub async fn video_cmd(args: &[String]) -> Result<()> {
    let mut payload = json!({});
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--help" || args[i] == "-h" {
            println!("{}", usage());
            return Ok(());
        }
        if let Some(v) = take_flag(args, &mut i, "--mode")? {
            payload["mode"] = json!(v);
        } else if let Some(v) = take_flag(args, &mut i, "--prompt")? {
            payload["prompt"] = json!(v);
        } else if let Some(v) = take_flag(args, &mut i, "--storyboard")? {
            payload["storyboard"] = json!(v);
        } else if let Some(v) = take_flag(args, &mut i, "--style-kit")? {
            payload["style_kit"] = json!(v);
        } else if let Some(v) = take_flag(args, &mut i, "--mascot-path")? {
            payload["mascot_path"] = json!(v);
        } else if let Some(v) = take_flag(args, &mut i, "--project-dir")? {
            payload["project_dir"] = json!(v);
        } else if let Some(v) = take_flag(args, &mut i, "--out")? {
            payload["out_dir"] = json!(v);
        } else if let Some(v) = take_flag(args, &mut i, "--url")? {
            payload["url"] = json!(v);
        } else {
            bail!("unknown video flag `{}`\n\n{}", args[i], usage());
        }
        i += 1;
    }
    if payload.get("prompt").is_none() && payload.get("storyboard").is_none() {
        bail!("video needs --prompt <text> or --storyboard <path>");
    }
    let result = generate_video(&payload).await?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

pub async fn image_cmd(args: &[String]) -> Result<()> {
    let mut payload = json!({});
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--help" || args[i] == "-h" {
            println!("{}", usage());
            return Ok(());
        }
        if let Some(v) = take_flag(args, &mut i, "--prompt")? {
            payload["prompt"] = json!(v);
        } else if let Some(v) = take_flag(args, &mut i, "--provider")? {
            payload["provider"] = json!(v);
        } else if let Some(v) = take_flag(args, &mut i, "--out")? {
            payload["out_dir"] = json!(v);
        } else if let Some(v) = take_flag(args, &mut i, "--width")? {
            let n: u64 = v.parse().map_err(|_| anyhow::anyhow!("--width needs an integer"))?;
            payload["width"] = json!(n);
        } else if let Some(v) = take_flag(args, &mut i, "--height")? {
            let n: u64 = v.parse().map_err(|_| anyhow::anyhow!("--height needs an integer"))?;
            payload["height"] = json!(n);
        } else if let Some(v) = take_flag(args, &mut i, "--aspect-ratio")? {
            payload["aspect_ratio"] = json!(v);
        } else {
            bail!("unknown image flag `{}`\n\n{}", args[i], usage());
        }
        i += 1;
    }
    if payload.get("prompt").is_none() {
        bail!("image needs --prompt <text>");
    }
    let result = generate_image_tool(&payload).await?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_exit_is_optional_and_has_no_default() {
        assert_eq!(parse_idle_exit(&[]).unwrap(), None);
        assert_eq!(
            parse_idle_exit(&["--idle-exit".into(), "12".into()]).unwrap(),
            Some(Duration::from_secs(12))
        );
        assert!(parse_idle_exit(&["--idle-exit".into(), "0".into()]).is_err());
        assert!(parse_idle_exit(&["--timeout".into()]).is_err());
    }

    #[test]
    fn usage_keeps_run_spec_and_lists_new_verbs() {
        let text = usage();
        assert!(text.contains("quel-studio run --spec"));
        assert!(text.contains("quel-studio mcp [--idle-exit"));
        assert!(text.contains("quel-studio modes"));
        assert!(text.contains("quel-studio video"));
        assert!(text.contains("quel-studio image"));
        assert!(!text.contains("60 second"));
        assert!(!text.contains("60s"));
    }
}
