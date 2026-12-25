/**
 * Pure code-drawn flat-2D geometric mascot engine for Quel Studio (`mascot-2d` Style Kit).
 * 100% deterministic at any timestamp `t` — zero Math.random(), zero WebGL/Three.js.
 */

export const MASCOT_SHAPES = ['circle', 'squircle', 'pill', 'hexagon', 'pebble'];

export const MASCOT_ACTIONS = [
  'enter',
  'idle_blink',
  'look_at',
  'split_agents',
  'hop_to_slot',
  'constellation_handoff',
  'crt_off',
  'pile_drop',
];

function clamp01(v) {
  return Math.max(0, Math.min(1, v));
}

function spring(t, stiffness = 220, damping = 18) {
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

function safeColor(raw, fallback = '#34D399') {
  const s = String(raw || '').trim();
  return /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/.test(s) ? s : fallback;
}

function bodyPath(shape, r = 56) {
  switch (shape) {
    case 'circle':
      return `<circle cx="0" cy="0" r="${r}" />`;
    case 'pill':
      return `<rect x="${-r * 0.78}" y="${-r * 1.05}" width="${r * 1.56}" height="${r * 2.1}" rx="${r * 0.78}" />`;
    case 'hexagon': {
      const pts = [];
      for (let i = 0; i < 6; i++) {
        const a = (Math.PI / 3) * i - Math.PI / 6;
        pts.push(`${(Math.cos(a) * r).toFixed(1)},${(Math.sin(a) * r).toFixed(1)}`);
      }
      return `<polygon points="${pts.join(' ')}" />`;
    }
    case 'pebble':
      return `<path d="M ${-r * 0.9} ${r * 0.1} C ${-r} ${-r * 0.75}, ${-r * 0.1} ${-r * 1.05}, ${r * 0.55} ${-r * 0.65} C ${r * 1.05} ${-r * 0.3}, ${r * 1.0} ${r * 0.7}, ${r * 0.25} ${r * 0.9} C ${-r * 0.45} ${r * 1.05}, ${-r * 0.85} ${r * 0.65}, ${-r * 0.9} ${r * 0.1} Z" />`;
    case 'squircle':
    default:
      return `<rect x="${-r}" y="${-r}" width="${r * 2}" height="${r * 2}" rx="${(r * 0.52).toFixed(1)}" />`;
  }
}

/**
 * Deterministic pose interpolation between optional `start_pose` and `end_pose`.
 */
export function interpolatePose(startPose, endPose, u) {
  const s = { x: 960, y: 540, scale: 1, shape: 'squircle', color: '#34D399', look_at: [960, 540], ...(startPose || {}) };
  const e = { ...s, ...(endPose || {}) };
  const k = clamp01(u);
  const lx = s.look_at[0] + (e.look_at[0] - s.look_at[0]) * k;
  const ly = s.look_at[1] + (e.look_at[1] - s.look_at[1]) * k;
  return {
    x: s.x + (e.x - s.x) * k,
    y: s.y + (e.y - s.y) * k,
    scale: s.scale + (e.scale - s.scale) * k,
    shape: k < 0.5 ? s.shape : e.shape,
    color: k < 0.5 ? safeColor(s.color) : safeColor(e.color),
    look_at: [lx, ly],
  };
}

function eyeOffsets(botX, botY, targetX, targetY) {
  const dx = targetX - botX;
  const dy = targetY - botY;
  const dist = Math.hypot(dx, dy) || 1;
  const maxShift = 10;
  return {
    ex: (dx / dist) * Math.min(maxShift, dist * 0.04),
    ey: (dy / dist) * Math.min(maxShift, dist * 0.04),
  };
}

function drawSingleBot({ x, y, scale, scaleX = 1, scaleY = 1, shape, color, ex, ey, eyeH }) {
  const body = bodyPath(shape, 56).replace('/>', ` fill="${safeColor(color)}"/>`);
  return `<g transform="translate(${x.toFixed(1)},${y.toFixed(1)}) scale(${(scale * scaleX).toFixed(3)},${(scale * scaleY).toFixed(3)})">
    ${body}
    <rect x="${(-20 + ex).toFixed(1)}" y="${(-eyeH / 2 + ey).toFixed(1)}" width="12" height="${eyeH.toFixed(1)}" rx="6" fill="#080808"/>
    <rect x="${(8 + ex).toFixed(1)}" y="${(-eyeH / 2 + ey).toFixed(1)}" width="12" height="${eyeH.toFixed(1)}" rx="6" fill="#080808"/>
  </g>`;
}

/**
 * Render a deterministic SVG frame for a `mascot_beat` at timestamp `t` (seconds).
 */
export function renderMascotSvg(config, t = 0) {
  const {
    width = 1920,
    height = 1080,
    duration = 3.0,
    action = 'idle_blink',
    color = '#34D399',
    palette = ['#34D399', '#38BDF8', '#F59E0B', '#F472B6', '#A78BFA', '#FB7185', '#2DD4BF', '#FACC15'],
    shape = 'squircle',
    start_pose = null,
    end_pose = null,
    target = [width * 0.72, height * 0.45],
  } = config || {};

  const u = clamp01(t / Math.max(0.1, duration));
  const pose = interpolatePose(
    start_pose || { x: width / 2, y: height / 2, scale: 1.2, shape, color, look_at: target },
    end_pose || { x: width / 2, y: height / 2, scale: 1.2, shape, color, look_at: target },
    u
  );

  // Deterministic blink cycle every 2.8s.
  const blinkPhase = t % 2.8;
  const eyeH = blinkPhase > 2.62 ? 3 : 22;
  const { ex, ey } = eyeOffsets(pose.x, pose.y, pose.look_at[0], pose.look_at[1]);

  let content = '';
  if (action === 'enter') {
    const sp = spring(t, 240, 16);
    const y = -120 + (pose.y + 120) * sp;
    const stretch = 1 + (1 - clamp01(sp)) * 0.25;
    content = drawSingleBot({ ...pose, y, scaleX: 1 / stretch, scaleY: stretch, ex, ey, eyeH });
  } else if (action === 'split_agents') {
    const count = t < 0.4 ? 1 : t < 1.0 ? 2 : t < 1.8 ? 4 : 8;
    const spread = spring(Math.max(0, t - 0.1), 180, 18);
    const bots = [];
    for (let i = 0; i < count; i++) {
      const ang = (Math.PI * 2 * i) / count;
      const rad = count === 1 ? 0 : (count <= 4 ? 150 : 210) * spread;
      const bx = pose.x + Math.cos(ang) * rad;
      const by = pose.y + Math.sin(ang) * rad * 0.72;
      bots.push(
        drawSingleBot({
          x: bx,
          y: by,
          scale: count === 1 ? pose.scale : Math.max(0.55, pose.scale * (0.95 - count * 0.05)),
          shape: MASCOT_SHAPES[i % MASCOT_SHAPES.length],
          color: palette[i % palette.length],
          ex,
          ey,
          eyeH,
        })
      );
    }
    content = bots.join('');
  } else if (action === 'constellation_handoff') {
    const nodes = [0, 1, 2, 3].map((i) => {
      const a = (Math.PI * 2 * i) / 4 - Math.PI / 4;
      return { x: pose.x + Math.cos(a) * 210, y: pose.y + Math.sin(a) * 140, color: palette[i % palette.length] };
    });
    const lines = nodes.map((n, i) => {
      const next = nodes[(i + 1) % nodes.length];
      return `<line x1="${n.x.toFixed(1)}" y1="${n.y.toFixed(1)}" x2="${next.x.toFixed(1)}" y2="${next.y.toFixed(1)}" stroke="rgba(255,255,255,0.28)" stroke-width="3" stroke-dasharray="10 8" stroke-dashoffset="${(-t * 48).toFixed(1)}"/>`;
    }).join('');
    const bots = nodes.map((n, i) =>
      drawSingleBot({ x: n.x, y: n.y, scale: 0.72, shape: MASCOT_SHAPES[i], color: n.color, ex, ey, eyeH })
    ).join('');
    content = lines + bots;
  } else if (action === 'hop_to_slot') {
    const arc = Math.sin(u * Math.PI) * 120;
    content = drawSingleBot({ ...pose, y: pose.y - arc, ex, ey, eyeH });
  } else if (action === 'crt_off') {
    const sy = Math.max(0.03, 1 - clamp01(u * 1.4));
    content = drawSingleBot({ ...pose, scaleX: 1 + (1 - sy) * 0.4, scaleY: sy, ex, ey, eyeH });
  } else if (action === 'pile_drop') {
    const sp = spring(t, 200, 15);
    const y = pose.y - 220 * (1 - sp);
    content = [
      drawSingleBot({ x: pose.x - 120, y: y + 18, scale: 0.78, shape: 'circle', color: palette[1], ex, ey, eyeH }),
      drawSingleBot({ x: pose.x + 120, y: y + 18, scale: 0.78, shape: 'hexagon', color: palette[2], ex, ey, eyeH }),
      drawSingleBot({ x: pose.x, y, scale: 1.0, shape: pose.shape, color: pose.color, ex, ey, eyeH }),
    ].join('');
  } else {
    // idle_blink / look_at
    const breathe = 1 + Math.sin(t * 2.2) * 0.025;
    content = drawSingleBot({ ...pose, scaleX: breathe, scaleY: 1 / breathe, ex, ey, eyeH });
  }

  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} ${height}" width="${width}" height="${height}" data-mascot-action="${action}">${content}</svg>`;
}
