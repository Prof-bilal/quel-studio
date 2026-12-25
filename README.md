# quel-studio

Standalone on-demand media, video, and marketing studio companion for Quel.

`quel-studio` uses **zero RAM when idle**. Quel, Claude Code, Cursor, OpenCode, and Devin talk to it over stdio MCP and only spawn it for an explicit studio action.

## Ephemeral CLI

```bash
quel-studio run --spec launch_pack.json --out ./out
```

Runs one image or video job, writes outputs and `manifest.json`, then exits.

## Universal stdio MCP

```bash
quel-studio mcp
```

JSON-RPC over stdin/stdout. The process exits after **60 seconds** with no input.

### Tools

| Tool | Purpose |
| --- | --- |
| `studio_list_modes` | All 8 mode blueprints and style kits |
| `studio_plan_storyboard` | Ground repo/URL/prompt; return validated storyboard + capture plan |
| `studio_capture_app` | Run `pty_driver.py` / `web_capture.mjs` (errors are never swallowed) |
| `studio_render_video` | Render MP4/WebM with `mode`, `style_kit`, optional `mascot_path` (`.png`/`.svg`/`.jpg`/`.jpeg`/`.webp`) |
| `studio_generate_image` | Local SVG or BYOK image providers |
| `studio_critic_report` | QA/critic verdict and overlay paths |
| `run_launch_pack` | `schema_version: 1` launch pack |

### Drop-in MCP config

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

Install the binary on `PATH` or `~/.local/bin`. A sibling `../quel-studio/target/release/quel-studio` also works for local Quel checkouts.

## Modes and style kits

Modes: `x-launch`, `reels-short`, `landing-loop`, `youtube-explainer`, `technical`, `documentary`, `changelog`, `concept`.

Style kits: `swiss-mono`, `terminal-noir`, `editorial-concept`, `editorial-cinema`, `editorial-warm`, `mascot-2d`.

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
