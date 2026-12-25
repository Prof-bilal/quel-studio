#!/usr/bin/env node
// Quel Studio HTML/CSS renderer + Playwright DOM QA linter.
// Usage: node quel_renderer.mjs <timeline.json> <work_dir>
//
// 1. Builds a self-contained HTML scene per timeline scene (6 layouts, 6 visual types).
// 2. Runs the pre-encode QA linter in a real Chromium DOM:
//      - zero bounding-box text overlaps (getBoundingClientRect)
//      - zero empty/duplicate fallback SVG cards
//      - zero object-fit: contain / pillarboxed media gaps (all cover + loaded)
//      - >=70% product-grounded scenes, editorial art capped
// 3. Writes keyframes PNG per scene and JPEG frames at capture_fps.
// Exits non-zero (2) when QA fails, before any frame is captured.

import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { renderMascotSvg } from './mascot_rig.mjs';

const require = createRequire(import.meta.url);
const MASCOT_RIG_PATH = path.join(path.dirname(fileURLToPath(import.meta.url)), 'mascot_rig.mjs');

const GROUNDED_TYPES = new Set([
  'captured_video_zoom',
  'captured_ui_zoom',
  'live_tui_mockup',
  'product_diagram',
  'metric_chart',
  'sprawl_collapse_diagram',
  'boundary_matrix',
  'yaml_code_card',
  'scorecard_5row',
  'presenter_with_side_callouts',
  'compare_split_card',
  'step_flow_diagram',
  'spotlight_card_row',
]);
const EDITORIAL_CAP = 2;
const MIN_GROUNDED_RATIO = 0.7;

function loadPlaywright() {
  try {
    return require('playwright');
  } catch {}
  const candidates = [];
  if (process.env.QUEL_PLAYWRIGHT_NODE_MODULES) candidates.push(process.env.QUEL_PLAYWRIGHT_NODE_MODULES);
  for (const p of (process.env.NODE_PATH || '').split(':').filter(Boolean)) candidates.push(p);
  const home = process.env.HOME || '';
  if (home) {
    const base = path.join(home, '.local/share/mise/installs/playwright');
    try {
      for (const entry of fs.readdirSync(base)) candidates.push(path.join(base, entry, 'node_modules'));
    } catch {}
    candidates.push(path.join(home, '.npm-global/lib/node_modules'));
  }
  candidates.push('/usr/lib/node_modules', '/usr/local/lib/node_modules');
  for (const c of candidates) {
    for (const mod of ['playwright', 'playwright-core']) {
      try {
        const resolved = require(path.join(c, mod));
        const pw = resolved.chromium ? resolved : resolved.default;
        if (pw && pw.chromium) return pw;
      } catch {}
    }
  }
  throw new Error('playwright module not found (install playwright or set QUEL_PLAYWRIGHT_NODE_MODULES)');
}

function findChromium() {
  for (const p of [process.env.QUEL_CHROMIUM, process.env.CHROME_PATH, '/usr/bin/chromium', '/usr/bin/chromium-browser', '/usr/bin/google-chrome']) {
    if (p && fs.existsSync(p)) return p;
  }
  return undefined;
}

const pad = (n, w) => String(n).padStart(w, '0');
export const esc = (s) =>
  String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
export function safeHex(value, fallback = '#000000') {
  const s = String(value ?? '').trim();
  return /^#[0-9a-fA-F]{3,8}$/.test(s) ? s : fallback;
}
export function safeFontFamily(value, fallback = 'Inter, sans-serif') {
  const s = String(value ?? '').trim();
  if (!s) return fallback;
  const cleaned = s
    .replace(/[<>{};\\()]/g, '')
    .replace(/url\s*/gi, '')
    .replace(/[^\w\s,'"-]/g, '')
    .trim();
  return cleaned || fallback;
}
function safePalette(raw = {}) {
  return {
    background: safeHex(raw.background, '#0a0b0e'),
    surface: safeHex(raw.surface, '#12151c'),
    primary: safeHex(raw.primary, '#f8fafc'),
    muted: safeHex(raw.muted, '#94a3b8'),
    accent: safeHex(raw.accent, '#f59e0b'),
    accent_secondary: safeHex(raw.accent_secondary, '#38bdf8'),
  };
}
const MIME_TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.webp': 'image/webp',
  '.svg': 'image/svg+xml',
  '.gif': 'image/gif',
  '.mp4': 'video/mp4',
  '.webm': 'video/webm',
  '.json': 'application/json; charset=utf-8',
};
let activeAssetServer = null;
const allowedAssetFiles = new Map();
const allowedAssetByPath = new Map();
function registerAssetUrl(filePath) {
  const raw = String(filePath || '').trim();
  if (!raw) return '';
  if (raw.startsWith('http://') || raw.startsWith('https://')) return raw;
  const abs = path.resolve(raw);
  if (!activeAssetServer) {
    return 'file://' + encodeURI(abs.replace(/\\/g, '/'));
  }
  let token = allowedAssetByPath.get(abs);
  if (!token) {
    const ext = path.extname(abs).toLowerCase() || '.bin';
    token = `a${allowedAssetFiles.size}${ext}`;
    allowedAssetFiles.set(token, abs);
    allowedAssetByPath.set(abs, token);
  }
  return `${activeAssetServer.origin}/asset/${encodeURIComponent(token)}`;
}
const fileUrl = (p) => registerAssetUrl(p);
function startLocalAssetServer(htmlDir, extraAllowedRoots = []) {
  const roots = [path.resolve(htmlDir), ...extraAllowedRoots.map((r) => path.resolve(r))];
  const isInsideRoot = (candidate) =>
    roots.some((root) => candidate === root || candidate.startsWith(root + path.sep));
  return new Promise((resolve, reject) => {
    const server = http.createServer((req, res) => {
      try {
        const reqUrl = new URL(req.url || '/', 'http://127.0.0.1');
        if (req.method !== 'GET' && req.method !== 'HEAD') {
          res.writeHead(405);
          res.end();
          return;
        }
        let target = null;
        if (reqUrl.pathname.startsWith('/asset/')) {
          const token = decodeURIComponent(reqUrl.pathname.slice('/asset/'.length));
          const mapped = allowedAssetFiles.get(token);
          if (mapped && fs.existsSync(mapped)) target = mapped;
        } else if (reqUrl.pathname.startsWith('/scene/')) {
          const rel = decodeURIComponent(reqUrl.pathname.slice('/scene/'.length));
          if (!rel || rel.includes('\0') || rel.includes('..')) {
            res.writeHead(403);
            res.end();
            return;
          }
          const candidate = path.resolve(htmlDir, rel);
          if (isInsideRoot(candidate) && fs.existsSync(candidate)) target = candidate;
        }
        if (!target) {
          res.writeHead(404);
          res.end('Not found');
          return;
        }
        const ext = path.extname(target).toLowerCase();
        res.writeHead(200, {
          'Content-Type': MIME_TYPES[ext] || 'application/octet-stream',
          'Cache-Control': 'no-store',
        });
        if (req.method === 'HEAD') {
          res.end();
          return;
        }
        fs.createReadStream(target).pipe(res);
      } catch {
        res.writeHead(400);
        res.end();
      }
    });
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const addr = server.address();
      resolve({
        server,
        origin: `http://127.0.0.1:${addr.port}`,
        sceneUrl: (file) => `http://127.0.0.1:${addr.port}/scene/${encodeURIComponent(path.basename(file))}`,
        close: () => new Promise((r) => server.close(() => r())),
      });
    });
  });
}

const ICON_PATHS = [
  // shield, terminal, layers, cpu, zap, check-circle, globe, box, git-branch, lock
  'M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z',
  'M4 17l6-5-6-5M12 19h8',
  'M12 2l9 5-9 5-9-5 9-5zM3 12l9 5 9-5M3 17l9 5 9-5',
  'M9 2h6l1 4 3 2 4 1v6l-4 1-3 2-1 4H9l-1-4-3-2-4-1V9l4-1 3-2 1-4z',
  'M13 2L3 14h7l-1 8 10-12h-7l1-8z',
  'M22 11.08V12a10 10 0 11-5.93-9.14M22 4L12 14.01l-3-3',
  'M12 2a10 10 0 100 20 10 10 0 000-20zM2 12h20M12 2a15.3 15.3 0 014 10 15.3 15.3 0 01-4 10 15.3 15.3 0 01-4-10 15.3 15.3 0 014-10z',
  'M21 8l-9-5-9 5v8l9 5 9-5V8zM3 8l9 5 9-5M12 13v8',
  'M6 3v12a3 3 0 003 3h6M18 9a3 3 0 100-6 3 3 0 000 6zM6 9a3 3 0 100-6 3 3 0 000 6z',
  'M5 11h14v10H5zM7 11V7a5 5 0 0110 0v4',
];

export function spring(t, stiffness = 220, damping = 18) {
  if (t <= 0) return 0;
  const omega0 = Math.sqrt(Math.max(1, stiffness));
  const zeta = damping / (2 * omega0);
  if (zeta < 1) {
    const omegaD = omega0 * Math.sqrt(1 - zeta * zeta);
    const decay = Math.exp(-zeta * omega0 * t);
    return 1 - decay * (Math.cos(omegaD * t) + (zeta * omega0 / omegaD) * Math.sin(omegaD * t));
  }
  const decay = Math.exp(-omega0 * t);
  return 1 - decay * (1 + omega0 * t);
}

const STYLE_KIT_DEFAULTS = {
  'swiss-mono': {
    background: '#080808',
    surface: '#101010',
    primary: '#FFFFFF',
    muted: '#8C8C8C',
    accent: '#FFFFFF',
    accent_secondary: '#A3A3A3',
  },
  'terminal-noir': {
    background: '#0B0E14',
    surface: '#121722',
    primary: '#F8FAFC',
    muted: '#94A3B8',
    accent: '#F59E0B',
    accent_secondary: '#38BDF8',
  },
  'editorial-concept': {
    background: '#0D0D10',
    surface: '#16161C',
    primary: '#F4F4F5',
    muted: '#A1A1AA',
    accent: '#E4C580',
    accent_secondary: '#93C5FD',
  },
  'editorial-cinema': {
    background: '#0A0908',
    surface: '#161310',
    primary: '#F3EDE4',
    muted: '#A89888',
    accent: '#C4A574',
    accent_secondary: '#7A8B9A',
  },
  'editorial-warm': {
    background: '#1A120C',
    surface: '#241910',
    primary: '#FFF6EB',
    muted: '#C4A990',
    accent: '#E8A05A',
    accent_secondary: '#D97757',
  },
  'mascot-2d': {
    background: '#0F1117',
    surface: '#191C26',
    primary: '#FFFFFF',
    muted: '#A1A7B5',
    accent: '#34D399',
    accent_secondary: '#FBBF24',
  },
};

export function resolveStyleKit(timeline) {
  const explicit = String(timeline.style_kit || timeline.brand?.style || '')
    .trim()
    .toLowerCase()
    .replace(/_/g, '-');
  if (explicit && STYLE_KIT_DEFAULTS[explicit]) return explicit;
  const mode = String(timeline.mode || '').trim().toLowerCase().replace(/_/g, '-');
  if (mode === 'x-launch' || mode === 'reels-short' || mode === 'changelog') {
    return 'swiss-mono';
  }
  return 'terminal-noir';
}

export function sceneCss(timeline) {
  const styleKit = resolveStyleKit(timeline);
  const kitPalette = STYLE_KIT_DEFAULTS[styleKit];
  // Force matte #080808 swiss-mono tokens; never let a legacy light-cream palette override them.
  const p = styleKit === 'swiss-mono'
    ? safePalette({
        background: '#080808',
        surface: '#101010',
        primary: '#FFFFFF',
        muted: '#8C8C8C',
        accent: '#FFFFFF',
        accent_secondary: '#8C8C8C',
      })
    : safePalette({ ...kitPalette, ...(timeline.brand?.palette || {}) });
  const f = timeline.brand?.fonts || {};
  const fontDisplay = safeFontFamily(f.display, styleKit === 'swiss-mono' ? 'Inter, Helvetica Neue, Arial, sans-serif' : 'Inter, sans-serif');
  const fontBody = safeFontFamily(f.body, 'Inter, sans-serif');
  const fontMono = safeFontFamily(f.mono, 'JetBrains Mono, monospace');
  const W = timeline.width;
  const H = timeline.height;
  const vertical = H > W;
  const safeLeft = vertical ? '6%' : '5%';
  const safeRight = vertical ? '15%' : '5%';
  const safeTop = vertical ? '8%' : '10.5%';
  const safeBottom = vertical ? '22%' : '18%';
  const stageBg = styleKit === 'swiss-mono'
    ? 'var(--bg)'
    : `radial-gradient(1200px 700px at 82% 10%, color-mix(in srgb, var(--accent) 16%, transparent), transparent 62%),
    radial-gradient(900px 600px at 6% 92%, color-mix(in srgb, var(--accent2) 13%, transparent), transparent 58%),
    var(--bg)`;
  return `
:root{
  --bg:${p.background}; --surface:${p.surface}; --primary:${p.primary}; --muted:${p.muted};
  --accent:${p.accent}; --accent2:${p.accent_secondary};
  --font-display:${fontDisplay}; --font-body:${fontBody}; --font-mono:${fontMono};
  --top-pad:${safeTop}; --bottom-pad:${safeBottom}; --left-pad:${safeLeft}; --right-pad:${safeRight};
}
*{box-sizing:border-box}
html,body{margin:0;width:100%;height:100%;overflow:hidden;background:var(--bg);color:var(--primary);font-family:var(--font-body);-webkit-font-smoothing:antialiased}
.stage{position:relative;width:100vw;height:100vh;overflow:hidden;background:${stageBg};}
.stage[data-style="swiss-mono"] .bg-glow{display:none}
.stage[data-style="swiss-mono"] .topbar{border-bottom:1px solid rgba(255,255,255,.18);padding-bottom:1.1vh}
.stage[data-style="swiss-mono"] .progress{top:auto;bottom:0;height:4px;background:rgba(255,255,255,.12)}
.stage[data-style="swiss-mono"] .progress i{background:#FFFFFF}
.bg-glow{position:absolute;inset:-25%;pointer-events:none;opacity:.10;filter:blur(70px);
  background:conic-gradient(from 100deg at 50% 50%, transparent 0deg, var(--accent) 90deg, transparent 180deg, var(--accent2) 270deg, transparent 360deg);}
.progress{position:absolute;left:0;right:0;top:0;height:5px;background:rgba(255,255,255,.06);z-index:60}
.progress i{display:block;height:100%;width:0;background:linear-gradient(90deg,var(--accent),var(--accent2));}
.topbar{position:absolute;left:var(--left-pad);right:var(--right-pad);top:2.6%;display:flex;align-items:center;justify-content:space-between;z-index:30}
.eyebrow{font:700 clamp(14px,2vh,28px) var(--font-mono);letter-spacing:.16em;color:var(--accent);text-transform:uppercase;white-space:nowrap;flex-shrink:0}
.brandmark{font:600 clamp(13px,1.8vh,24px) var(--font-mono);letter-spacing:.12em;color:var(--muted);white-space:nowrap}
.safe{position:absolute;left:var(--left-pad);right:var(--right-pad);top:var(--top-pad);bottom:var(--bottom-pad);z-index:10;min-height:0}
/* Step 4 borderless motion primitives */
.mp-kinetic{display:flex;flex-direction:column;justify-content:center;align-items:flex-start;height:100%;gap:2vh}
.mp-kinetic-mask{overflow:hidden;width:100%}
.mp-kinetic-line{font-family:var(--font-display);font-weight:900;text-transform:uppercase;letter-spacing:-.04em;line-height:.96;
  font-size:${vertical ? 'clamp(44px,8.2vh,96px)' : 'clamp(54px,11vh,148px)'};color:var(--primary);margin:0;will-change:transform,opacity}
.mp-kinetic-sub{font:500 clamp(16px,2.4vh,28px) var(--font-mono);color:var(--muted);letter-spacing:.04em;margin:0}
.mp-tilted-wrap{position:relative;width:100%;height:100%;display:flex;align-items:center;justify-content:center;perspective:1400px}
.mp-tilted-stage{width:94%;height:90%;border-radius:14px;overflow:hidden;background:#0b0e14;border:1px solid rgba(255,255,255,.16);
  box-shadow:0 36px 90px rgba(0,0,0,.78);transform-origin:50% 50%;will-change:transform}
.mp-tilted-scrim{position:absolute;inset:0;background:linear-gradient(90deg,rgba(8,8,8,.78) 0%,rgba(8,8,8,.18) 52%,rgba(8,8,8,0) 100%);pointer-events:none}
.mp-spot-wrap{position:relative;width:100%;height:100%;display:flex;align-items:center;justify-content:center}
.mp-spot-bg{position:absolute;inset:0;opacity:.25;overflow:hidden;filter:grayscale(.4);display:flex;align-items:center;justify-content:center}
.mp-spot-modal{position:relative;z-index:4;width:min(820px,90%);padding:4vh 3.2vw;background:#0e1015;border:1px solid rgba(255,255,255,.22);
  border-radius:12px;box-shadow:0 40px 100px rgba(0,0,0,.85);will-change:transform,opacity}
.mp-cursor-wrap{position:relative;width:100%;height:100%;display:flex;align-items:center;justify-content:center}
.mp-cursor-panel{position:relative;width:min(760px,88%);padding:4vh 3vw;background:var(--surface);border:1px solid rgba(255,255,255,.16);border-radius:12px}
.mp-action-btn{display:inline-flex;align-items:center;justify-content:center;padding:14px 28px;border-radius:8px;font:800 clamp(16px,2.2vh,26px) var(--font-mono);
  letter-spacing:.08em;background:var(--primary);color:#080808;border:1px solid var(--primary);margin-top:2.4vh}
.mp-action-btn.approved{background:#10b981;color:#052e16;border-color:#10b981}
.mp-vector-cursor{position:absolute;width:28px;height:28px;pointer-events:none;z-index:8;will-change:transform}
.mp-action-ripple{position:absolute;width:44px;height:44px;border-radius:50%;border:2px solid var(--accent);pointer-events:none;opacity:0;z-index:7}
.mp-action-toast{position:absolute;right:24px;bottom:24px;padding:12px 18px;background:#111827;border:1px solid #10b981;color:#ecfdf5;
  font:700 clamp(13px,1.8vh,20px) var(--font-mono);border-radius:8px;opacity:0;will-change:transform,opacity}
.mp-deck{display:flex;flex-direction:column;justify-content:center;gap:2.2vh;height:100%}
.mp-deck-strip{display:flex;align-items:center;gap:2.4vw;padding:2.4vh 2.6vw;background:var(--surface);border:1px solid rgba(255,255,255,.16);
  box-shadow:0 22px 48px rgba(0,0,0,.55);will-change:transform,opacity}
.mp-deck-num{font:900 clamp(28px,4.8vh,56px) var(--font-mono);color:var(--accent);min-width:2.4em}
.mp-flow-wrap{display:flex;flex-direction:column;justify-content:center;gap:2vh;height:100%}
.mp-kb-wrap{position:relative;width:100%;height:100%;overflow:hidden;border-radius:10px}
.mp-kb-vignette{position:absolute;inset:0;background:radial-gradient(circle at 50% 45%,transparent 48%,rgba(0,0,0,.74) 100%);pointer-events:none}
.mp-kb-meta{position:absolute;left:3vw;bottom:3.5vh;font:600 clamp(13px,1.9vh,22px) var(--font-mono);color:var(--primary);letter-spacing:.12em;text-transform:uppercase}
.mp-quote{display:flex;flex-direction:column;justify-content:center;height:100%;gap:3vh;max-width:92%}
.mp-quote-rule{height:2px;background:var(--primary);width:0;will-change:width}
.mp-quote-text{font-family:var(--font-display);font-weight:700;font-size:${vertical ? 'clamp(30px,5.2vh,58px)' : 'clamp(34px,5.8vh,74px)'};line-height:1.15;letter-spacing:-.02em;margin:0;color:var(--primary)}
.mp-quote-attr{font:600 clamp(14px,2vh,24px) var(--font-mono);color:var(--muted);letter-spacing:.08em;text-transform:uppercase;margin:0}
.card{background:color-mix(in srgb, var(--surface) 90%, transparent);border:1px solid rgba(255,255,255,.09);border-radius:24px;padding:3vh 2.4vw;position:relative;overflow:hidden;min-height:0;min-width:0}
.headline{font-family:var(--font-display);font-weight:800;letter-spacing:-.025em;line-height:1.04;margin:0;text-wrap:balance;flex-shrink:0}
.hl-hero{font-size:clamp(40px,8.4vh,116px)}
.hl-title{font-size:clamp(30px,5.4vh,74px)}
.hl-mid{font-size:clamp(26px,4.4vh,58px)}
.body{font-size:clamp(17px,2.6vh,34px);line-height:1.4;color:var(--muted);margin:0;flex-shrink:0}
.stack{display:flex;flex-direction:column;gap:1.9vh;min-height:0;min-width:0}
.chips{display:flex;flex-wrap:wrap;gap:.8vh .9vw}
.chip{display:inline-flex;align-items:center;gap:8px;padding:.5em .95em;border-radius:999px;background:rgba(255,255,255,.06);border:1px solid rgba(255,255,255,.1);font:600 clamp(13px,1.85vh,24px) var(--font-body);color:var(--primary);white-space:nowrap}
.chip-dot{width:8px;height:8px;border-radius:50%;background:var(--accent);display:inline-block}
.cta-row{display:flex;align-items:center;gap:14px;flex-wrap:wrap}
.cta-btn{display:inline-flex;align-items:center;gap:10px;background:var(--accent);color:#FFFFFF;font-family:var(--font-display);font-weight:800;font-size:clamp(18px,2.7vh,36px);padding:.66em 1.25em;border-radius:999px;box-shadow:0 16px 44px rgba(0,0,0,.42);white-space:nowrap}
.stage[data-style="swiss-mono"] .cta-btn{background:#FFFFFF;color:#080808;border:1px solid rgba(255,255,255,.35);box-shadow:0 16px 44px rgba(0,0,0,.6)}
.pill-dev{display:inline-flex;align-items:center;padding:.5em 1em;border-radius:999px;background:rgba(255,255,255,.08);border:1px solid rgba(255,255,255,.28);color:#fff;font:700 clamp(12px,1.75vh,22px) var(--font-body);letter-spacing:.02em;white-space:nowrap}
.media-slot{position:relative;overflow:hidden;border-radius:22px;background:#0b0e14;width:100%;height:100%;min-height:0}
.media-slot img,.media-slot video,.visual-fill img{width:100%;height:100%;object-fit:cover;border-radius:inherit;display:block}
.kb-media{transform-origin:50% 50%;will-change:transform}
.caption-bar{position:absolute;left:50%;bottom:4.4%;transform:translateX(-50%);max-width:86%;padding:.72em 1.35em;border-radius:18px;
  background:rgba(10,11,14,.72);backdrop-filter:blur(10px);border:none;z-index:50;text-align:center;
  font-family:var(--font-body);font-weight:800;font-size:clamp(24px,4.25vh,48px);line-height:1.22;letter-spacing:-.01em;
  color:#FFFFFF;text-shadow:0 2px 12px rgba(0,0,0,.65);box-shadow:0 10px 34px rgba(0,0,0,.32)}
.cap-beat{display:none}
.cap-beat.active{display:inline}
.word{color:#fff;opacity:.66}
.word.active{color:var(--accent);opacity:1;font-style:italic}
/* Layouts */
.layout-fullbleed{display:flex;align-items:center}
.fullbleed-visual{position:absolute;inset:0;z-index:1;overflow:hidden}
.fullbleed-visual::after{content:"";position:absolute;inset:0;background:linear-gradient(90deg, rgba(10,11,14,0.96) 0%, rgba(10,11,14,0.72) 48%, rgba(10,11,14,0.18) 100%);z-index:2;pointer-events:none}
.fullbleed-visual .visual-fill{position:absolute;inset:0;width:100%;height:100%}
.fullbleed-visual .device-frame,.fullbleed-visual .media-slot{border-radius:0;width:100%;height:100%}
.hero-copy{position:relative;z-index:5;max-width:56%;display:flex;flex-direction:column;gap:2vh}
.layout-split{display:grid;grid-template-columns:46% 1fr;gap:2.2vw;align-items:stretch}
.layout-split .copy-card{display:flex;flex-direction:column;justify-content:center}
.layout-split .visual-card{min-height:0;position:relative;overflow:hidden;border-radius:24px;display:flex;align-items:center;justify-content:center}
.layout-split .visual-card > .card{width:100%;height:100%;display:flex;align-items:center;justify-content:center}
.layout-tui{grid-template-columns:36% 1fr}
.layout-tui .visual-card-tui{display:flex;align-items:center}
.layout-tui .visual-card-tui .device-frame{flex:0 1 auto;width:100%;height:auto}
.layout-tui .visual-card-tui .device-body{flex:0 0 auto;aspect-ratio:16/9}
.layout-centered{display:flex;flex-direction:column;gap:1.5vh}
.layout-centered .center-head{text-align:center;flex:0 0 auto}
.layout-centered .center-visual{flex:1 1 auto;min-height:0;position:relative;overflow:hidden;border-radius:24px}
.layout-centered .center-chips{display:flex;justify-content:center;flex:0 0 auto;min-height:0}
.layout-bento{display:grid;grid-template-columns:.92fr 1.08fr;grid-template-rows:minmax(0,1fr) minmax(0,1fr);grid-template-areas:"head vis" "points vis";gap:1.7vh 1.8vw;height:calc(100vh - var(--top-pad) - var(--bottom-pad));min-height:0;overflow:hidden}
.bento-head{grid-area:head;display:flex;flex-direction:column;justify-content:center;gap:1.2vh;min-height:0;overflow:hidden}
.bento-points{grid-area:points;display:flex;flex-direction:column;justify-content:center;gap:1vh;overflow:hidden;min-height:0}
.bento-visual{grid-area:vis;position:relative;overflow:hidden;border-radius:24px;min-height:0;max-height:100%;height:100%}
.point-row{display:flex;align-items:center;gap:12px;font:600 clamp(14px,2.05vh,27px) var(--font-body);color:var(--primary);min-width:0}
.point-row .pdot{flex:0 0 auto;width:10px;height:10px;border-radius:3px;background:var(--accent)}
.point-row span:last-child{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.layout-metric{display:grid;grid-template-columns:42% 1fr;gap:2.2vw;align-items:stretch}
.metric-copy{display:flex;flex-direction:column;justify-content:center;gap:1.8vh;min-width:0}
.metric-panel{position:relative;overflow:hidden;border-radius:24px;min-height:0}
.stat-big{display:flex;flex-direction:column;gap:.3vh}
.stat-big .num{font-family:var(--font-display);font-weight:800;font-size:clamp(38px,7.4vh,96px);line-height:.95;color:var(--accent);letter-spacing:-.02em;white-space:nowrap}
.stat-big .lbl{font:600 clamp(13px,1.8vh,24px) var(--font-mono);color:var(--muted);text-transform:uppercase;letter-spacing:.08em}
.layout-cta{display:flex;align-items:center;justify-content:center}
.cta-bg{position:absolute;inset:-6%;z-index:0;opacity:.22;pointer-events:none}
.cta-bg .visual-fill{width:100%;height:100%}
.cta-inner{position:relative;z-index:3;width:76%;display:flex;flex-direction:column;align-items:center;text-align:center;gap:2.1vh}
.cta-inner .cta-row{justify-content:center;flex-direction:column;align-items:center;gap:1.4vh}
.cta-eyebrow{font:700 clamp(13px,1.9vh,26px) var(--font-mono);letter-spacing:.18em;color:var(--accent);text-transform:uppercase}
/* Visual: captured video zoom */
.device-frame{position:relative;width:100%;height:100%;border-radius:22px;background:#0b0f16;border:1px solid rgba(255,255,255,.13);box-shadow:0 30px 80px rgba(0,0,0,.5);overflow:hidden;display:flex;flex-direction:column}
.device-bar{flex:0 0 auto;height:clamp(26px,4.6vh,42px);display:flex;align-items:center;gap:8px;padding:0 14px;background:#121722;border-bottom:1px solid rgba(255,255,255,.07)}
.device-bar .dot{width:10px;height:10px;border-radius:50%;display:inline-block}
.device-title{margin-left:8px;font:600 clamp(11px,1.5vh,18px) var(--font-mono);color:#94a3b8;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.device-body{position:relative;flex:1 1 auto;min-height:0;overflow:hidden}
.device-body .media-slot{position:absolute;inset:0;border-radius:0}
.vignette{position:absolute;inset:0;pointer-events:none;background:radial-gradient(ellipse at center,transparent 58%,rgba(0,0,0,.35) 100%);z-index:3}
.cursor{position:absolute;z-index:6;width:30px;height:30px;margin-left:-6px;margin-top:-3px;pointer-events:none;transform-origin:6px 3px;filter:drop-shadow(0 2px 5px rgba(0,0,0,.55));transition:none}
.cursor svg{width:100%;height:100%;display:block}
.cursor .ripple{position:absolute;left:-14px;top:-14px;width:44px;height:44px;border-radius:50%;border:3px solid var(--accent);opacity:0}
.callout{margin-left:auto;flex:0 1 auto;max-width:46%;padding:.24em .72em;border-radius:999px;background:var(--accent);color:#0b0e14;font:800 clamp(11px,1.4vh,17px) var(--font-body);line-height:1.18;text-align:center;box-shadow:0 4px 12px rgba(0,0,0,.3);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;opacity:0;transform:translateY(0)}
.spotlight{position:absolute;inset:0;z-index:4;pointer-events:none;background:radial-gradient(circle at 50% 50%, rgba(255,255,255,.10) 0%, rgba(255,255,255,0) 38%)}
.scanline{position:absolute;left:0;right:0;height:2px;top:0;background:linear-gradient(90deg,transparent,color-mix(in srgb,var(--accent) 55%,transparent),transparent);opacity:.35;z-index:5;pointer-events:none}
/* Visual: live TUI mockup */
.tui-window{width:100%;height:100%;max-height:100%;min-height:0;border-radius:22px;background:#0a0d13;border:1px solid rgba(255,255,255,.13);overflow:hidden;display:flex;flex-direction:column;box-shadow:0 30px 80px rgba(0,0,0,.5)}
.tui-top{flex:0 0 auto;height:clamp(28px,5vh,46px);display:flex;align-items:center;gap:8px;padding:0 16px;background:#111621;border-bottom:1px solid rgba(255,255,255,.07)}
.tui-top .dot{width:10px;height:10px;border-radius:50%;display:inline-block}
.tui-title{margin-left:8px;font:600 clamp(11px,1.55vh,19px) var(--font-mono);color:#94a3b8;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.tui-body{flex:1 1 auto;min-height:0;display:grid;grid-template-columns:29% 1fr}
.tui-side{border-right:1px solid rgba(255,255,255,.08);padding:1.5vh 14px;overflow:hidden;display:flex;flex-direction:column;gap:.75vh}
.tui-side-label{font:700 clamp(10px,1.35vh,16px) var(--font-mono);color:var(--accent);letter-spacing:.14em;text-transform:uppercase}
.tui-side-item{font:500 clamp(11px,1.55vh,19px) var(--font-mono);color:#94a3b8;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.tui-main{flex:1;min-width:0;min-height:0;padding:1.5vh 18px;overflow:hidden;display:flex;flex-direction:column;gap:.65vh}
.tui-line{font:500 clamp(11px,1.62vh,20px)/1.42 var(--font-mono);color:#cbd5e1;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.tui-line.cmd{color:#f8fafc}
.tui-line .ok{color:#34d399}
.tui-line .warn{color:#fbbf24}
.diff-box{margin-top:.8vh;border:1px solid rgba(245,158,11,.5);background:rgba(245,158,11,.08);border-radius:14px;padding:1.1vh 14px;display:flex;flex-direction:column;gap:.45vh}
.diff-head{font:700 clamp(11px,1.55vh,19px) var(--font-mono);color:#fbbf24;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.diff-line{font:500 clamp(10px,1.45vh,17px) var(--font-mono);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.diff-line.add{color:#34d399}
.diff-line.del{color:#f87171}
.diff-actions{display:flex;gap:10px;margin-top:.7vh}
.btn-approve,.btn-deny{padding:.42em 1.1em;border-radius:10px;font:800 clamp(11px,1.55vh,19px) var(--font-mono);white-space:nowrap}
.btn-approve{background:#10b981;color:#04120c}
.btn-deny{background:#ef4444;color:#FFFFFF}
.btn-approve.pulse{box-shadow:0 0 0 4px rgba(16,185,129,.28)}
.tui-status{flex:0 0 auto;height:clamp(22px,3.4vh,32px);display:flex;align-items:center;gap:14px;padding:0 16px;background:#0f141d;border-top:1px solid rgba(255,255,255,.07);font:600 clamp(9px,1.25vh,15px) var(--font-mono);color:#64748b;white-space:nowrap;overflow:hidden}
/* Visual: diagram + chart SVG */
.diagram-svg,.chart-svg{width:100%;height:100%;max-height:100%;display:block;margin:auto}
.diagram-svg text,.chart-svg text{font-family:var(--font-body)}
.editorial-fallback{width:100%;height:100%;position:relative;overflow:hidden;background:radial-gradient(circle at 30% 30%, color-mix(in srgb,var(--accent) 28%, transparent), transparent 55%), radial-gradient(circle at 75% 70%, color-mix(in srgb,var(--accent2) 22%, transparent), transparent 55%), #0b0e14}
.editorial-fallback svg{position:absolute;inset:0;width:100%;height:100%}
/* Dedicated mode visualizers */
.bm-grid{display:grid;grid-template-columns:1fr 1fr;gap:1.3vh 1.4vw;width:100%;padding:2vh 2vw;align-content:center}
.bm-row{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:1.25vh 1.2vw;border-radius:14px;background:rgba(255,255,255,.04);border:1px solid rgba(255,255,255,.09)}
.bm-left{display:flex;flex-direction:column;gap:2px;min-width:0}
.bm-label{font:700 clamp(13px,1.8vh,22px) var(--font-mono);color:var(--primary);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.bm-detail{font:500 clamp(11px,1.4vh,17px) var(--font-body);color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.badge-ok,.badge-deny{flex:0 0 auto;padding:.3em .72em;border-radius:999px;font:800 clamp(10px,1.35vh,16px) var(--font-mono);letter-spacing:.06em;white-space:nowrap}
.badge-ok{background:rgba(16,185,129,.18);color:#34d399;border:1px solid rgba(52,211,153,.45)}
.badge-deny{background:rgba(244,63,94,.18);color:#fb7185;border:1px solid rgba(251,113,133,.45)}
.yaml-split{display:grid;grid-template-columns:1.18fr .82fr;gap:1.6vw;width:100%;height:100%;padding:2vh 1.8vw;align-items:center}
.yaml-pre{margin:0;padding:1.8vh 1.4vw;border-radius:16px;background:#070a10;border:1px solid rgba(255,255,255,.1);font:500 clamp(12px,1.7vh,20px)/1.5 var(--font-mono);color:#e2e8f0;overflow:hidden;white-space:pre-wrap;word-break:break-word}
.yk{color:#38bdf8}.yv{color:#34d399}.yc{color:#64748b}
.flow-col{display:flex;flex-direction:column;gap:1.2vh;justify-content:center}
.flow-step{padding:1.2vh 1.2vw;border-radius:14px;background:rgba(255,255,255,.05);border:1px solid rgba(255,255,255,.12);font:700 clamp(12px,1.7vh,20px) var(--font-body);color:var(--primary);display:flex;align-items:center;gap:10px}
.flow-num{width:28px;height:28px;border-radius:50%;display:inline-flex;align-items:center;justify-content:center;background:var(--accent);color:#0b0e14;font:800 14px var(--font-mono);flex:0 0 auto}
.score-table{display:flex;flex-direction:column;gap:1vh;width:100%;padding:2vh 2vw;justify-content:center}
.score-row{display:flex;align-items:center;justify-content:space-between;gap:14px;padding:1.2vh 1.3vw;border-radius:14px;background:rgba(255,255,255,.04);border:1px solid rgba(255,255,255,.09)}
.compare-grid{display:grid;grid-template-columns:1fr 1fr;gap:1.8vw;width:100%;height:100%;padding:1.5vh 1.5vw;align-items:stretch}
.compare-col{border-radius:18px;padding:2.2vh 1.8vw;display:flex;flex-direction:column;gap:1.3vh;border:1px solid rgba(255,255,255,.1);background:rgba(255,255,255,.03)}
.compare-col.after{border-color:color-mix(in srgb,var(--accent) 55%,transparent);background:color-mix(in srgb,var(--accent) 8%,transparent)}
.compare-title{font:800 clamp(16px,2.4vh,30px) var(--font-display);color:var(--primary)}
.compare-item{font:600 clamp(13px,1.9vh,23px) var(--font-body);color:var(--muted);display:flex;align-items:center;gap:10px}
.step-row{display:flex;align-items:stretch;justify-content:center;gap:1vw;width:100%;padding:2vh 1.8vw}
.step-node{flex:1 1 0;border-radius:16px;padding:2vh 1.1vw;background:rgba(255,255,255,.05);border:1px solid rgba(255,255,255,.12);display:flex;flex-direction:column;gap:1vh;justify-content:center;align-items:center;text-align:center}
.cards-row{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:1.4vh 1.2vw;width:100%;padding:2vh 1.6vw;align-items:stretch}
.spot-card{border-radius:18px;padding:1.8vh 1.3vw;background:rgba(255,255,255,.04);border:1px solid rgba(255,255,255,.1);display:flex;flex-direction:column;gap:.8vh;min-width:0;overflow:hidden;overflow-wrap:anywhere}
.spot-card.lit{border-color:var(--accent);background:color-mix(in srgb,var(--accent) 12%,transparent)}
.presenter-stage{display:grid;grid-template-columns:38% 1fr;gap:2vw;width:100%;height:100%;padding:1.4vh 1.4vw;align-items:center}
.presenter-pills{display:flex;flex-direction:column;gap:1.2vh}
.presenter-pill{padding:1.1vh 1.2vw;border-radius:14px;background:rgba(255,255,255,.07);border:1px solid color-mix(in srgb,var(--accent) 45%,transparent);font:700 clamp(13px,1.9vh,23px) var(--font-body);color:var(--primary)}
.presenter-box{width:100%;height:100%;min-height:260px;border-radius:20px;overflow:hidden;border:1px solid rgba(255,255,255,.14);background:linear-gradient(145deg,#111622,#090c12);display:flex;align-items:center;justify-content:center;flex-direction:column;gap:1vh}
`;
}

function chipsHtml(items, max = 4) {
  const list = (items || []).filter((s) => String(s || '').trim()).slice(0, max);
  if (!list.length) return '';
  return `<div class="chips" data-qa-text data-anim="rise" data-delay="0.28">${list
    .map((s) => `<span class="chip"><span class="chip-dot"></span>${esc(s)}</span>`)
    .join('')}</div>`;
}

function ctaRowHtml(scene, delay = 0.34, timeline = null) {
  const parts = [];
  if (scene.cta) {
    parts.push(`<div class="cta-btn" data-qa-text data-anim="scale" data-delay="${delay}">${esc(scene.cta)}</div>`);
  }
  const badge = String(scene.status_badge || timeline?.status_badge || '').trim();
  if (badge && !/under\s+development/i.test(badge)) {
    parts.push(`<div class="pill-dev" data-qa-text data-anim="rise" data-delay="${(delay + 0.08).toFixed(2)}">${esc(badge)}</div>`);
  }
  if (!parts.length) return '';
  return `<div class="cta-row">${parts.join('')}</div>`;
}

function pointsRows(scene, max = 4) {
  const pts = (scene.points || []).filter((s) => String(s || '').trim()).slice(0, max);
  if (!pts.length) return '';
  return pts
    .map(
      (p, i) =>
        `<div class="point-row" data-qa-text data-anim="left" data-delay="${(0.22 + i * 0.07).toFixed(2)}"><span class="pdot"></span><span>${esc(p)}</span></div>`
    )
    .join('');
}

function wrapLabel(raw, widthChars = 17) {
  const s = String(raw || '').trim();
  if (s.length <= widthChars) return [s];
  let cut = -1;
  for (let i = Math.min(widthChars, s.length - 1); i >= Math.max(6, Math.floor(widthChars * 0.5)); i--) {
    const ch = s[i];
    if (ch === ' ' || ch === '_' || ch === '.' || ch === '/' || ch === '-') {
      cut = i + 1;
      break;
    }
  }
  if (cut < 0) cut = widthChars;
  const first = s.slice(0, cut).trim();
  let rest = s.slice(cut).trim();
  if (rest.length > widthChars) rest = rest.slice(0, widthChars - 1) + '…';
  return [first, rest].filter(Boolean);
}

function highlightYaml(raw) {
  return String(raw || '')
    .split('\n')
    .map((line) => {
      const trimmed = line.trim();
      if (trimmed.startsWith('#')) return `<span class="yc">${esc(line)}</span>`;
      const m = line.match(/^(\s*[- ]*[A-Za-z0-9_.-]+)(\s*:\s*)(.*)$/);
      if (m) return `<span class="yk">${esc(m[1])}</span>${esc(m[2])}<span class="yv">${esc(m[3])}</span>`;
      return esc(line);
    })
    .join('\n');
}

function userMascotPath(timeline) {
  const raw = String(timeline.mascot_path || '').trim();
  if (!raw) return '';
  const ext = path.extname(raw).toLowerCase();
  if (!['.png', '.svg', '.jpg', '.jpeg', '.webp'].includes(ext)) return '';
  try {
    const abs = path.resolve(raw);
    if (fs.existsSync(abs) && fs.statSync(abs).isFile()) return abs;
  } catch {
    return '';
  }
  return '';
}

function buildMascotConfig(timeline, scene) {
  const p = safePalette(timeline.brand?.palette);
  return {
    width: timeline.width || 1920,
    height: timeline.height || 1080,
    duration: scene.duration || 3.0,
    action: scene.mascot_action || (scene.kind === 'hook' ? 'enter' : scene.kind === 'end_card' ? 'crt_off' : 'idle_blink'),
    color: p.accent,
    shape: scene.mascot_shape || 'squircle',
    start_pose: scene.start_pose || null,
    end_pose: scene.end_pose || null,
  };
}

function buildVisual(timeline, scene, idx) {
  const type = scene.visual_type;
  const media = scene.media;
  const styleKit = resolveStyleKit(timeline);
  if (styleKit === 'mascot-2d' || scene.layout === 'mascot_beat') {
    const custom = userMascotPath(timeline);
    if (custom) {
      return `<div class="card" id="mascotStage" style="padding:0;width:100%;height:100%;display:flex;align-items:center;justify-content:center;overflow:hidden" data-qa-visual data-mascot-kit="mascot-2d"><img src="${registerAssetUrl(custom)}" alt="" style="max-width:86%;max-height:86%;object-fit:contain"></div>`;
    }
    const cfg = buildMascotConfig(timeline, scene);
    const svg = renderMascotSvg(cfg, 0);
    return `<div class="card" id="mascotStage" style="padding:0;width:100%;height:100%;display:flex;align-items:center;justify-content:center;overflow:hidden" data-qa-visual data-mascot-kit="mascot-2d">${svg}</div>`;
  }
  if (type === 'sprawl_collapse_diagram') {
    return buildVisual(timeline, { ...scene, visual_type: 'product_diagram', chart_variant: 'collapse' }, idx);
  }
  if (type === 'boundary_matrix') {
    const rows = (scene.boundary_rows && scene.boundary_rows.length
      ? scene.boundary_rows
      : [
          { label: 'project workspace', status: 'ALLOWED', detail: 'scoped read/write' },
          { label: '.env / ~/.ssh / ~/.aws', status: 'DENIED', detail: 'masked in kernel' },
          { label: 'allowlisted hosts', status: 'ALLOWED', detail: 'declared in policy.yaml' },
          { label: 'unlisted egress', status: 'DENIED', detail: 'fail-closed block' },
        ]).slice(0, 6);
    const items = rows.map((r, i) => {
      const ok = /allow|pass|ok/i.test(String(r.status || ''));
      const badgeCls = ok ? 'badge-ok' : 'badge-deny';
      const badgeTxt = r.status ? String(r.status).toUpperCase() : (ok ? 'ALLOWED' : 'DENIED');
      return `<div class="bm-row" data-anim="rise" data-delay="${(0.18 + i * 0.1).toFixed(2)}">
        <div class="bm-left"><span class="bm-label">${esc(r.label)}</span>${r.detail ? `<span class="bm-detail">${esc(r.detail)}</span>` : ''}</div>
        <span class="${badgeCls}">${esc(badgeTxt)}</span>
      </div>`;
    }).join('');
    return `<div class="card" style="padding:0;width:100%;height:100%;display:flex;align-items:center" data-qa-visual><div class="bm-grid">${items}</div></div>`;
  }
  if (type === 'yaml_code_card') {
    const snippet = scene.code_snippet || 'version: 1\nfs:\n  deny: ["~/.ssh", "~/.aws", ".env"]\nnetwork:\n  default: deny\n  allow: ["api.github.com"]';
    const steps = (scene.steps && scene.steps.length
      ? scene.steps
      : ['Load & hash policy.yaml', 'Apply mount + network rules', 'Verify fail-closed exit']).slice(0, 5);
    const flowHtml = steps.map((s, i) =>
      `<div class="flow-step" data-anim="left" data-delay="${(0.28 + i * 0.14).toFixed(2)}"><span class="flow-num">${i + 1}</span><span>${esc(s)}</span></div>`
    ).join('');
    return `<div class="card" style="padding:0;width:100%;height:100%" data-qa-visual><div class="yaml-split"><pre class="yaml-pre" data-anim="fade" data-delay="0.1">${highlightYaml(snippet)}</pre><div class="flow-col">${flowHtml}</div></div></div>`;
  }
  if (type === 'scorecard_5row') {
    const rows = (scene.boundary_rows && scene.boundary_rows.length
      ? scene.boundary_rows
      : (scene.points || []).map((p) => ({ label: p, status: 'PASS', detail: 'verified' }))
    ).slice(0, 5);
    const finalRows = rows.length ? rows : [
      { label: 'Policy SHA-256 verified', status: 'PASS', detail: 'immutable' },
      { label: 'Secret files hidden', status: 'BLOCKED', detail: '0 leaks' },
      { label: 'Network fail-closed', status: 'BLOCKED', detail: 'enforced' },
    ];
    const html = finalRows.map((r, i) => {
      const deny = /block|deny|fail/i.test(String(r.status || ''));
      return `<div class="score-row" data-anim="rise" data-delay="${(0.18 + i * 0.1).toFixed(2)}">
        <div class="bm-left"><span class="bm-label">${esc(r.label)}</span>${r.detail ? `<span class="bm-detail">${esc(r.detail)}</span>` : ''}</div>
        <span class="${deny ? 'badge-deny' : 'badge-ok'}">${esc(String(r.status || 'PASS').toUpperCase())}</span>
      </div>`;
    }).join('');
    return `<div class="card" style="padding:0;width:100%;height:100%;display:flex;align-items:center" data-qa-visual><div class="score-table">${html}</div></div>`;
  }
  if (type === 'presenter_with_side_callouts') {
    const pills = (scene.callout_pills && scene.callout_pills.length ? scene.callout_pills : (scene.points || [])).slice(0, 4);
    const pillsHtml = pills.map((p, i) => `<div class="presenter-pill" data-anim="left" data-delay="${(0.2 + i * 0.12).toFixed(2)}">${esc(p)}</div>`).join('');
    const pMedia = scene.presenter_media || media;
    const stageHtml = pMedia && pMedia.kind === 'image' && pMedia.image_path
      ? `<img class="kb-media" src="${fileUrl(pMedia.image_path)}" alt="" style="width:100%;height:100%;object-fit:cover">`
      : `<div style="font:800 clamp(22px,3.6vh,42px) var(--font-display);color:var(--primary)">${esc(timeline.brand?.brand_name || 'Presenter')}</div><div style="font:600 clamp(13px,1.9vh,22px) var(--font-mono);color:var(--accent)">LIVE WALKTHROUGH</div>`;
    return `<div class="card" style="padding:0;width:100%;height:100%" data-qa-visual><div class="presenter-stage"><div class="presenter-pills">${pillsHtml}</div><div class="presenter-box">${stageHtml}</div></div></div>`;
  }
  if (type === 'compare_split_card') {
    const left = scene.compare_left || { title: 'Before', items: (scene.points || []).slice(0, 2) };
    const right = scene.compare_right || { title: 'After', items: (scene.features || []).slice(0, 2) };
    const colHtml = (c, cls) => `<div class="compare-col ${cls}" data-anim="rise" data-delay="${cls ? '0.28' : '0.14'}"><div class="compare-title">${esc(c.title)}</div>${(c.items || []).slice(0, 4).map((it) => `<div class="compare-item"><span class="chip-dot"></span><span>${esc(it)}</span></div>`).join('')}</div>`;
    return `<div class="card" style="padding:0;width:100%;height:100%" data-qa-visual><div class="compare-grid">${colHtml(left, '')}${colHtml(right, 'after')}</div></div>`;
  }
  if (type === 'step_flow_diagram') {
    const steps = (scene.steps && scene.steps.length ? scene.steps : (scene.features || scene.points || [])).slice(0, 5);
    const nodes = steps.map((s, i) => `<div class="step-node" data-anim="rise" data-delay="${(0.16 + i * 0.12).toFixed(2)}"><span class="flow-num">${i + 1}</span><div style="font:700 clamp(12px,1.75vh,21px) var(--font-body);color:var(--primary)">${esc(s)}</div></div>`).join('');
    return `<div class="card" style="padding:0;width:100%;height:100%;display:flex;align-items:center" data-qa-visual><div class="step-row">${nodes}</div></div>`;
  }
  if (type === 'spotlight_card_row') {
    const cards = (scene.cards && scene.cards.length
      ? scene.cards
      : (scene.features || scene.points || []).map((f) => ({ title: f, body: '', badge: null }))
    ).slice(0, 4);
    const html = cards.map((c, i) => `<div class="spot-card ${i === 0 ? 'lit' : ''}" data-spot-idx="${i}" data-anim="rise" data-delay="${(0.16 + i * 0.11).toFixed(2)}">${c.badge ? `<span class="badge-ok" style="align-self:flex-start">${esc(c.badge)}</span>` : ''}<div style="font:800 clamp(15px,2.2vh,26px) var(--font-display);color:var(--primary)">${esc(c.title)}</div>${c.body ? `<div style="font:500 clamp(12px,1.65vh,19px) var(--font-body);color:var(--muted)">${esc(c.body)}</div>` : ''}</div>`).join('');
    return `<div class="card" style="padding:0;width:100%;height:100%;display:flex;align-items:center" data-qa-visual><div class="cards-row">${html}</div></div>`;
  }
  if (scene.kind === 'end_card' || scene.layout === 'kinetic_cta') {
    const p = safePalette(timeline.brand?.palette);
    return `<div class="cta-backdrop" data-qa-visual><svg viewBox="0 0 1920 1080" preserveAspectRatio="xMidYMid slice" style="width:100%;height:100%;display:block">
      <defs>
        <radialGradient id="ctaGlow" cx="78%" cy="18%" r="75%">
          <stop offset="0%" stop-color="${p.accent}" stop-opacity="0.22"/>
          <stop offset="55%" stop-color="${p.accent_secondary}" stop-opacity="0.06"/>
          <stop offset="100%" stop-color="${p.background}" stop-opacity="0"/>
        </radialGradient>
      </defs>
      <rect width="1920" height="1080" fill="${p.background}"/>
      <rect width="1920" height="1080" fill="url(#ctaGlow)"/>
      <circle cx="1520" cy="300" r="180" fill="none" stroke="${p.accent}" stroke-width="2" opacity="0.22"/>
    </svg></div>`;
  }
  if (type === 'captured_video_zoom') {
    if (media && media.kind === 'video_frames' && media.video_frames.length) {
      const first = fileUrl(media.video_frames[0]);
      const title = (scene.features && scene.features[0]) || timeline.brand.brand_name;
      return `<div class="device-frame" data-qa-visual>
        <div class="device-bar"><span class="dot" style="background:#ff5f57"></span><span class="dot" style="background:#febc2e"></span><span class="dot" style="background:#28c840"></span><span class="device-title">${esc(timeline.brand.brand_name)} · ${esc(title)} · captured clip</span><span class="callout" id="callout"></span></div>
        <div class="device-body media-slot">
          <img id="videoFrame" class="kb-media" src="${first}" alt="">
          <div class="vignette"></div>
          <div class="cursor" id="cursor"><span class="ripple" id="ripple"></span><svg viewBox="0 0 24 24"><path d="M5 3l14 8-6 1.5L10 19 5 3z" fill="#FFFFFF" stroke="#0b0e14" stroke-width="1.4"/></svg></div>
        </div>
      </div>`;
    }
    if (media && media.kind === 'image' && media.image_path) {
      return `<div class="media-slot" data-qa-visual><img class="kb-media" id="uiShot" src="${fileUrl(media.image_path)}" alt=""><div class="spotlight" id="spotlight"></div></div>`;
    }
  }
  if (type === 'captured_ui_zoom') {
    if (media && media.kind === 'image' && media.image_path) {
      return `<div class="media-slot" data-qa-visual>
        <img class="kb-media" id="uiShot" src="${fileUrl(media.image_path)}" alt="">
        <div class="spotlight" id="spotlight"></div>
        <div class="scanline" id="scanline"></div>
      </div>`;
    }
    if (media && media.kind === 'video_frames' && media.video_frames.length) {
      return `<div class="media-slot" data-qa-visual><img class="kb-media" id="videoFrame" src="${fileUrl(media.video_frames[0])}" alt=""><div class="spotlight" id="spotlight"></div></div>`;
    }
  }
  if (type === 'live_tui_mockup') {
    if (media && media.kind === 'video_frames' && media.video_frames.length) {
      const first = fileUrl(media.video_frames[0]);
      const title = (scene.features && scene.features[0]) || timeline.brand.brand_name;
      return `<div class="device-frame" data-qa-visual>
        <div class="device-bar"><span class="dot" style="background:#ff5f57"></span><span class="dot" style="background:#febc2e"></span><span class="dot" style="background:#28c840"></span><span class="device-title">${esc(timeline.brand.brand_name)} · ${esc(title)} · live TUI</span><span class="callout" id="callout"></span></div>
        <div class="device-body media-slot">
          <img id="videoFrame" class="kb-media" src="${first}" alt="">
          <div class="vignette"></div>
          <div class="cursor" id="cursor"><span class="ripple" id="ripple"></span><svg viewBox="0 0 24 24"><path d="M5 3l14 8-6 1.5L10 19 5 3z" fill="#FFFFFF" stroke="#0b0e14" stroke-width="1.4"/></svg></div>
        </div>
      </div>`;
    }
    const features = (scene.features && scene.features.length ? scene.features : timeline.product_context.feature_names || []).slice(0, 6);
    const points = (scene.points && scene.points.length ? scene.points : features).slice(0, 4);
    const side = features.length
      ? features
      : ['workspace', 'bots', 'session', 'media', 'sandbox', 'skills'];
    const sideHtml = side
      .map((f, i) => `<div class="tui-side-item" data-at="${(0.35 + i * 0.12).toFixed(2)}">${i === 0 ? '▸' : '▪'} ${esc(f)}</div>`)
      .join('');
    const lines = [];
    lines.push(`<div class="tui-line cmd" data-at="0.18">$ ${esc(points[0] || scene.headline)}</div>`);
    points.slice(1).forEach((p, i) => {
      lines.push(
        `<div class="tui-line" data-at="${(0.45 + i * 0.22).toFixed(2)}"><span class="ok">✓</span> ${esc(p)}</div>`
      );
    });
    if (!points.slice(1).length) {
      lines.push(`<div class="tui-line" data-at="0.5"><span class="ok">✓</span> ${esc(scene.body || scene.headline)}</div>`);
    }
    lines.push(`<div class="diff-box" data-at="0.95"><div class="diff-head">Review agent edit · ${esc(timeline.brand.brand_name)}</div><div class="diff-line del">- old: run outside Warden</div><div class="diff-line add">+ new: run inside Warden allowlist</div><div class="diff-actions"><span class="btn-approve" id="approveBtn">Approve</span><span class="btn-deny">Deny</span></div></div>`);
    const metrics = (scene.metrics && scene.metrics.length ? scene.metrics : timeline.product_context.metrics || []).slice(0, 2);
    const status = metrics.length
      ? metrics.map((m) => `${m.label}: ${m.value}`).join(' · ')
      : `${timeline.brand.brand_name} · Warden enforced`;
    return `<div class="tui-window" data-qa-visual>
      <div class="tui-top"><span class="dot" style="background:#ff5f57"></span><span class="dot" style="background:#febc2e"></span><span class="dot" style="background:#28c840"></span><span class="tui-title">${esc(timeline.brand.brand_name)} — ${esc(scene.headline)}</span></div>
      <div class="tui-body">
        <div class="tui-side"><div class="tui-side-label">workspace</div>${sideHtml}</div>
        <div class="tui-main">${lines.join('')}</div>
      </div>
      <div class="tui-status"><span>● ${esc(timeline.brand.brand_name)}</span><span>${esc(status)}</span></div>
    </div>`;
  }
  if (type === 'product_diagram' && String(scene.chart_variant || '').toLowerCase() === 'collapse') {
    const sources = (scene.features && scene.features.length ? scene.features : ['SaaS tab', 'Electron bloat']).filter(Boolean).slice(0, 7);
    const palette = safePalette(timeline.brand?.palette);
    const W = 900, H = 520;
    const hubX = 640, hubY = H / 2, hubW = 200, hubH = 120;
    const srcX = 70, srcW = 250, srcH = 56;
    const gap = (H - 30 - sources.length * srcH) / Math.max(1, sources.length - 1);
    const srcNodes = sources.map((label, i) => {
      const y = 24 + i * (srcH + gap);
      const isBloat = /electron|bloat|heavy/i.test(label);
      const stroke = isBloat ? '#FF7A87' : palette.accent_secondary;
      const sub = isBloat ? '~2 GB runtime' : '';
      const text = wrapLabel(label, 26);
      return { label, sub, x: srcX, y, w: srcW, h: srcH, stroke, isBloat, idx: i,
        cx: srcX + srcW, cy: y + srcH / 2 };
    });
    const paths = srcNodes.map((n) => {
      const x1 = n.cx, y1 = n.cy;
      const x2 = hubX, y2 = hubY;
      const mx = (x1 + x2) / 2;
      return `<path class="diagram-edge" data-i="${n.idx}" d="M ${x1} ${y1} C ${mx} ${y1}, ${mx} ${y2}, ${x2} ${y2}" fill="none" stroke="${n.stroke}" stroke-width="3" stroke-opacity="0.6" stroke-dasharray="340" stroke-dashoffset="340" stroke-linecap="round"/>`;
    }).join('');
    const nodeSvg = srcNodes.map((n) => {
      const tx = n.x + 16;
      const l1 = wrapLabel(n.label, 24)[0] || n.label;
      const l2 = wrapLabel(n.label, 24)[1] || '';
      const labelSvg = l2
        ? `<text x="${tx}" y="${(n.y + 26).toFixed(1)}" fill="${palette.primary}" font-size="17" font-weight="700">${esc(l1)}</text><text x="${tx}" y="${(n.y + 46).toFixed(1)}" fill="${palette.muted}" font-size="14" font-weight="600">${esc(l2)}</text>`
        : `<text x="${tx}" y="${(n.y + (n.sub ? 24 : n.h / 2 + 6)).toFixed(1)}" fill="${palette.primary}" font-size="17" font-weight="700">${esc(l1)}</text>`;
      const subSvg = n.sub ? `<text x="${tx}" y="${(n.y + n.h - 8).toFixed(1)}" fill="#FF7A87" font-size="13" font-weight="700">${esc(n.sub)}</text>` : '';
      return `<g class="diagram-node" data-i="${n.idx}" opacity="0">
        <rect x="${n.x}" y="${n.y.toFixed(1)}" width="${n.w}" height="${n.h}" rx="14" fill="${palette.surface}" stroke="${n.stroke}" stroke-opacity="0.7" stroke-width="2"/>
        ${labelSvg}${subSvg}
      </g>`;
    }).join('');
    const brand = timeline.brand.brand_name;
    return `<div class="card" style="padding:0" data-qa-visual><svg class="diagram-svg" data-qa-visual viewBox="0 0 ${W} ${H}" preserveAspectRatio="xMidYMid meet">
      <defs><radialGradient id="hubGlow" cx="50%" cy="50%" r="60%"><stop offset="0%" stop-color="${palette.accent}" stop-opacity="0.4"/><stop offset="100%" stop-color="${palette.accent}" stop-opacity="0"/></radialGradient></defs>
      <circle cx="${hubX + hubW / 2}" cy="${hubY}" r="170" fill="url(#hubGlow)"/>
      ${paths}
      ${nodeSvg}
      <g class="diagram-hub" data-i="hub" opacity="0">
        <rect x="${hubX}" y="${(hubY - hubH / 2).toFixed(1)}" width="${hubW}" height="${hubH}" rx="20" fill="${palette.surface}" stroke="${palette.accent}" stroke-width="3"/>
        <text x="${hubX + hubW / 2}" y="${(hubY - 8).toFixed(1)}" text-anchor="middle" fill="${palette.primary}" font-size="24" font-weight="800">${esc(brand)}</text>
        <text x="${hubX + hubW / 2}" y="${(hubY + 26).toFixed(1)}" text-anchor="middle" fill="${palette.accent}" font-size="20" font-weight="800">one Rust binary</text>
      </g>
    </svg></div>`;
  }
  if (type === 'product_diagram') {
    // Hard cap radial circle-shield diagram to max 1 scene per video.
    const firstDiagramIdx = (timeline.scenes || []).findIndex(
      (s) => s.visual_type === 'product_diagram' || !s.visual_type
    );
    if (firstDiagramIdx !== -1 && idx !== firstDiagramIdx) {
      const ROTATION = ['svg_flow_draw', 'stacked_deck', 'spotlight_modal', 'compare_split_card', 'stat_card'];
      const pick = ROTATION[Math.abs(idx) % ROTATION.length];
      const items = (scene.features && scene.features.length ? scene.features : scene.points || [scene.headline]).slice(0, 4);
      if (pick === 'svg_flow_draw') {
        const nodes = items.map((s, i) => `<div class="step-node" data-anim="rise" data-delay="${(0.16 + i * 0.12).toFixed(2)}"><span class="flow-num">${i + 1}</span><div style="font:700 clamp(12px,1.75vh,21px) var(--font-body);color:var(--primary)">${esc(s)}</div></div>`).join('');
        return `<div class="card" style="padding:0;width:100%;height:100%;display:flex;align-items:center" data-qa-visual data-alt-visual="svg_flow_draw"><div class="step-row">${nodes}</div></div>`;
      }
      if (pick === 'stacked_deck') {
        const cards = items.map((s, i) => `<div class="spot-card ${i === 0 ? 'lit' : ''}" data-anim="rise" data-delay="${(0.14 + i * 0.1).toFixed(2)}"><div style="font:700 clamp(14px,2.1vh,24px) var(--font-display);color:var(--primary)">${esc(s)}</div></div>`).join('');
        return `<div class="card" style="padding:0;width:100%;height:100%;display:flex;align-items:center" data-qa-visual data-alt-visual="stacked_deck"><div class="cards-row">${cards}</div></div>`;
      }
      if (pick === 'compare_split_card') {
        const mid = Math.max(1, Math.ceil(items.length / 2));
        const col = (arr, cls, title) => `<div class="compare-col ${cls}"><div class="compare-title">${title}</div>${arr.map((it) => `<div class="compare-item"><span class="chip-dot"></span><span>${esc(it)}</span></div>`).join('')}</div>`;
        return `<div class="card" style="padding:0;width:100%;height:100%" data-qa-visual data-alt-visual="compare_split_card"><div class="compare-grid">${col(items.slice(0, mid), '', 'Before')}${col(items.slice(mid), 'after', 'After')}</div></div>`;
      }
      if (pick === 'stat_card') {
        return `<div class="card" style="padding:4vh;width:100%;height:100%;display:flex;flex-direction:column;justify-content:center;gap:1.5vh" data-qa-visual data-alt-visual="stat_card"><div style="font:800 clamp(24px,3.6vh,44px) var(--font-display);color:var(--primary)">${esc(items[0] || scene.headline)}</div><div style="font:500 clamp(14px,1.9vh,22px) var(--font-mono);color:var(--muted)">${esc(items.slice(1).join(' · '))}</div></div>`;
      }
      return `<div class="card" style="padding:4vh;width:100%;height:100%;display:flex;flex-direction:column;justify-content:center;gap:2vh" data-qa-visual data-alt-visual="spotlight_modal"><div style="font:800 clamp(22px,3.2vh,38px) var(--font-display);color:var(--primary)">${esc(items[0] || scene.headline)}</div>${items.slice(1).map((s) => `<div style="font:500 clamp(14px,2vh,22px) var(--font-body);color:var(--muted)">• ${esc(s)}</div>`).join('')}</div>`;
    }
    let nodes = (scene.features && scene.features.length ? scene.features : timeline.product_context?.feature_names || []).filter(Boolean).slice(0, 4);
    if (!nodes.length) nodes = [timeline.brand.brand_name + ' core', 'Agents', 'Sandbox'];
    const W = 900;
    const H = 520;
    const cx = W / 2;
    const cy = H / 2;
    const brand = timeline.brand.brand_name;
    const palette = safePalette(timeline.brand?.palette);
    const positions = nodes.map((_, i) => {
      const angle = (-Math.PI / 2) + (i * 2 * Math.PI) / nodes.length;
      const rx = 290;
      const ry = 170;
      return { x: cx + Math.cos(angle) * rx, y: cy + Math.sin(angle) * ry };
    });
    const edges = positions
      .map(
        (p, i) =>
          `<line class="diagram-edge" data-i="${i}" x1="${cx}" y1="${cy}" x2="${p.x.toFixed(1)}" y2="${p.y.toFixed(1)}" stroke="${palette.accent}" stroke-width="3" stroke-opacity="0.55" stroke-dasharray="320" stroke-dashoffset="320" stroke-linecap="round"/>`
      )
      .join('');
    const nodeSvg = positions
      .map((p, i) => {
        const label = nodes[i];
        const lines = wrapLabel(label, 17);
        const boxW = 260;
        const boxH = 84;
        const bx = p.x - boxW / 2;
        const by = p.y - boxH / 2;
        const icon = ICON_PATHS[i % ICON_PATHS.length];
        const stroke = i % 2 ? palette.accent_secondary : palette.accent;
        const textX = (bx + 66).toFixed(1);
        const textSvg = lines.length <= 1
          ? `<text x="${textX}" y="${(by + 50).toFixed(1)}" fill="${palette.primary}" font-size="18" font-weight="700">${esc(lines[0] || '')}</text>`
          : `<text x="${textX}" y="${(by + 37).toFixed(1)}" fill="${palette.primary}" font-size="18" font-weight="700">${esc(lines[0])}</text><text x="${textX}" y="${(by + 60).toFixed(1)}" fill="${palette.primary}" font-size="18" font-weight="700">${esc(lines[1])}</text>`;
        return `<g class="diagram-node" data-i="${i}" opacity="0">
          <rect x="${bx.toFixed(1)}" y="${by.toFixed(1)}" width="${boxW}" height="${boxH}" rx="18" fill="${palette.surface}" stroke="${stroke}" stroke-opacity="0.65" stroke-width="2"/>
          <g transform="translate(${(bx + 18).toFixed(1)},${(by + 28).toFixed(1)}) scale(1.2)"><path d="${icon}" fill="none" stroke="${stroke}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></g>
          ${textSvg}
        </g>`;
      })
      .join('');
    return `<div class="card" style="padding:0" data-qa-visual><svg class="diagram-svg" data-qa-visual viewBox="0 0 ${W} ${H}" preserveAspectRatio="xMidYMid meet">
      <defs><radialGradient id="hubGlow" cx="50%" cy="50%" r="50%"><stop offset="0%" stop-color="${palette.accent}" stop-opacity="0.35"/><stop offset="100%" stop-color="${palette.accent}" stop-opacity="0"/></radialGradient></defs>
      <circle cx="${cx}" cy="${cy}" r="150" fill="url(#hubGlow)"/>
      ${edges}
      <g class="diagram-hub" data-i="hub" opacity="0">
        <circle cx="${cx}" cy="${cy}" r="92" fill="${palette.surface}" stroke="${palette.accent}" stroke-width="3"/>
        <g transform="translate(${cx - 24},${cy - 46}) scale(2)"><path d="${ICON_PATHS[0]}" fill="none" stroke="${palette.accent}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></g>
        <text x="${cx}" y="${cy + 56}" text-anchor="middle" fill="${palette.primary}" font-size="28" font-weight="800">${esc(brand.slice(0, 14))}</text>
      </g>
      ${nodeSvg}
    </svg></div>`;
  }
  if (type === 'metric_chart') {
    const isCleanMetric = (m) => {
      if (!m) return false;
      const label = String(m.label || '').trim();
      const val = String(m.value || '').trim();
      if (!label || label.length > 28) return false;
      if (/\b0[67][0-7]{2}\b/.test(label) || /\b0[67][0-7]{2}\b/.test(val)) return false;
      if (val.includes('->') || val.includes('→') || /tools that|seconds|lockfile/i.test(label) || /lockfile/i.test(val)) return false;
      const num = typeof m.numeric === 'number' && isFinite(m.numeric)
        ? m.numeric
        : parseFloat(val.replace(/,/g, '').replace(/[^0-9.]/g, ''));
      return isFinite(num);
    };
    // Render strictly from explicit storyboard metrics — never inject scraped README junk.
    let metrics = (scene.metrics || [])
      .filter(isCleanMetric)
      .slice(0, 4);
    const chartVariant = String(scene.chart_variant || '').toLowerCase();
    const metricUnit = (value) => {
      const match = String(value || '').trim().match(/(%|[A-Za-z]+)\s*$/);
      return match ? match[1].toLowerCase() : '';
    };
    const mixedHorizontalUnits = () => {
      const units = metrics.map((m) => metricUnit(m.value)).filter(Boolean);
      return units.length >= 2 && units.some((u) => u !== units[0]);
    };
    if (chartVariant === 'horizontal_bars' && mixedHorizontalUnits()) {
      const palette = safePalette(timeline.brand?.palette);
      const rows = metrics.map((m, i) => {
        const color = i % 2 ? palette.accent_secondary : palette.accent;
        return `<div class="stat-row" data-qa-text style="display:flex;justify-content:space-between;gap:16px;padding:10px 0;border-bottom:1px solid color-mix(in srgb, ${palette.muted} 28%, transparent)">
          <span style="color:${palette.primary};font-weight:700">${esc(m.label)}</span>
          <span style="color:${color};font-weight:800">${esc(m.value)}</span>
        </div>`;
      }).join('');
      return `<div class="card" data-qa-visual style="padding:28px 32px">${rows}</div>`;
    }
    if (chartVariant === 'horizontal_bars') {
      if (!metrics.length) metrics = [{ label: 'Scenes', value: String(timeline.scenes.length), numeric: timeline.scenes.length }];
      const palette = safePalette(timeline.brand?.palette);
      const W = 900, H = 520;
      const padT = 56, padB = 46;
      const chartH = H - padT - padB;
      const labelX = 30, labelW = 185, valueW = 170;
      const x0 = labelX + labelW + 26;
      const chartW = W - x0 - valueW - 24;
      const numeric = metrics.map((m) => {
        if (typeof m.numeric === 'number' && isFinite(m.numeric)) return Math.max(0, m.numeric);
        const parsed = parseFloat(String(m.value).replace(/,/g, '').replace(/[^0-9.]/g, ''));
        return isFinite(parsed) ? parsed : 0;
      });
      const maxVal = Math.max(...numeric, 1);
      const n = metrics.length;
      const slot = chartH / n;
      const barH = Math.min(58, slot * 0.52);
      const bars = metrics.map((m, i) => {
        const len = Math.max(14, (numeric[i] / maxVal) * chartW);
        const y = padT + slot * i + (slot - barH) / 2;
        const color = i % 2 ? palette.accent_secondary : palette.accent;
        const rawLabel = String(m.label || '');
        const label = rawLabel.length > 24 ? rawLabel.slice(0, 23) + '…' : rawLabel;
        return `<g class="chart-bar" data-orient="h" data-i="${i}">
          <text x="${labelX}" y="${(y + barH / 2 + 7).toFixed(1)}" fill="${palette.primary}" font-size="18" font-weight="700">${esc(label)}</text>
          <rect x="${x0}" y="${y.toFixed(1)}" data-w="${len.toFixed(1)}" width="0" height="${barH.toFixed(1)}" rx="10" fill="${color}" opacity="0.92"/>
          <text x="${W - 16}" y="${(y + barH / 2 + 8).toFixed(1)}" text-anchor="end" fill="${palette.primary}" font-size="20" font-weight="800">${esc(m.value)}</text>
        </g>`;
      }).join('');
      return `<div class="card" style="padding:0" data-qa-visual><svg class="chart-svg" data-qa-visual viewBox="0 0 ${W} ${H}" preserveAspectRatio="xMidYMid meet">
        <line x1="${x0}" y1="${padT - 14}" x2="${x0}" y2="${padT + chartH}" stroke="${palette.muted}" stroke-opacity="0.35" stroke-width="2"/>
        ${bars}
      </svg></div>`;
    }
    if (!metrics.length) metrics = [{ label: 'Scenes', value: String(timeline.scenes.length), numeric: timeline.scenes.length }];
    const palette = safePalette(timeline.brand?.palette);
    const W = 900;
    const H = 520;
    const padL = 70;
    const padR = 40;
    const padT = 90;
    const padB = 130;
    const chartW = W - padL - padR;
    const chartH = H - padT - padB;
    const numeric = metrics.map((m) => {
      if (typeof m.numeric === 'number' && isFinite(m.numeric)) return Math.max(0, m.numeric);
      const parsed = parseFloat(String(m.value).replace(/,/g, '').replace(/[^0-9.]/g, ''));
      return isFinite(parsed) ? parsed : 0;
    });
    const maxVal = Math.max(...numeric, 1);
    const n = metrics.length;
    const slot = chartW / n;
    const barW = Math.min(150, slot * 0.56);
    const bars = metrics
      .map((m, i) => {
        const h = Math.max(18, (numeric[i] / maxVal) * chartH);
        const x = padL + slot * i + (slot - barW) / 2;
        const y = padT + chartH - h;
        const color = i % 2 ? palette.accent_secondary : palette.accent;
        const label = String(m.label || '').length > 20 ? String(m.label).slice(0, 19) + '…' : String(m.label || '');
        return `<g class="chart-bar" data-i="${i}">
          <rect x="${x.toFixed(1)}" y="${y.toFixed(1)}" data-h="${h.toFixed(1)}" data-y="${y.toFixed(1)}" width="${barW.toFixed(1)}" height="${h.toFixed(1)}" rx="12" fill="${color}" opacity="0.92"/>
          <text x="${(x + barW / 2).toFixed(1)}" y="${(y - 16).toFixed(1)}" text-anchor="middle" fill="${palette.primary}" font-size="30" font-weight="800">${esc(m.value)}</text>
          <text x="${(x + barW / 2).toFixed(1)}" y="${(padT + chartH + 38).toFixed(1)}" text-anchor="middle" fill="${palette.muted}" font-size="19" font-weight="600">${esc(label)}</text>
        </g>`;
      })
      .join('');
    return `<div class="card" style="padding:0" data-qa-visual><svg class="chart-svg" data-qa-visual viewBox="0 0 ${W} ${H}" preserveAspectRatio="xMidYMid meet">
      <line x1="${padL}" y1="${padT + chartH}" x2="${W - padR}" y2="${padT + chartH}" stroke="${palette.muted}" stroke-opacity="0.35" stroke-width="2"/>
      <line x1="${padL}" y1="${padT}" x2="${padL}" y2="${padT + chartH}" stroke="${palette.muted}" stroke-opacity="0.35" stroke-width="2"/>
      ${bars}
    </svg></div>`;
  }
  if (type === 'editorial_art') {
    if (media && media.kind === 'image' && media.image_path) {
      return `<div class="media-slot" data-qa-visual><img class="kb-media" id="uiShot" src="${fileUrl(media.image_path)}" alt=""><div class="spotlight" id="spotlight"></div></div>`;
    }
    const palette = safePalette(timeline.brand?.palette);
    return `<div class="editorial-fallback" data-qa-visual><svg viewBox="0 0 900 520" preserveAspectRatio="xMidYMid slice">
      <circle cx="680" cy="150" r="180" fill="none" stroke="${palette.accent}" stroke-width="3" opacity="0.55"/>
      <circle cx="680" cy="150" r="110" fill="none" stroke="${palette.accent_secondary}" stroke-width="3" opacity="0.5"/>
      <rect x="150" y="200" width="260" height="190" rx="34" fill="${palette.surface}" stroke="${palette.accent}" stroke-width="3" opacity="0.9"/>
      <path d="M180 320 L250 260 L300 290 L380 220" fill="none" stroke="${palette.accent_secondary}" stroke-width="5" stroke-linecap="round" stroke-linejoin="round"/>
      <circle cx="180" cy="320" r="9" fill="${palette.accent}"/><circle cx="250" cy="260" r="9" fill="${palette.accent}"/><circle cx="300" cy="290" r="9" fill="${palette.accent}"/><circle cx="380" cy="220" r="9" fill="${palette.accent}"/>
    </svg></div>`;
  }
  // Limit `product_diagram` (4-node radial shield SVG) to max 1 scene per video.
  // Rotate deterministically through varied motion containers for any other unmatched scene.
  const firstDiagramIdx = (timeline.scenes || []).findIndex(
    (s) => s.visual_type === 'product_diagram' || !s.visual_type
  );
  if (idx === firstDiagramIdx || firstDiagramIdx === -1) {
    return buildVisual(timeline, { ...scene, visual_type: 'product_diagram' }, idx);
  }
  const ROTATION = ['svg_flow_draw', 'stacked_deck', 'spotlight_modal', 'tilted_stage_pan'];
  const pick = ROTATION[Math.abs(idx) % ROTATION.length];
  const items = (scene.features && scene.features.length ? scene.features : scene.points || [scene.headline]).slice(0, 4);
  if (pick === 'svg_flow_draw') {
    const nodes = items.map((s, i) => `<div class="step-node" data-anim="rise" data-delay="${(0.16 + i * 0.12).toFixed(2)}"><span class="flow-num">${i + 1}</span><div style="font:700 clamp(12px,1.75vh,21px) var(--font-body);color:var(--primary)">${esc(s)}</div></div>`).join('');
    return `<div class="card" style="padding:0;width:100%;height:100%;display:flex;align-items:center" data-qa-visual data-alt-visual="svg_flow_draw"><div class="step-row">${nodes}</div></div>`;
  }
  if (pick === 'stacked_deck') {
    const cards = items.map((s, i) => `<div class="spot-card ${i === 0 ? 'lit' : ''}" data-anim="rise" data-delay="${(0.14 + i * 0.1).toFixed(2)}"><div style="font:700 clamp(14px,2.1vh,24px) var(--font-display);color:var(--primary)">${esc(s)}</div></div>`).join('');
    return `<div class="card" style="padding:0;width:100%;height:100%;display:flex;align-items:center" data-qa-visual data-alt-visual="stacked_deck"><div class="cards-row">${cards}</div></div>`;
  }
  if (pick === 'spotlight_modal') {
    const focus = items[0] || scene.headline;
    return `<div class="card" style="padding:4vh;width:100%;height:100%;display:flex;flex-direction:column;justify-content:center;gap:2vh" data-qa-visual data-alt-visual="spotlight_modal"><div style="font:800 clamp(22px,3.2vh,38px) var(--font-display);color:var(--primary)">${esc(focus)}</div>${items.slice(1).map((s) => `<div style="font:500 clamp(14px,2vh,22px) var(--font-body);color:var(--muted)">• ${esc(s)}</div>`).join('')}</div>`;
  }
  return `<div class="card" style="padding:3vh;width:100%;height:100%;display:flex;flex-direction:column;justify-content:center;gap:1.6vh" data-qa-visual data-alt-visual="tilted_stage_pan">${items.map((s, i) => `<div class="bm-row" data-anim="left" data-delay="${(0.14 + i * 0.1).toFixed(2)}"><span class="bm-label">${esc(s)}</span></div>`).join('')}</div>`;
}

function buildLayout(timeline, scene, idx, visual) {
  const headline = `<h1 class="headline hl-${scene.layout === 'split_feature' || scene.layout === 'three_card_bento' ? 'title' : scene.layout === 'kinetic_cta' ? 'hero' : 'mid'}" data-qa-text data-anim="rise" data-delay="0.12">${esc(scene.headline)}</h1>`;
  const body = scene.body
    ? `<p class="body" data-qa-text data-anim="rise" data-delay="0.2">${esc(scene.body)}</p>`
    : '';
  const layout = scene.layout;
  if (layout === 'mascot_beat') {
    return `<div class="layout" style="flex-direction:column;align-items:center;justify-content:center;gap:22px">
      ${visual}
      ${headline}
    </div>`;
  }
  if (layout === 'title_hook') {
    return `<div class="safe layout-cta">
      <div class="cta-inner" data-qa-visual>
        <div class="cta-eyebrow" data-qa-text data-anim="fade" data-delay="0.06">${esc(scene.eyebrow || timeline.brand?.brand_name || '')}</div>
        <h1 class="headline hl-hero" data-qa-text data-anim="rise" data-delay="0.12">${esc(scene.headline)}</h1>
        ${body}
        ${chipsHtml(scene.points, 3)}
        ${ctaRowHtml(scene, 0.34, timeline)}
      </div>
    </div>`;
  }
  if (layout === 'kinetic_headline_caption') {
    const words = String(scene.headline || '').trim().split(/\s+/).slice(0, 6).join(' ');
    return `<div class="safe mp-kinetic">
      <div class="mp-kinetic-mask"><h1 class="mp-kinetic-line" id="kineticLine" data-qa-text>${esc(words)}</h1></div>
      ${scene.body ? `<p class="mp-kinetic-sub" data-qa-text data-anim="fade" data-delay="0.25">${esc(scene.body)}</p>` : ''}
    </div>`;
  }
  if (layout === 'tilted_stage_pan') {
    return `<div class="safe mp-tilted-wrap">
      <div class="mp-tilted-stage" id="tiltedStage" data-qa-visual>${visual}<div class="mp-tilted-scrim"></div></div>
    </div>`;
  }
  if (layout === 'spotlight_modal') {
    return `<div class="safe mp-spot-wrap">
      <div class="mp-spot-bg">${visual}</div>
      <div class="mp-spot-modal" id="spotModal" data-qa-visual>
        ${headline}
        ${body}
      </div>
    </div>`;
  }
  if (layout === 'cursor_action_toast') {
    const actionLabel = esc(scene.cta_label || 'APPROVE');
    return `<div class="safe mp-cursor-wrap">
      <div class="mp-cursor-panel" data-qa-visual>
        ${headline}
        ${body}
        <button class="mp-action-btn" id="mpActionBtn" type="button">${actionLabel}</button>
        <div class="mp-action-ripple" id="mpActionRipple"></div>
        <svg class="mp-vector-cursor" id="mpVectorCursor" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M4 2l16 10-7 2-3 7z" fill="#FFFFFF" stroke="#080808" stroke-width="1.5"/>
        </svg>
        <div class="mp-action-toast" id="mpActionToast">✓ APPROVED</div>
      </div>
    </div>`;
  }
  if (layout === 'stacked_deck') {
    const items = (scene.points && scene.points.length ? scene.points : [scene.headline, scene.body || 'Step two', 'Verified']).slice(0, 3);
    const strips = items.map((pt, i) => `
      <div class="mp-deck-strip" data-deck-idx="${i}" data-tilt="${i % 2 === 0 ? '-1.4' : '1.4'}">
        <span class="mp-deck-num">0${i + 1}</span>
        <span class="body" style="color:var(--primary);font-weight:700" data-qa-text>${esc(pt)}</span>
      </div>`).join('');
    return `<div class="safe mp-deck">${strips}</div>`;
  }
  if (layout === 'svg_flow_draw') {
    const steps = (scene.points && scene.points.length ? scene.points : ['Capture', 'Plan', 'Render', 'Verify']).slice(0, 4);
    const nodes = steps.map((label, i) => {
      const cx = 160 + i * 240;
      return `<line class="mp-flow-edge" x1="${cx + 56}" y1="180" x2="${cx + 184}" y2="180" stroke="var(--accent)" stroke-width="3" stroke-dasharray="140" stroke-dashoffset="140" ${i === steps.length - 1 ? 'style="display:none"' : ''}/>
        <g class="mp-flow-node" data-flow-idx="${i}" opacity="0">
          <circle cx="${cx}" cy="180" r="52" fill="var(--surface)" stroke="var(--primary)" stroke-width="2"/>
          <text x="${cx}" y="185" text-anchor="middle" fill="var(--primary)" font-family="var(--font-mono)" font-size="18" font-weight="700">${esc(label.slice(0, 10))}</text>
        </g>`;
    }).join('');
    return `<div class="safe mp-flow-wrap">
      ${headline}
      <svg viewBox="0 0 1040 360" width="100%" height="62%" data-qa-visual aria-label="Flow diagram">${nodes}</svg>
    </div>`;
  }
  if (layout === 'ken_burns_archival') {
    const meta = esc(scene.eyebrow || timeline.brand?.brand_name || 'ARCHIVE');
    return `<div class="safe mp-kb-wrap" data-qa-visual>
      <div class="kb-media" id="mpKbMedia" style="width:100%;height:100%">${visual}</div>
      <div class="mp-kb-vignette"></div>
      <div class="mp-kb-meta" data-qa-text>${meta}</div>
    </div>`;
  }
  if (layout === 'quote_pull') {
    const attr = esc(scene.eyebrow || timeline.brand?.brand_name || '');
    return `<div class="safe mp-quote">
      <div class="mp-quote-rule" id="mpQuoteRule"></div>
      <blockquote class="mp-quote-text" data-qa-text data-anim="rise" data-delay="0.14">“${esc(scene.headline)}”</blockquote>
      ${attr ? `<p class="mp-quote-attr" data-qa-text data-anim="fade" data-delay="0.32">— ${attr}</p>` : ''}
    </div>`;
  }
  if (layout === 'full_bleed_hero') {
    // Prevent un-scrimmed body text over a centered diagram SVG (00:47 overlap bug).
    const isDiagram = ['product_diagram', 'sprawl_collapse_diagram', 'metric_chart', 'boundary_matrix', 'yaml_code_card', 'scorecard_5row', 'compare_split_card', 'step_flow_diagram', 'spotlight_card_row'].includes(scene.visual_type);
    if (isDiagram) {
      return `<div class="safe layout-split">
        <div class="card copy-card stack">
          ${headline}
          ${body}
          ${chipsHtml(scene.points, 3)}
          ${ctaRowHtml(scene, 0.34, timeline)}
        </div>
        <div class="visual-card">${visual}</div>
      </div>`;
    }
    return `<div class="fullbleed-visual"><div class="visual-fill">${visual}</div></div>
      <div class="safe layout-fullbleed">
        <div class="hero-copy stack">
          ${headline}
          ${body}
          ${chipsHtml(scene.points, 3)}
          ${ctaRowHtml(scene, 0.34, timeline)}
        </div>
      </div>`;
  }
  if (layout === 'split_feature') {
    return `<div class="safe layout-split">
      <div class="card copy-card stack">
        ${headline}
        ${body}
        ${chipsHtml(scene.points, 4)}
        ${ctaRowHtml(scene, 0.34, timeline)}
      </div>
      <div class="visual-card">${visual}</div>
    </div>`;
  }
  if (layout === 'split_diagram') {
    return `<div class="safe layout-split">
      <div class="visual-card">${visual}</div>
      <div class="card copy-card stack">
        ${headline}
        ${body}
        ${chipsHtml(scene.points, 4)}
        ${ctaRowHtml(scene, 0.34, timeline)}
      </div>
    </div>`;
  }
  if (layout === 'centered_ui_showcase') {
    return `<div class="safe layout-centered">
      <div class="center-head stack">${headline}${body}</div>
      <div class="center-visual">${visual}</div>
      <div class="center-chips chips" data-qa-text data-anim="rise" data-delay="0.26">${(scene.points || [])
        .slice(0, 4)
        .map((p) => `<span class="chip"><span class="chip-dot"></span>${esc(p)}</span>`)
        .join('')}</div>
    </div>`;
  }
  if (layout === 'three_card_bento') {
    return `<div class="safe layout-bento">
      <div class="card bento-head">${headline}${body}</div>
      <div class="bento-visual">${visual}</div>
      <div class="card bento-points">
        ${pointsRows(scene, 5)}
        ${ctaRowHtml(scene, 0.4, timeline)}
      </div>
    </div>`;
  }
  if (layout === 'live_tui_mockup') {
    return `<div class="safe layout-split layout-tui">
      <div class="card copy-card stack">
        ${headline}
        ${body}
        ${chipsHtml(scene.points, 4)}
        ${ctaRowHtml(scene, 0.34, timeline)}
      </div>
      <div class="visual-card visual-card-tui">${visual}</div>
    </div>`;
  }
  if (layout === 'metric_spotlight') {
    const metrics = (scene.metrics && scene.metrics.length ? scene.metrics : timeline.product_context.metrics || []).slice(0, 2);
    let stat = '';
    if (metrics.length >= 2) {
      const parseNum = (m) => {
        if (typeof m.numeric === 'number' && isFinite(m.numeric)) return m.numeric;
        const n = parseFloat(String(m.value || '').replace(/,/g, '').replace(/[^0-9.-]/g, ''));
        return isFinite(n) ? n : NaN;
      };
      const fromVal = parseNum(metrics[0]);
      const toVal = parseNum(metrics[1]);
      const unitMatch = String(metrics[0].value || '').match(/([A-Za-z%]+)\s*$/);
      const unit = unitMatch ? ` ${unitMatch[1]}` : '';
      const pct = fromVal > 0 && isFinite(toVal)
        ? Math.round(((toVal - fromVal) / fromVal) * 100)
        : null;
      const lbl = String(metrics[0].label || '').replace(/·\s*before\s*$/i, '').trim() || metrics[0].label;
      if (isFinite(fromVal) && isFinite(toVal) && fromVal !== toVal) {
        stat = `<div class="stat-big" data-qa-text data-anim="scale" data-delay="0.26"><span class="num" id="heroCounter" data-from="${fromVal}" data-to="${toVal}" data-unit="${esc(unit)}">${esc(Math.round(fromVal).toLocaleString('en-US') + unit)}</span><span class="lbl" id="heroCounterLbl" data-base="${esc(lbl)}" data-delta="${pct !== null ? `${pct}%` : ''}">${esc(lbl)}${pct !== null ? ` · ${pct}%` : ''}</span></div>`;
      } else {
        stat = `<div class="stat-big" data-qa-text data-anim="scale" data-delay="0.26"><span class="num">${esc(metrics[0].value)}</span><span class="lbl">${esc(metrics[0].label)}</span></div>`;
      }
    } else if (metrics.length === 1) {
      stat = `<div class="stat-big" data-qa-text data-anim="scale" data-delay="0.26"><span class="num">${esc(metrics[0].value)}</span><span class="lbl">${esc(metrics[0].label)}</span></div>`;
    }
    return `<div class="safe layout-metric">
      <div class="metric-copy stack">${headline}${body}${stat}${ctaRowHtml(scene)}</div>
      <div class="metric-panel">${visual}</div>
    </div>`;
  }
  // kinetic_cta — clean end card without faint ghost chips behind the headline.
  return `<div class="safe layout-cta">
      <div class="cta-inner">
        <div class="cta-eyebrow" data-qa-text data-anim="fade" data-delay="0.08">${esc(scene.eyebrow)}</div>
        <h1 class="headline hl-hero" data-qa-text data-anim="scale" data-delay="0.14">${esc(scene.headline)}</h1>
        ${body}
        ${ctaRowHtml(scene, 0.4, timeline)}
      </div>
    </div>`;
}

function buildCaptions(scene, timeline) {
  const capMode = String(timeline?.caption_mode || timeline?.brand?.caption_mode || '').toLowerCase();
  if (
    capMode === 'none' ||
    capMode === 'kinetic_headline' ||
    scene.layout === 'kinetic_headline_caption'
  ) {
    return '';
  }
  if (!scene.captions || !scene.captions.length) return '';
  const beats = scene.captions
    .map(
      (c, bi) =>
        `<span class="cap-beat" data-bi="${bi}" data-start="${c.start.toFixed(3)}" data-end="${c.end.toFixed(3)}">${c.words
          .map(
            (w) =>
              `<span class="word" data-ws="${w.start.toFixed(3)}" data-we="${w.end.toFixed(3)}">${esc(w.text)}</span>`
          )
          .join(' ')}</span>`
    )
    .join('');
  return `<div class="caption-bar" id="captionBar" data-qa-text data-anim="fade" data-delay="0.05">${beats}</div>`;
}

function visualScript(timeline, scene, idx) {
  const frames = scene.media && scene.media.kind === 'video_frames' ? scene.media.video_frames : [];
  const frameUrls = frames.map((f) => registerAssetUrl(f));
  const frameFps = scene.media ? scene.media.frame_fps || timeline.capture_fps : timeline.capture_fps;
  const rects = scene.focus_rects || [];
  const styleKit = resolveStyleKit(timeline);
  const useMascot = styleKit === 'mascot-2d' || scene.layout === 'mascot_beat';
  const mascotUrl = useMascot ? registerAssetUrl(MASCOT_RIG_PATH) : '';
  const mascotConfig = useMascot ? buildMascotConfig(timeline, scene) : null;
  const hasVideo = frames.length > 0;
  const hasUiShot = !!(scene.media && scene.media.image_path);
  return `
(function(){
  const FRAMES = ${JSON.stringify(frameUrls)};
  const FRAME_FPS = ${JSON.stringify(frameFps)};
  const RECTS = ${JSON.stringify(rects)};
  const IS_PRESENTER = ${JSON.stringify(timeline.mode === 'presenter')};
  const DUR = ${JSON.stringify(scene.duration)};
  const MASCOT_ENABLED = ${JSON.stringify(useMascot)};
  const MASCOT_URL = ${JSON.stringify(mascotUrl)};
  const MASCOT_CONFIG = ${JSON.stringify(mascotConfig)};
  let mascotModPromise = null;
  const clamp01 = (v) => Math.max(0, Math.min(1, v));
  const easeOut = (t) => 1 - Math.pow(1 - clamp01(t), 3);
  const easeInOut = (t) => { t = clamp01(t); return t < 0.5 ? 4*t*t*t : 1 - Math.pow(-2*t+2, 3)/2; };
  let lastFrameSrc = '';
  window.__visualAt = async (t) => {
    if (MASCOT_ENABLED && MASCOT_URL) {
      const el = document.getElementById('mascotStage');
      if (el) {
        if (!mascotModPromise) mascotModPromise = import(MASCOT_URL).catch(() => null);
        const mod = await mascotModPromise;
        if (mod && typeof mod.renderMascotSvg === 'function') {
          el.innerHTML = mod.renderMascotSvg(MASCOT_CONFIG, t);
        }
      }
    }
    if (FRAMES.length) {
      const total = FRAMES.length;
      // No blank-loop rule: clamp onto the last clean frame instead of wrapping back to t=0.
      const f = Math.min(total - 1, Math.max(0, Math.floor(t * FRAME_FPS)));
      const src = FRAMES[f];
      const img = document.getElementById('videoFrame');
      if (img && src !== lastFrameSrc) {
        lastFrameSrc = src;
        img.src = src;
        try { await img.decode(); } catch {}
      }
      if (img) {
        // Macro zoom toward focus_rects with an animated cursor + callout.
        let target = { x: 960, y: 540, w: 1920, h: 1080, label: '', t: 0.4 };
        let hasFocus = false;
        if (RECTS.length) {
          const sorted = RECTS.slice().sort((a,b)=>a.t-b.t);
          let active = null;
          for (const r of sorted) { if (r.t <= t + 0.25) active = r; }
          if (active && active.w > 4 && active.h > 4) { target = active; hasFocus = true; }
        }
        const local = Math.max(0, t - (target.t || 0));
        const p = hasFocus ? easeInOut(clamp01((local - 0.05) / 0.7)) : 0;
        const fw = 1 - target.w / 1920;
        const fh = 1 - target.h / 1080;
        // With an active focus rect: macro zoom onto the clicked DOM box. Without:
        // gentle Ken Burns 1.0 -> 1.06 so the real captured footage stays crisp.
        const macro = 1.02 + (Math.min(2.1, Math.max(1.25, 0.62 / Math.max(0.16, Math.min(fw, fh)))) - 1.02) * p;
        const kb = 1 + 0.06 * easeInOut(clamp01(t / Math.max(0.1, DUR)));
        const zoom = hasFocus ? macro : kb;
        const cx = ((target.x + target.w / 2) / 1920) * 100;
        const cy = ((target.y + target.h / 2) / 1080) * 100;
        const ox = hasFocus ? 50 + (Math.max(8, Math.min(92, cx)) - 50) * p : 50;
        const oy = hasFocus ? 50 + (Math.max(10, Math.min(90, cy)) - 50) * p : 50;
        img.style.transformOrigin = ox.toFixed(2) + '% ' + oy.toFixed(2) + '%';
        img.style.transform = 'scale(' + zoom.toFixed(4) + ')';
        const cursor = document.getElementById('cursor');
        const callout = document.getElementById('callout');
        if (cursor) {
          const px = cx + Math.sin(t * 2.2) * 0.5;
          const py = cy;
          cursor.style.left = Math.max(4, Math.min(92, px)) + '%';
          cursor.style.top = Math.max(6, Math.min(88, py)) + '%';
          cursor.style.opacity = hasFocus ? String(clamp01(0.15 + p)) : '0';
          cursor.style.transform = 'scale(' + (0.85 + 0.25 * p).toFixed(2) + ')';
          const ripple = document.getElementById('ripple');
          if (ripple) {
            const clickPhase = hasFocus ? clamp01((t - target.t) / 0.55) : 1;
            ripple.style.opacity = String(clickPhase > 0 && clickPhase < 1 ? 0.8 * (1 - clickPhase) : 0);
            ripple.style.transform = 'scale(' + (0.4 + clickPhase * 1.3).toFixed(2) + ')';
          }
        }
        if (callout) {
          const label = target.label || '';
          if (hasFocus && label && p > 0.2) {
            callout.textContent = label;
            callout.style.opacity = String(clamp01((p - 0.2) * 2));
          } else {
            callout.style.opacity = '0';
          }
        }
      }
    }
    const shot = document.getElementById('uiShot');
    if (shot) {
      const kb = 1 + 0.06 * easeInOut(clamp01(t / Math.max(0.1, DUR)));
      shot.style.transformOrigin = (50 + Math.sin(t * 0.5) * 4).toFixed(2) + '% ' + (50 + Math.cos(t * 0.4) * 3).toFixed(2) + '%';
      shot.style.transform = 'scale(' + kb.toFixed(4) + ')';
    }
    const spot = document.getElementById('spotlight');
    if (spot) {
      let sx = 50 + Math.sin(t * 0.7) * 18;
      let sy = 45 + Math.cos(t * 0.55) * 14;
      if (RECTS.length) {
        const r = RECTS.find((x) => x.t <= t + 0.2) || RECTS[0];
        if (r && r.w > 4) {
          sx = ((r.x + r.w / 2) / 1920) * 100;
          sy = ((r.y + r.h / 2) / 1080) * 100;
        }
      }
      spot.style.background = 'radial-gradient(circle at ' + sx.toFixed(1) + '% ' + sy.toFixed(1) + '%, rgba(255,255,255,.12) 0%, rgba(255,255,255,0) 34%)';
    }
    const scan = document.getElementById('scanline');
    if (scan) {
      scan.style.top = ((t * 18) % 100).toFixed(2) + '%';
    }
    // TUI mockup progressive reveal.
    document.querySelectorAll('.tui-side-item, .tui-line, .diff-box').forEach((el) => {
      const at = parseFloat(el.dataset.at || '0');
      const p = easeOut((t - at) / 0.45);
      el.style.opacity = String(clamp01(p));
      el.style.transform = 'translateY(' + ((1 - p) * 10).toFixed(1) + 'px)';
    });
    const approve = document.getElementById('approveBtn');
    if (approve) {
      const pulse = 0.5 + 0.5 * Math.sin(t * 5.5);
      approve.classList.toggle('pulse', pulse > 0.55);
      approve.style.transform = 'scale(' + (1 + 0.04 * pulse).toFixed(3) + ')';
    }
    // Product diagram animation: edges draw, nodes stagger in.
    document.querySelectorAll('.diagram-edge').forEach((el, i) => {
      const p = easeInOut(clamp01((t - 0.15 - i * 0.09) / 0.7));
      el.setAttribute('stroke-dashoffset', String(320 * (1 - p)));
    });
    document.querySelectorAll('.diagram-node, .diagram-hub').forEach((el, i) => {
      const delay = el.dataset.i === 'hub' ? 0 : 0.3 + Number(el.dataset.i || i) * 0.09;
      const p = easeOut(clamp01((t - delay) / 0.5));
      el.setAttribute('opacity', String(p));
      const b = el.getBBox ? el.getBBox() : { x: 0, y: 0, width: 0, height: 0 };
      const cx = b.x + b.width / 2;
      const cy = b.y + b.height / 2;
      el.setAttribute('transform', 'translate(' + cx + ' ' + cy + ') scale(' + (0.88 + 0.12 * p).toFixed(3) + ') translate(' + (-cx) + ' ' + (-cy) + ')');
    });
    // Spotlight cards light up sequentially across the scene duration.
    const spotCards = document.querySelectorAll('.spot-card[data-spot-idx]');
    if (spotCards.length) {
      const activeIdx = Math.min(spotCards.length - 1, Math.floor((t / Math.max(0.5, DUR)) * spotCards.length));
      spotCards.forEach((card, i) => card.classList.toggle('lit', i === activeIdx));
    }
    // Animated hero stat counter (before -> after).
    const heroCounter = document.getElementById('heroCounter');
    if (heroCounter) {
      const fromVal = parseFloat(heroCounter.dataset.from || '0');
      const toVal = parseFloat(heroCounter.dataset.to || '0');
      const unit = heroCounter.dataset.unit || '';
      const p = easeOut(clamp01((t - 0.35) / 1.8));
      const val = Math.round(fromVal + (toVal - fromVal) * p);
      heroCounter.textContent = val.toLocaleString('en-US') + unit;
    }
    // Metric chart bars grow from the baseline.
    document.querySelectorAll('.chart-bar').forEach((g, i) => {
      const p = easeOut(clamp01((t - 0.18 - i * 0.11) / 0.75));
      const rect = g.querySelector('rect');
      if (rect) {
        if (g.dataset.orient === 'h') {
          const baseW = parseFloat(rect.dataset.w || rect.getAttribute('width') || '0');
          rect.setAttribute('width', String(baseW * p));
        } else {
          const baseH = parseFloat(rect.dataset.h || rect.getAttribute('height') || '0');
          const baseY = parseFloat(rect.dataset.y || rect.getAttribute('y') || '0');
          const hh = baseH * p;
          rect.setAttribute('height', String(hh));
          rect.setAttribute('y', String(baseY + baseH - hh));
        }
        rect.setAttribute('opacity', String(0.45 + 0.55 * p));
      }
      const texts = g.querySelectorAll('text');
      texts.forEach((tx) => tx.setAttribute('opacity', String(clamp01((p - 0.3) * 1.6))));
    });
  };
})();
`;
}

export function resolveDir(timeline) {
  const explicit = String(timeline?.dir || '').trim().toLowerCase();
  if (explicit === 'rtl' || explicit === 'ltr') return explicit;
  const lang = String(timeline?.lang || '').trim().toLowerCase().split(/[-_]/)[0];
  return ['ur', 'ar', 'fa', 'he'].includes(lang) ? 'rtl' : 'ltr';
}

export function buildSceneHtml(timeline, scene, idx) {
  const styleKit = resolveStyleKit(timeline);
  const lang = String(timeline?.lang || 'en').trim() || 'en';
  const dir = resolveDir(timeline);
  const visual = buildVisual(timeline, scene, idx);
  const content = buildLayout(timeline, scene, idx, visual);
  const captions = buildCaptions(scene, timeline);
  const sceneCount = Math.max(1, (timeline.scenes || []).length);
  const counterLabel = String(idx + 1).padStart(2, '0') + ' / ' + String(sceneCount).padStart(2, '0');
  const brandLabel = styleKit === 'swiss-mono'
    ? counterLabel
    : `${esc((timeline.brand?.brand_name || '').toUpperCase())} · ${esc((timeline.mode || '').toUpperCase())}`;
  const rtlFontCss = dir === 'rtl'
    ? ':root{--font-display:"Noto Nastaliq Urdu","Noto Sans Arabic","Noto Sans",sans-serif;--font-body:"Noto Nastaliq Urdu","Noto Sans Arabic","Noto Sans",sans-serif;}'
    : 'body{font-family:var(--font-body),"Noto Sans Devanagari","Noto Sans CJK SC","Noto Sans CJK JP",sans-serif;}';
  return `<!doctype html>
<html lang="${esc(lang)}" dir="${esc(dir)}"><head><meta charset="utf-8"><title>${esc(scene.id)}</title>
<style>${sceneCss(timeline)}${rtlFontCss}</style></head>
<body>
<div class="stage" id="stage" data-style="${esc(styleKit)}" dir="${esc(dir)}" lang="${esc(lang)}">
  <div class="bg-glow"></div>
  <div class="progress"><i id="progressBar"></i></div>
  <div class="topbar">
    <div class="eyebrow" data-qa-text data-anim="left" data-delay="0.08">${esc(scene.eyebrow)}</div>
    <div class="brandmark" data-qa-text data-anim="fade" data-delay="0.08">${brandLabel}</div>
  </div>
  ${content}
  ${captions}
</div>
<script>
const SCENE = ${JSON.stringify(scene)};
const META = { width: ${timeline.width}, height: ${timeline.height}, duration: ${scene.duration}, mode: ${JSON.stringify(timeline.mode)}, style_kit: ${JSON.stringify(styleKit)} };
(function(){
  const clamp01 = (v) => Math.max(0, Math.min(1, v));
  const easeOut = (t) => 1 - Math.pow(1 - clamp01(t), 3);
  const spring = ${spring.toString()};
  window.__clamp01 = clamp01; window.__easeOut = easeOut; window.__spring = spring;
  window.__renderAt = async (t) => {
    document.querySelectorAll('[data-anim]').forEach((el) => {
      const delay = parseFloat(el.dataset.delay || '0');
      const dur = parseFloat(el.dataset.dur || '0.55');
      const p = easeOut((t - delay) / dur);
      const kind = el.dataset.anim;
      el.style.opacity = String(clamp01(p));
      if (kind === 'rise') el.style.transform = 'translateY(' + ((1 - p) * 36).toFixed(1) + 'px)';
      else if (kind === 'left') el.style.transform = 'translateX(' + ((1 - p) * -40).toFixed(1) + 'px)';
      else if (kind === 'right') el.style.transform = 'translateX(' + ((1 - p) * 40).toFixed(1) + 'px)';
      else if (kind === 'scale') el.style.transform = 'scale(' + (0.93 + 0.07 * p).toFixed(4) + ')';
    });
    // Step 4 deterministic primitive animations (zero Math.random / rAF / CSS transitions)
    const kl = document.getElementById('kineticLine');
    if (kl) {
      const sp = spring(Math.max(0, t - 0.05), 240, 20);
      kl.style.opacity = String(clamp01(sp * 1.15));
      kl.style.transform = 'translateY(' + ((1 - sp) * 84).toFixed(1) + 'px)';
    }
    const ts = document.getElementById('tiltedStage');
    if (ts) {
      const sp = spring(Math.max(0, t - 0.05), 140, 18);
      const rot = -1.8 * (1 - clamp01(sp));
      const scale = 1.0 + 0.05 * easeOut(t / Math.max(0.5, META.duration));
      ts.style.transform = 'rotate(' + rot.toFixed(3) + 'deg) scale(' + scale.toFixed(4) + ')';
    }
    const sm = document.getElementById('spotModal');
    if (sm) {
      const sp = spring(Math.max(0, t - 0.08), 260, 18);
      sm.style.opacity = String(clamp01(sp * 1.2));
      sm.style.transform = 'scale(' + (0.86 + 0.14 * sp).toFixed(4) + ') translateY(' + ((1 - sp) * 28).toFixed(1) + 'px)';
    }
    const cur = document.getElementById('mpVectorCursor');
    const btn = document.getElementById('mpActionBtn');
    const rip = document.getElementById('mpActionRipple');
    const tst = document.getElementById('mpActionToast');
    if (cur && btn) {
      const moveP = easeOut(t / 0.85);
      const cx = 80 + moveP * 90;
      const cy = 240 - moveP * 55;
      const clicked = t >= 1.0;
      const pressScale = clicked && t < 1.18 ? 0.88 : 1.0;
      cur.style.transform = 'translate(' + cx.toFixed(1) + 'px,' + cy.toFixed(1) + 'px) scale(' + pressScale.toFixed(3) + ')';
      btn.classList.toggle('approved', clicked);
      btn.textContent = clicked ? '✓ APPROVED' : 'APPROVE';
      if (rip) {
        const rp = clamp01((t - 1.0) / 0.55);
        rip.style.left = (cx - 10).toFixed(1) + 'px';
        rip.style.top = (cy - 10).toFixed(1) + 'px';
        rip.style.opacity = clicked ? String((1 - rp) * 0.9) : '0';
        rip.style.transform = 'scale(' + (0.4 + rp * 1.6).toFixed(3) + ')';
      }
      if (tst) {
        const tp = spring(Math.max(0, t - 1.05), 220, 18);
        tst.style.opacity = clicked ? String(clamp01(tp)) : '0';
        tst.style.transform = 'translateY(' + ((1 - tp) * 18).toFixed(1) + 'px)';
      }
    }
    document.querySelectorAll('.mp-deck-strip').forEach((el, i) => {
      const sp = spring(Math.max(0, t - 0.12 - i * 0.18), 210, 18);
      const tilt = parseFloat(el.dataset.tilt || '0');
      el.style.opacity = String(clamp01(sp * 1.2));
      el.style.transform = 'translateX(' + ((1 - sp) * -60).toFixed(1) + 'px) rotate(' + (tilt * (1 - clamp01(sp * 0.6))).toFixed(2) + 'deg)';
    });
    document.querySelectorAll('.mp-flow-edge').forEach((el, i) => {
      const p = easeOut((t - 0.25 - i * 0.22) / 0.55);
      el.setAttribute('stroke-dashoffset', String((140 * (1 - p)).toFixed(1)));
    });
    document.querySelectorAll('.mp-flow-node').forEach((el, i) => {
      const p = spring(Math.max(0, t - 0.1 - i * 0.22), 200, 18);
      el.setAttribute('opacity', String(clamp01(p)));
    });
    const kb = document.getElementById('mpKbMedia');
    if (kb) {
      const p = clamp01(t / Math.max(0.5, META.duration));
      kb.style.transform = 'scale(' + (1.0 + 0.08 * p).toFixed(4) + ') translate(' + (-p * 1.4).toFixed(2) + '%, ' + (-p * 0.8).toFixed(2) + '%)';
    }
    const qr = document.getElementById('mpQuoteRule');
    if (qr) {
      qr.style.width = (easeOut(t / 0.7) * 140).toFixed(1) + 'px';
    }
    const bar = document.getElementById('progressBar');
    if (bar) bar.style.width = (clamp01(t / META.duration) * 100).toFixed(2) + '%';
    const glow = document.querySelector('.bg-glow');
    if (glow) glow.style.transform = 'rotate(' + (t * 3.5).toFixed(2) + 'deg) translate(' + (Math.sin(t * 0.6) * 3).toFixed(2) + '%, ' + (Math.cos(t * 0.5) * 3).toFixed(2) + '%)';
    document.querySelectorAll('.cap-beat').forEach((b) => {
      const s = parseFloat(b.dataset.start), e = parseFloat(b.dataset.end);
      const active = t >= s && t < e;
      b.classList.toggle('active', active);
      if (active) {
        b.querySelectorAll('.word').forEach((w) => {
          const ws = parseFloat(w.dataset.ws), we = parseFloat(w.dataset.we);
          w.classList.toggle('active', t >= ws && t < we);
        });
      }
    });
    if (typeof window.__visualAt === 'function') await window.__visualAt(t);
  };
})();
${visualScript(timeline, scene, idx)}
window.__renderAt(0).catch(() => {});
</script>
</body></html>`;
}

export function qaInPage({ sceneId }) {
  const failures = [];
  const vw = window.innerWidth || document.documentElement.clientWidth || 1920;
  const vh = window.innerHeight || document.documentElement.clientHeight || 1080;
  const vertical = vh > vw;
  const visible = (el) => {
    const cs = getComputedStyle(el);
    const r = el.getBoundingClientRect();
    return cs.display !== 'none' && cs.visibility !== 'hidden' && parseFloat(cs.opacity || '1') > 0.15 && r.width > 2 && r.height > 2;
  };
  const pushBox = (el) => {
    const r = el.getBoundingClientRect();
    return [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)];
  };
  // (a) strict DOM overflow, vertical clipping, viewport clip & 9:16 safe zones
  const texts = Array.from(document.querySelectorAll('[data-qa-text], h1, h2, h3, button')).filter(visible);
  for (const el of texts) {
    if (el.scrollWidth > el.clientWidth + 1 && el.clientWidth > 0) {
      failures.push({
        check: 'horizontal_overflow',
        scene: sceneId,
        bbox_px: pushBox(el),
        message: `horizontal overflow (${el.scrollWidth}px > ${el.clientWidth}px): "${(el.textContent || '').trim().slice(0, 36)}"`,
      });
    }
    const overflowY = getComputedStyle(el).overflowY;
    if (el.scrollHeight > el.clientHeight + 1 && el.clientHeight > 0 && overflowY !== 'visible') {
      failures.push({
        check: 'vertical_clip',
        scene: sceneId,
        bbox_px: pushBox(el),
        message: `vertical clipping (${el.scrollHeight}px > ${el.clientHeight}px): "${(el.textContent || '').trim().slice(0, 36)}"`,
      });
    }
    const r = el.getBoundingClientRect();
    if (r.left < -1 || r.top < -1 || r.right > vw + 1 || r.bottom > vh + 1) {
      failures.push({
        check: 'viewport_clip',
        scene: sceneId,
        bbox_px: pushBox(el),
        message: `element clipped outside viewport [${vw}x${vh}]: "${(el.textContent || '').trim().slice(0, 36)}"`,
      });
    }
    if (vertical && (r.bottom > vh * 0.78 + 1 || r.right > vw * 0.85 + 1)) {
      failures.push({
        check: 'safe_zone',
        scene: sceneId,
        bbox_px: pushBox(el),
        message: `9:16 safe-zone violation (bottom 22% / right 15%): "${(el.textContent || '').trim().slice(0, 36)}"`,
      });
    }
  }
  // (a2) zero pairwise sibling bounding-box collisions
  for (let i = 0; i < texts.length; i++) {
    for (let j = i + 1; j < texts.length; j++) {
      const a = texts[i], b = texts[j];
      if (a.contains(b) || b.contains(a)) continue;
      const ra = a.getBoundingClientRect();
      const rb = b.getBoundingClientRect();
      const ix = Math.min(ra.right, rb.right) - Math.max(ra.left, rb.left);
      const iy = Math.min(ra.bottom, rb.bottom) - Math.max(ra.top, rb.top);
      if (ix > 4 && iy > 4) {
        const minArea = Math.min(ra.width * ra.height, rb.width * rb.height);
        if (ix * iy > Math.max(120, minArea * 0.06)) {
          failures.push({
            check: 'text_overlap',
            scene: sceneId,
            bbox_px: pushBox(a),
            message: `text overlap ${Math.round(ix)}x${Math.round(iy)}px between "${(a.textContent || '').trim().slice(0, 32)}" and "${(b.textContent || '').trim().slice(0, 32)}"`,
          });
        }
      }
    }
  }
  // (b) zero empty/duplicate fallback SVG cards
  if (document.querySelectorAll('[data-qa-fallback], .fallback-card, .empty-fallback').length) {
    failures.push({ check: 'fallback_svg', scene: sceneId, message: 'fallback card marker found' });
  }
  const visuals = Array.from(document.querySelectorAll('[data-qa-visual]'));
  if (!visuals.length) failures.push({ check: 'fallback_svg', scene: sceneId, message: 'scene has no visual element' });
  visuals.forEach((v) => {
    if (v.tagName.toLowerCase() === 'svg') {
      const shapes = v.querySelectorAll('path,rect,circle,line,polyline,polygon,text').length;
      const textContent = (v.textContent || '').trim();
      if (shapes < 3 || textContent.length < 2) {
        failures.push({ check: 'fallback_svg', scene: sceneId, message: `empty or single-bullet SVG visual (${shapes} shapes)` });
      }
    }
  });
  // (c) zero object-fit: contain / pillarboxed media gaps
  const mediaEls = Array.from(document.querySelectorAll('img, video'));
  for (const el of mediaEls) {
    const cs = getComputedStyle(el);
    if (el.tagName === 'IMG' && (!el.complete || el.naturalWidth === 0)) {
      failures.push({ check: 'media_cover', scene: sceneId, message: `image failed to load: ${(el.getAttribute('src') || '').slice(0, 80)}` });
    }
    if (cs.objectFit !== 'cover') {
      failures.push({ check: 'media_cover', scene: sceneId, message: `${el.tagName.toLowerCase()} uses object-fit:${cs.objectFit} (must be cover)` });
    }
    const rect = el.getBoundingClientRect();
    if (rect.width < 2 || rect.height < 2) {
      failures.push({ check: 'media_cover', scene: sceneId, message: 'media slot has no size' });
    }
  }
  const contain = Array.from(document.querySelectorAll('[style*="object-fit: contain"], [style*="object-fit:contain"], .letterbox, .pillarbox'));
  if (contain.length) {
    failures.push({ check: 'media_cover', scene: sceneId, message: `found ${contain.length} contain/letterbox slot(s)` });
  }
  const sig = visuals
    .map((v) => {
      const raw = (v.innerHTML || '').replace(/\s+/g, ' ').trim();
      let h = 2166136261;
      for (let i = 0; i < raw.length; i++) {
        h ^= raw.charCodeAt(i);
        h = Math.imul(h, 16777619);
      }
      const text = (v.textContent || '').replace(/\s+/g, ' ').trim();
      return `${raw.length}:${(h >>> 0).toString(16)}:${text.slice(0, 240)}`;
    })
    .join('|');
  return { failures, sig };
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function main() {
  const [, , timelinePath, workDir] = process.argv;
  if (!timelinePath || !workDir) {
    console.error('usage: node quel_renderer.mjs <timeline.json> <work_dir>');
    process.exit(2);
  }
  const timeline = JSON.parse(fs.readFileSync(timelinePath, 'utf8'));
  const htmlDir = path.join(workDir, 'html');
  const framesDir = path.join(workDir, 'frames');
  const keyDir = path.join(workDir, 'keyframes');
  fs.mkdirSync(htmlDir, { recursive: true });
  fs.mkdirSync(framesDir, { recursive: true });
  fs.mkdirSync(keyDir, { recursive: true });

  const extraRoots = [path.resolve(workDir)];
  if (timeline.shots_dir) extraRoots.push(path.resolve(timeline.shots_dir));
  const mascotFile = userMascotPath(timeline);
  if (mascotFile) extraRoots.push(path.dirname(mascotFile));
  const assetServer = await startLocalAssetServer(htmlDir, extraRoots);
  activeAssetServer = assetServer;
  allowedAssetFiles.clear();
  allowedAssetByPath.clear();

  let browser;
  try {
    // Build scene HTML files (with allowlisted local HTTP asset URLs).
    const htmlFiles = [];
    timeline.scenes.forEach((scene, idx) => {
      const file = path.join(htmlDir, `scene-${pad(idx + 1, 2)}.html`);
      fs.writeFileSync(file, buildSceneHtml(timeline, scene, idx));
      htmlFiles.push(file);
    });

    const { chromium } = loadPlaywright();
    const launchArgs = ['--disable-dev-shm-usage', '--autoplay-policy=no-user-gesture-required'];
    if (process.env.QUEL_CHROMIUM_NO_SANDBOX === '1' || (typeof process.getuid === 'function' && process.getuid() === 0)) {
      launchArgs.unshift('--no-sandbox');
    }
    try {
      browser = await chromium.launch({ headless: true, executablePath: findChromium(), args: launchArgs });
    } catch (err) {
      if (!launchArgs.includes('--no-sandbox')) {
        launchArgs.unshift('--no-sandbox');
        browser = await chromium.launch({ headless: true, executablePath: findChromium(), args: launchArgs });
      } else {
        throw err;
      }
    }
    const page = await browser.newPage({ viewport: { width: timeline.width, height: timeline.height }, deviceScaleFactor: 1 });

    // ---------- Pre-encode QA linter + keyframes ----------
    const checksRun = ['text_overlap', 'fallback_svg', 'media_cover', 'product_relevance', 'editorial_cap', 'unique_visuals'];
    const failures = [];
    let samplesChecked = 0;
    const keyframes = [];
    const signatures = new Map();
    let grounded = 0;
    let editorialCount = 0;
    for (const scene of timeline.scenes) {
      if (GROUNDED_TYPES.has(scene.visual_type)) grounded++;
      if (scene.visual_type === 'editorial_art') editorialCount++;
    }
    const relevanceRatio = timeline.scenes.length ? grounded / timeline.scenes.length : 0;
    if (relevanceRatio + 1e-9 < MIN_GROUNDED_RATIO) {
      failures.push({
        check: 'product_relevance',
        scene: null,
        message: `${grounded}/${timeline.scenes.length} product-grounded scenes (${(relevanceRatio * 100).toFixed(0)}%); minimum is ${(MIN_GROUNDED_RATIO * 100).toFixed(0)}%`,
      });
    }
    if (editorialCount > EDITORIAL_CAP) {
      failures.push({
        check: 'editorial_cap',
        scene: null,
        message: `${editorialCount} editorial_art scenes exceeds cap ${EDITORIAL_CAP}`,
      });
    }

    for (let idx = 0; idx < timeline.scenes.length; idx++) {
      const scene = timeline.scenes[idx];
      await page.goto(assetServer.sceneUrl(htmlFiles[idx]), { waitUntil: 'load' });
      await sleep(120);
      const dur = scene.duration;
      const times = new Set();
      times.add(Math.min(1.25, Math.max(0.9, dur * 0.4)));
      times.add(Math.min(dur - 0.15, Math.max(1.3, dur * 0.62)));
      for (const c of scene.captions || []) {
        times.add(Math.max(1.2, Math.min(dur - 0.1, (c.start + c.end) / 2)));
      }
      for (const t of Array.from(times).sort((a, b) => a - b)) {
        await page.evaluate(async (tt) => { await window.__renderAt(tt); }, t);
        const res = await page.evaluate(qaInPage, { sceneId: scene.id });
        samplesChecked++;
        failures.push(...res.failures);
        if (res.sig && res.sig.length > 20) {
          if (signatures.has(res.sig) && signatures.get(res.sig) !== scene.id && scene.kind !== 'end_card') {
            failures.push({
              check: 'unique_visuals',
              scene: scene.id,
              message: `duplicate visual signature matches scene ${signatures.get(res.sig)} (recycled fallback forbidden)`,
            });
          }
          signatures.set(res.sig, scene.id);
        }
      }
      // keyframe PNG for visual inspection
      const keyT = Math.max(1.3, Math.min(dur - 0.35, dur * 0.58));
      await page.evaluate(async (tt) => { await window.__renderAt(tt); }, keyT);
      const keyPath = path.join(keyDir, `scene-${pad(idx + 1, 2)}.png`);
      await page.screenshot({ path: keyPath, type: 'png' });
      keyframes.push(keyPath);
    }

    const qaReport = {
      passed: failures.length === 0,
      failures,
      checks_run: checksRun,
      samples_checked: samplesChecked,
      product_relevance_ratio: Number(relevanceRatio.toFixed(4)),
      grounded_scenes: grounded,
      total_scenes: timeline.scenes.length,
      editorial_art_scenes: editorialCount,
      keyframes,
      total_duration: timeline.total_duration,
      capture_fps: timeline.capture_fps,
      width: timeline.width,
      height: timeline.height,
    };
    fs.writeFileSync(path.join(workDir, 'qa-report.json'), JSON.stringify(qaReport, null, 2));
    if (!qaReport.passed) {
      console.error(`QA FAILED: ${failures.length} issue(s)`);
      for (const f of failures.slice(0, 20)) console.error(` - [${f.check}] ${f.scene || '-'}: ${f.message}`);
      process.exitCode = 2;
      return;
    }
    console.log(`QA PASS: ${samplesChecked} samples, ${grounded}/${timeline.scenes.length} product-grounded scenes (${(relevanceRatio * 100).toFixed(0)}%)`);

    // ---------- Frame capture at capture_fps ----------
    const fps = timeline.capture_fps;
    const totalFrames = Math.max(1, Math.round(timeline.total_duration * fps));
    let frameIndex = 0;
    for (let idx = 0; idx < timeline.scenes.length; idx++) {
      const scene = timeline.scenes[idx];
      await page.goto(assetServer.sceneUrl(htmlFiles[idx]), { waitUntil: 'load' });
      const fStart = Math.round(scene.start * fps);
      const fEnd = idx + 1 === timeline.scenes.length ? totalFrames : Math.round(timeline.scenes[idx + 1].start * fps);
      for (let f = fStart; f < fEnd; f++) {
        const t = Math.max(0, Math.min(scene.duration - 0.001, f / fps - scene.start));
        await page.evaluate(async (tt) => { await window.__renderAt(tt); }, t);
        const out = path.join(framesDir, `frame-${pad(f + 1, 5)}.jpg`);
        await page.screenshot({ path: out, type: 'jpeg', quality: 90 });
        frameIndex++;
      }
      console.log(`scene ${idx + 1}/${timeline.scenes.length} (${scene.id}) frames ${fStart + 1}-${fEnd}`);
    }
    console.log(`captured ${frameIndex} frames at ${fps}fps`);
  } finally {
    activeAssetServer = null;
    if (browser) await browser.close().catch(() => {});
    await assetServer.close().catch(() => {});
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main().catch((err) => {
    console.error(err?.stack || String(err));
    process.exit(1);
  });
}
