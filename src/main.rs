use anyhow::{Result, bail};
use std::path::PathBuf;

fn usage() -> &'static str {
    "quel-studio\n\nUSAGE:\n  quel-studio run --spec <launch_pack.json> --out <dir>\n  quel-studio mcp\n\nEphemeral CLI: runs one launch pack, writes outputs and manifest.json, then exits.\nMCP mode: universal stdio JSON-RPC server (Claude Code, Cursor, Quel, OpenCode, Devin). Exits after 60 seconds idle."
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => run_cli(&args[1..]).await,
        Some("mcp") => quel_studio::mcp::run_mcp().await,
        Some("--help") | Some("-h") | None => {
            println!("{}", usage());
            Ok(())
        }
        Some(other) => bail!("unknown command `{other}`\n\n{}", usage()),
    }
}

async fn run_cli(args: &[String]) -> Result<()> {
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
    let out = out.unwrap_or_else(quel_studio::launch_pack::default_out_dir);
    let manifest = quel_studio::launch_pack::run_pack(&spec, &out).await?;
    println!("{}", serde_json::to_string_pretty(&manifest)?);
    Ok(())
}
