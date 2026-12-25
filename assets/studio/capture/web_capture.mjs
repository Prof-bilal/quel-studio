#!/usr/bin/env node
// WebDriver capture script (Playwright).
// Usage: node web_capture.mjs <plan.json> <result.json>
// Records 1080p video, keyframe screenshots, and exact DOM bounding boxes
// (focus_rects) for every interacted element.
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';

const BLOCKED_METADATA_HOSTS = new Set([
  '169.254.169.254',
  '100.100.100.200',
  'metadata.google.internal',
  'metadata.goog',
  'metadata',
]);

export function validateCaptureUrl(rawUrl) {
  const s = String(rawUrl || '').trim();
  if (!s) throw new Error('Blocked empty capture URL');
  let parsed;
  try {
    parsed = new URL(s);
  } catch {
    throw new Error(`Blocked invalid capture URL: ${s}`);
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error(`Blocked disallowed URL scheme "${parsed.protocol}" (only http:/https: allowed)`);
  }
  const host = parsed.hostname.toLowerCase().replace(/^\[|\]$/g, '');
  if (
    BLOCKED_METADATA_HOSTS.has(host) ||
    host.startsWith('169.254.') ||
    host.startsWith('fe80:')
  ) {
    throw new Error(`Blocked link-local or metadata host "${host}"`);
  }
  return parsed.toString();
}

function chromiumLaunchArgs() {
  const args = ['--disable-dev-shm-usage', '--autoplay-policy=no-user-gesture-required'];
  const needNoSandbox =
    process.env.QUEL_CHROMIUM_NO_SANDBOX === '1' ||
    (typeof process.getuid === 'function' && process.getuid() === 0);
  if (needNoSandbox) args.unshift('--no-sandbox');
  return args;
}

const require = createRequire(import.meta.url);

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
      for (const entry of fs.readdirSync(base)) {
        candidates.push(path.join(base, entry, 'node_modules'));
      }
    } catch {}
    candidates.push(path.join(home, '.npm-global/lib/node_modules'));
  }
  candidates.push('/usr/lib/node_modules', '/usr/local/lib/node_modules');
  for (const c of candidates) {
    for (const mod of ['playwright', 'playwright-core']) {
      try {
        const resolved = require(path.join(c, mod));
        if (resolved && (resolved.chromium || resolved.default?.chromium)) {
          return resolved.chromium ? resolved : resolved.default;
        }
      } catch {}
    }
  }
  throw new Error('playwright module not found (set QUEL_PLAYWRIGHT_NODE_MODULES or install playwright)');
}

function findChromium() {
  for (const p of [process.env.QUEL_CHROMIUM, process.env.CHROME_PATH, '/usr/bin/chromium', '/usr/bin/chromium-browser', '/usr/bin/google-chrome']) {
    if (p && fs.existsSync(p)) return p;
  }
  return undefined;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function rectOf(page, selector) {
  if (!selector) return null;
  try {
    return await page.evaluate((sel) => {
      const el = document.querySelector(sel);
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { x: r.x, y: r.y, w: r.width, h: r.height };
    }, selector);
  } catch {
    return null;
  }
}

async function main() {
  const [, , planPath, resultPath] = process.argv;
  const plan = JSON.parse(fs.readFileSync(planPath, 'utf8'));
  const shotsDir = plan.shots_dir;
  fs.mkdirSync(shotsDir, { recursive: true });
  const workDir = path.join(shotsDir, '.capture-work', plan.id || 'web');
  fs.mkdirSync(workDir, { recursive: true });
  const videoDir = path.join(workDir, 'video');
  fs.mkdirSync(videoDir, { recursive: true });

  const initialUrl = validateCaptureUrl(plan.url);
  const { chromium } = loadPlaywright();
  const launchOpts = {
    headless: true,
    executablePath: findChromium(),
    args: chromiumLaunchArgs(),
  };
  let browser;
  try {
    browser = await chromium.launch(launchOpts);
  } catch (err) {
    if (!launchOpts.args.includes('--no-sandbox')) {
      launchOpts.args.unshift('--no-sandbox');
      browser = await chromium.launch(launchOpts);
    } else {
      throw err;
    }
  }
  const context = await browser.newContext({
    viewport: { width: 1920, height: 1080 },
    recordVideo: { dir: videoDir, size: { width: 1920, height: 1080 } },
  });
  const page = await context.newPage();
  const started = Date.now();
  const elapsed = () => (Date.now() - started) / 1000;
  const focusRects = [];
  const images = [];

  await page.goto(initialUrl, { waitUntil: 'networkidle', timeout: 45000 }).catch(async () => {
    await page.goto(initialUrl, { waitUntil: 'domcontentloaded', timeout: 45000 });
  });
  await sleep(600);

  const steps = plan.steps || [];
  for (let i = 0; i < steps.length; i++) {
    const step = steps[i];
    const action = String(step.action || '').toLowerCase();
    const selector = step.selector || null;
    const value = step.value ?? '';
    const label = step.label || `${action}${selector ? ' ' + selector : ''}`;
    let rect = null;
    try {
      if (action === 'goto' && step.value) {
        const nextUrl = validateCaptureUrl(step.value);
        await page.goto(nextUrl, { waitUntil: 'domcontentloaded', timeout: 45000 });
      } else if (action === 'click' && selector) {
        rect = await rectOf(page, selector);
        focusRects.push({ t: elapsed(), ...(rect || { x: 0, y: 0, w: 0, h: 0 }), label });
        await page.click(selector, { timeout: 10000 });
      } else if (action === 'fill' && selector) {
        rect = await rectOf(page, selector);
        focusRects.push({ t: elapsed(), ...(rect || { x: 0, y: 0, w: 0, h: 0 }), label });
        await page.fill(selector, value, { timeout: 10000 });
      } else if (action === 'hover' && selector) {
        rect = await rectOf(page, selector);
        focusRects.push({ t: elapsed(), ...(rect || { x: 0, y: 0, w: 0, h: 0 }), label });
        await page.hover(selector, { timeout: 10000 });
      } else if (action === 'scroll') {
        const dy = step.ms ? Number(step.ms) : Number(value || 500);
        if (selector) {
          rect = await rectOf(page, selector);
          if (rect) focusRects.push({ t: elapsed(), ...rect, label });
        }
        await page.mouse.wheel(0, dy);
      } else if (action === 'wait') {
        await sleep(Number(step.ms || value || 500));
      } else {
        await sleep(150);
      }
    } catch (err) {
      // Keep capturing; record the failure in the summary.
      focusRects.push({ t: elapsed(), x: 0, y: 0, w: 0, h: 0, label: `${label} (failed: ${String(err.message || err).slice(0, 80)})` });
    }
    await sleep(350);
    if (selector || action === 'goto') {
      try {
        const shot = path.join(shotsDir, `${plan.id}-step${String(i + 1).padStart(2, '0')}.png`);
        await page.screenshot({ path: shot });
        images.push({ name: path.basename(shot), label });
      } catch {}
    }
  }
  await sleep(900);

  const video = page.video();
  await context.close();
  const webm = await video.path();
  await browser.close();

  const mp4Name = `${plan.id}.mp4`;
  const mp4Path = path.join(shotsDir, mp4Name);
  execFileSync('ffmpeg', [
    '-y', '-hide_banner', '-loglevel', 'error', '-i', webm,
    '-vf', 'scale=1920:1080:force_original_aspect_ratio=decrease,pad=1920:1080:(ow-iw)/2:(oh-ih)/2,format=yuv420p',
    '-c:v', 'libx264', '-preset', 'veryfast', '-crf', '20', '-movflags', '+faststart', mp4Path,
  ], { stdio: 'ignore' });
  const duration = elapsed();
  const shots = [{
    id: plan.id,
    target_type: 'web',
    path: mp4Name,
    media_kind: 'video',
    duration_s: Number(duration.toFixed(2)),
    focus_rects: focusRects,
    summary: `Playwright capture of ${plan.url} (${steps.length} step(s))`,
  }];
  for (let i = 0; i < images.length; i++) {
    shots.push({
      id: `${plan.id}-step${String(i + 1).padStart(2, '0')}`,
      target_type: 'web',
      path: images[i].name,
      media_kind: 'image',
      duration_s: 0,
      focus_rects: [],
      summary: `Keyframe screenshot: ${images[i].label}`,
    });
  }
  fs.writeFileSync(resultPath, JSON.stringify({ shots }, null, 2));
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main().catch((err) => {
    console.error(err?.stack || String(err));
    process.exit(1);
  });
}
