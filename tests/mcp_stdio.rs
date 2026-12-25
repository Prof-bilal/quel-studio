//! Automated stdio JSON-RPC coverage for `quel-studio mcp`.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_quel-studio"))
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> Option<std::process::ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            return Some(status);
        }
        if start.elapsed() > timeout {
            return None;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn rpc(
    stdin: &mut impl Write,
    stdout: &mut BufReader<impl std::io::Read>,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    });
    writeln!(stdin, "{}", req).expect("write rpc");
    stdin.flush().expect("flush");
    let mut line = String::new();
    stdout.read_line(&mut line).expect("read rpc");
    assert!(!line.is_empty(), "MCP closed stdout during {method}");
    let parsed: Value = serde_json::from_str(line.trim()).expect("stdout must be JSON-RPC");
    assert_eq!(parsed.get("jsonrpc").and_then(|v| v.as_str()), Some("2.0"));
    parsed
}

#[test]
fn mcp_stdio_jsonrpc_handshake_exposes_exactly_four_tools() {
    let mut child = bin()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn quel-studio mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

    let init = rpc(
        &mut stdin,
        &mut stdout,
        1,
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "quel-studio-test", "version": "0" }
        }),
    );
    assert!(init.get("error").is_none(), "{init}");
    assert_eq!(
        init["result"]["serverInfo"]["name"].as_str(),
        Some("quel-studio")
    );
    assert_eq!(
        init["result"]["protocolVersion"].as_str(),
        Some("2024-11-05")
    );

    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
    )
    .unwrap();
    stdin.flush().unwrap();

    let ping = rpc(&mut stdin, &mut stdout, 2, "ping", json!({}));
    assert!(ping.get("result").is_some(), "{ping}");
    assert!(ping.get("error").is_none(), "{ping}");

    let listed = rpc(&mut stdin, &mut stdout, 3, "tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().expect("tools array");
    let names: Vec<&str> = tools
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
    for tool in tools {
        assert_eq!(
            tool["inputSchema"]["additionalProperties"],
            json!(false),
            "schema must be strict: {tool}"
        );
    }

    let modes = rpc(
        &mut stdin,
        &mut stdout,
        4,
        "tools/call",
        json!({
            "name": "list_video_modes",
            "arguments": {}
        }),
    );
    assert_eq!(modes["result"]["isError"], json!(false), "{modes}");
    let text = modes["result"]["content"][0]["text"]
        .as_str()
        .expect("tool text");
    let body: Value = serde_json::from_str(text).expect("tool body json");
    assert_eq!(body["modes"].as_array().map(|m| m.len()), Some(8));

    drop(stdin);
    let status = wait_with_timeout(&mut child, Duration::from_secs(3)).unwrap_or_else(|| {
        let _ = child.kill();
        panic!("mcp did not exit after stdin EOF");
    });
    assert!(status.success(), "mcp exit {status}");
}

#[test]
fn mcp_stays_alive_without_idle_exit_then_dies_on_eof() {
    let mut child = bin()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        child.try_wait().unwrap().is_none(),
        "mcp exited early; there must be no hardcoded idle timeout"
    );
    drop(child.stdin.take());
    let status = wait_with_timeout(&mut child, Duration::from_secs(3)).unwrap_or_else(|| {
        let _ = child.kill();
        panic!("mcp did not exit after stdin EOF");
    });
    assert!(status.success(), "mcp exit {status}");
}

#[test]
fn mcp_idle_exit_flag_exits_after_silence() {
    let mut child = bin()
        .args(["mcp", "--idle-exit", "1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let _stdin = child.stdin.take();
    let status = wait_with_timeout(&mut child, Duration::from_secs(4)).unwrap_or_else(|| {
        let _ = child.kill();
        panic!("mcp --idle-exit 1 did not exit");
    });
    assert!(status.success(), "idle-exit status {status}");
}

#[test]
fn modes_cli_prints_eight_blueprints() {
    let output = bin().arg("modes").output().expect("modes");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let body: Value = serde_json::from_slice(&output.stdout).expect("modes json");
    assert_eq!(body["modes"].as_array().map(|m| m.len()), Some(8));
    assert!(body["style_kits"].as_array().map(|k| k.len()).unwrap_or(0) >= 4);
}

#[test]
fn run_spec_image_pack_stays_compatible() {
    let tmp = std::env::temp_dir().join(format!(
        "quel-studio-run-{}-{}",
        std::process::id(),
        now_nanos()
    ));
    std::fs::create_dir_all(&tmp).unwrap();
    let spec = tmp.join("launch_pack.json");
    std::fs::write(
        &spec,
        r#"{
            "schema_version": 1,
            "job": "image",
            "prompt": "Dark graphite product card with warm amber accent",
            "title": "Quel Launch",
            "provider": "local_svg",
            "width": 640,
            "height": 360
        }"#,
    )
    .unwrap();
    let out = tmp.join("out");
    let output = bin()
        .args([
            "run",
            "--spec",
            spec.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ])
        .output()
        .expect("run --spec");
    assert!(
        output.status.success(),
        "run --spec failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest: Value = serde_json::from_slice(&output.stdout).expect("manifest json on stdout");
    assert_eq!(manifest["schema_version"], json!(1));
    assert_eq!(manifest["job"], json!("image"));
    assert!(out.join("manifest.json").is_file());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn image_cli_local_svg() {
    let tmp = std::env::temp_dir().join(format!(
        "quel-studio-img-{}-{}",
        std::process::id(),
        now_nanos()
    ));
    let output = bin()
        .args([
            "image",
            "--prompt",
            "Graphite launch card",
            "--provider",
            "local_svg",
            "--out",
            tmp.to_str().unwrap(),
        ])
        .output()
        .expect("image");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let body: Value = serde_json::from_slice(&output.stdout).expect("image json");
    let path = body["path"].as_str().expect("path");
    assert!(std::path::Path::new(path).is_file(), "{path}");
    let _ = std::fs::remove_dir_all(&tmp);
}
