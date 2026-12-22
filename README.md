# quel-studio

Standalone on-demand media, video and marketing studio companion for Quel.

`quel-studio` has two entry points. Both use zero RAM when idle.

## Ephemeral CLI (default)

```bash
quel-studio run --spec launch_pack.json --out ./out
```

The command runs one image or video job, writes outputs and `manifest.json`, then exits.

## Optional stdio MCP

```bash
quel-studio mcp
```

MCP runs over stdin/stdout. It exits after 60 seconds with no input. Quel never starts it on boot.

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

Image fields:
- `prompt` or `title`: image prompt.
- `provider`: optional `auto`, `local_svg`, `pollinations`, or `cloudflare`.
- `width`, `height`: optional size for board/video frames.

Video fields:
- `title`, `subtitle`, `badge`: title-card text.
- `width`, `height`, `fps`, `duration_secs`: output settings.
- `scenes`: optional array of `{ "title", "subtitle", "duration_secs" }`.

The video path renders local SVG frames and joins them with local `ffmpeg` into an H.264 MP4. It works offline without paid keys.

`manifest.json` lists the job, provider actually used, output paths, and artifacts.
