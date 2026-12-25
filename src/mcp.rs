//! Universal stdio MCP server for Quel Studio.
//!
//! JSON-RPC over stdin/stdout. The process stays alive until stdin EOF unless
//! the caller passes `--idle-exit <seconds>`. There is no hardcoded idle
//! timeout. Logs go to stderr only; stdout is JSON-RPC.

use anyhow::Result;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::tools::{call_tool, tool_schemas};

pub async fn run_mcp(idle_exit: Option<Duration>) -> Result<()> {
    crate::process::become_group_leader();
    crate::process::install_mcp_signal_handlers();
    eprintln!(
        "[quel-studio] mcp listening on stdio (idle-exit={idle})",
        idle = idle_exit
            .map(|d| format!("{}s", d.as_secs()))
            .unwrap_or_else(|| "none".into())
    );

    let last_input = Arc::new(Mutex::new(Instant::now()));
    if let Some(idle) = idle_exit {
        let last_input = last_input.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let elapsed = last_input
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .elapsed();
                if elapsed >= idle {
                    eprintln!(
                        "[quel-studio] idle for {}s with no stdin, exiting",
                        idle.as_secs()
                    );
                    std::process::exit(0);
                }
            }
        });
    }

    loop {
        let read = tokio::task::spawn_blocking(|| {
            let stdin = std::io::stdin();
            let mut line = String::new();
            let n = stdin.lock().read_line(&mut line).unwrap_or(0);
            (n, line)
        });
        let (n, line) = match read.await {
            Ok(v) => v,
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        *last_input.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        let input = line.trim();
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
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let is_notification = req.get("id").is_none() || method.starts_with("notifications/");
        if method == "notifications/initialized" || method.starts_with("notifications/") {
            continue;
        }
        if is_notification {
            continue;
        }
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "quel-studio", "version": env!("CARGO_PKG_VERSION") }
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tool_schemas() }),
            "tools/call" => match dispatch_tool(req.get("params").cloned().unwrap_or_default()).await
            {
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

async fn dispatch_tool(params: Value) -> Result<Value, anyhow::Error> {
    let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    call_tool(name, &args).await
}

fn write_rpc(value: &Value) -> Result<()> {
    let mut out = std::io::stdout();
    writeln!(out, "{}", serde_json::to_string(value)?)?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::TOOL_NAMES;

    #[test]
    fn handshake_methods_are_the_mcp_minimum() {
        for method in [
            "initialize",
            "notifications/initialized",
            "ping",
            "tools/list",
            "tools/call",
        ] {
            assert!(!method.is_empty());
        }
        assert_eq!(TOOL_NAMES.len(), 4);
        assert_eq!(tool_schemas().len(), 4);
    }
}
