# quel-studio

Standalone on-demand media, video, and marketing studio companion for Quel.

`quel-studio` uses **zero RAM when idle**. Quel, Claude Code, Cursor, OpenCode, Devin, and any other MCP client talk to it over stdio and only spawn it for an explicit studio action.

## CLI

```bash
quel-studio run --spec launch_pack.json --out ./out
quel-studio modes
quel-studio video --mode x-launch --prompt "Ship the launch reel" --out ./out
quel-studio image --prompt "Dark graphite product card" --provider local_svg --out ./out
quel-studio mcp
quel-studio mcp --idle-exit 120
```

`run --spec` is the original ephemeral launch-pack command: one image or video job, writes outputs and `manifest.json`, then exits. It stays 100% compatible.

| Command | Purpose |
| --- | --- |
| `run --spec <file> [--out <dir>]` | `schema_version: 1` launch pack |
| `modes` | Print the 8 video mode blueprints and style kits |
| `video` | Generate a video (`--prompt` and/or `--storyboard`) |
| `image --prompt <text>` | Generate an image (local SVG or BYOK provider) |
| `mcp [--idle-exit <seconds>]` | Universal stdio JSON-RPC MCP server |

## Universal stdio MCP

```bash
quel-studio mcp
```

JSON-RPC over stdin/stdout. **Stdout is JSON-RPC only.** Logs go to stderr.

The process stays alive until the client closes stdin (EOF). There is **no 60s hardcoded idle timeout**. Pass `--idle-exit <seconds>` only if you want the server to exit after a period with no stdin input.

Supported methods: `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`. SIGINT/SIGTERM kill ffmpeg/capture child trees and then exit.

### Tools

Exactly four tools (not a nine-tool grab bag). Schemas are strict (`additionalProperties: false`).

| Tool | Purpose |
| --- | --- |
| `list_video_modes` | All 8 mode blueprints and style kits |
| `generate_video` | Plan (optional), capture (optional), and render MP4/WebM for a mode |
| `generate_image` | Local SVG or BYOK image providers |
| `run_launch_pack` | `schema_version: 1` launch pack (`spec` required, `out` optional) |

`run_launch_pack` keeps the original `spec` / `out` contract.

## Connect to Any AI CLI

Install the binary on `PATH` or `~/.local/bin`. A sibling `../quel-studio/target/release/quel-studio` also works for local Quel checkouts. Do not add `--idle-exit` unless you want the helper to die while the client is still connected.

**Quel** (`mcp_mux` lazy stdio — not started on boot):

```json
{
  "mcpServers": {
    "quel-studio": {
      "command": "quel-studio",
      "args": ["mcp"]
    }
  }
}
```

**Claude Code** (`~/.claude.json` or project `.mcp.json`):

```json
{
  "mcpServers": {
    "quel-studio": {
      "command": "quel-studio",
      "args": ["mcp"]
    }
  }
}
```

**Cursor** (`.cursor/mcp.json`):

```json
{
  "mcpServers": {
    "quel-studio": {
      "command": "quel-studio",
      "args": ["mcp"]
    }
  }
}
```

**OpenCode** (`opencode.json`):

```json
{
  "mcp": {
    "quel-studio": {
      "type": "local",
      "command": ["quel-studio", "mcp"]
    }
  }
}
```

**Devin / custom stdio MCP**:

```json
{
  "name": "quel-studio",
  "command": "quel-studio",
  "args": ["mcp"]
}
```

**Gemini CLI** (`settings.json` `mcpServers`):

```json
{
  "mcpServers": {
    "quel-studio": {
      "command": "quel-studio",
      "args": ["mcp"]
    }
  }
}
```

**Codex** (`~/.codex/config.toml`):

```toml
[mcp_servers.quel-studio]
command = "quel-studio"
args = ["mcp"]
```

**Cline / Continue / Windsurf**: same stdio shape as Cursor — `command: "quel-studio"`, `args: ["mcp"]`.

## Modes and style kits

Modes: `x-launch`, `reels-short`, `landing-loop`, `youtube-explainer`, `technical`, `documentary`, `changelog`, `concept`.

Style kits: `swiss-mono`, `terminal-noir`, `editorial-concept`, `editorial-cinema`, `editorial-warm`, `mascot-2d`.

`generate_video` accepts `prompt` and/or `storyboard`, plus optional `mode`, `style_kit`, `mascot_path` (`.png` / `.svg` / `.jpg` / `.jpeg` / `.webp`), `project_dir`, `out_dir`, and `url`.

## `launch_pack.json` contract (`schema_version: 1`)

```json
{
  "schema_version": 1,
  "job": "image",
  "prompt": "Dark graphite product card with warm amber accent",
  "title": "Quel Launch",
  "subtitle": "Zero idle RAM companion",
  "badge": "QUEL",
  "provider": "auto",
  "width": 1280,
  "height": 720
}
```

Required fields:

- `schema_version`: must be `1`.
- `job`: `image` or `video`.

Image fields: `prompt` or `title`; optional `provider` (`auto`, `local_svg`, `pollinations`, `cloudflare`); optional `width` / `height`.

Video fields: `title`, `subtitle`, `badge`; optional `width`, `height`, `fps`, `duration_secs`; optional `scenes` of `{ "title", "subtitle", "duration_secs" }`.

The launch-pack video path renders local SVG frames and joins them with `ffmpeg` into an H.264 MP4 (offline, no paid keys).
