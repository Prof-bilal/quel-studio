use anyhow::{Result, bail};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

fn usage() -> &'static str {
    "quel-studio\n\nUSAGE:\n  quel-studio run --spec <launch_pack.json> --out <dir>\n  quel-studio mcp\n\nEphemeral CLI: runs one launch pack, writes outputs and manifest.json, then exits.\nMCP mode: stdio JSON-RPC server that exits after 60 seconds idle."
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => run_cli(&args[1..]).await,
        Some("mcp") => run_mcp().await,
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

async fn run_mcp() -> Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        let read = tokio::task::spawn_blocking({
            let mut line = String::new();
            let stdin = std::io::stdin();
            move || {
                let n = stdin.lock().read_line(&mut line).unwrap_or(0);
                (n, line)
            }
        });
        let (n, input) = match tokio::time::timeout(Duration::from_secs(60), read).await {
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
        let req: serde_json::Value = match serde_json::from_str(input) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let id = req.get("id").cloned().unwrap_or(serde_json::Value::Null);
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let result = match method {
            "initialize" => serde_json::json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "quel-studio", "version": env!("CARGO_PKG_VERSION") }
            }),
            "tools/list" => serde_json::json!({
                "tools": [{
                    "name": "run_launch_pack",
                    "description": "Run a schema_version 1 launch_pack.json and write outputs plus manifest.json.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "spec": { "type": "string" },
                            "out": { "type": "string" }
                        },
                        "required": ["spec", "out"]
                    }
                }]
            }),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or_default();
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if name != "run_launch_pack" {
                    serde_json::json!({"content":[{"type":"text","text":"unknown tool"}],"isError":true})
                } else {
                    let args = params.get("arguments").cloned().unwrap_or_default();
                    let spec = args.get("spec").and_then(|v| v.as_str()).unwrap_or("");
                    let out = args.get("out").and_then(|v| v.as_str()).unwrap_or("");
                    match quel_studio::launch_pack::run_pack(
                        std::path::Path::new(spec),
                        std::path::Path::new(out),
                    )
                    .await
                    {
                        Ok(manifest) => serde_json::json!({
                            "content": [{"type": "text", "text": serde_json::to_string(&manifest)?}],
                            "isError": false
                        }),
                        Err(err) => serde_json::json!({
                            "content": [{"type": "text", "text": format!("{err:#}")}],
                            "isError": true
                        }),
                    }
                }
            }
            "notifications/initialized" => continue,
            _ => serde_json::json!({}),
        };
        let resp = serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result });
        let mut out = std::io::stdout();
        writeln!(out, "{}", serde_json::to_string(&resp)?)?;
        out.flush()?;
    }
    Ok(())
}
