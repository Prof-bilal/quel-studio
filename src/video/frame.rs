use crate::video::archetypes::{ArchetypeSpec, AspectLayout};
use crate::video::storyboard::SceneKind;
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// A storyboard scene with resolved text and media path.
#[derive(Debug, Clone)]
pub struct ResolvedScene {
    pub id: String,
    pub kind: SceneKind,
    pub eyebrow: String,
    pub headline: String,
    pub body: Option<String>,
    pub points: Vec<String>,
    pub annotations: Vec<String>,
    pub cta: Option<String>,
    /// Resolved still image path (PNG/JPEG). Video clips are extracted per beat.
    pub media_path: Option<std::path::PathBuf>,
    pub media_is_video: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineScene {
    pub id: String,
    pub kind: String,
    pub start: f64,
    pub end: f64,
    pub media_is_video: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineBeat {
    pub scene_index: usize,
    pub beat_index: usize,
    pub start: f64,
    pub end: f64,
    pub caption_lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Timeline {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub total_duration: f64,
    pub archetype: String,
    pub scenes: Vec<TimelineScene>,
    pub beats: Vec<TimelineBeat>,
}

#[derive(Debug, Clone)]
pub struct FrameBox {
    pub role: String,
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

#[derive(Debug, Clone)]
pub struct TextMeta {
    pub role: String,
    pub font_px: f32,
}

#[derive(Debug, Clone)]
pub struct FrameBuild {
    pub svg: String,
    pub boxes: Vec<FrameBox>,
    pub texts: Vec<TextMeta>,
    pub clipped: Vec<String>,
    pub has_media: bool,
    pub has_content: bool,
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn char_width_factor(c: char) -> f32 {
    if c.is_whitespace() {
        0.30
    } else if c.is_ascii_uppercase() {
        0.64
    } else if c.is_ascii_digit() {
        0.58
    } else if c.is_ascii() {
        0.54
    } else {
        0.78
    }
}

fn measure_text(text: &str, font_px: f32, bold: bool) -> f32 {
    let width: f32 = text.chars().map(char_width_factor).sum::<f32>() * font_px;
    if bold { width * 1.06 } else { width }
}

fn truncate_to_width(text: &str, max_w: f32, font_px: f32, bold: bool) -> String {
    if measure_text(text, font_px, bold) <= max_w {
        return text.to_string();
    }
    let ellipsis = "…";
    let budget = (max_w - measure_text(ellipsis, font_px, bold)).max(0.0);
    let mut out = String::new();
    let mut used = 0.0_f32;
    for ch in text.chars() {
        let w = char_width_factor(ch) * font_px * if bold { 1.06 } else { 1.0 };
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str(ellipsis);
    out
}

fn wrap_lines(text: &str, max_w: f32, font_px: f32, bold: bool) -> Vec<String> {
    let max_w = max_w.max(font_px * 1.5);
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_w = 0.0_f32;
    for word in text.split_whitespace() {
        let word_w = measure_text(word, font_px, bold);
        if word_w > max_w {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            let mut chunk = String::new();
            let mut chunk_w = 0.0_f32;
            for ch in word.chars() {
                let w = char_width_factor(ch) * font_px * if bold { 1.06 } else { 1.0 };
                if !chunk.is_empty() && chunk_w + w > max_w {
                    lines.push(std::mem::take(&mut chunk));
                    chunk_w = 0.0;
                }
                chunk.push(ch);
                chunk_w += w;
            }
            current = chunk;
            current_w = chunk_w;
            continue;
        }
        let space_w = if current.is_empty() { 0.0 } else { font_px * 0.30 };
        if !current.is_empty() && current_w + space_w + word_w > max_w {
            lines.push(std::mem::take(&mut current));
            current_w = 0.0;
        }
        if !current.is_empty() {
            current.push(' ');
            current_w += font_px * 0.30;
        }
        current.push_str(word);
        current_w += word_w;
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

fn fit_text(
    text: &str,
    max_w: f32,
    font_px: f32,
    bold: bool,
    max_lines: usize,
    role: &str,
    clipped: &mut Vec<String>,
) -> Vec<String> {
    let mut lines = wrap_lines(text, max_w, font_px, bold);
    if lines.len() > max_lines {
        lines.truncate(max_lines.max(1));
        if let Some(last) = lines.last_mut() {
            *last = truncate_to_width(last, max_w, font_px, bold);
        }
        clipped.push(format!("{role} text needed more than {max_lines} line(s); truncated with ellipsis"));
    }
    lines
}

#[derive(Debug, Clone)]
enum BlockKind {
    Text,
    Cta,
}

#[derive(Debug, Clone)]
struct Block {
    role: String,
    kind: BlockKind,
    lines: Vec<String>,
    font_px: f32,
    bold: bool,
    mono: bool,
    color: String,
    line_height: f32,
    prefix: Option<String>,
    prefix_color: String,
}

impl Block {
    fn height(&self) -> f32 {
        match self.kind {
            BlockKind::Cta => self.font_px + 36.0,
            BlockKind::Text => {
                let lh = self.line_height.max(1.15);
                (self.lines.len().max(1) as f32 - 1.0) * self.font_px * lh + self.font_px * 1.06
            }
        }
    }
    fn line_step(&self) -> f32 {
        self.font_px * self.line_height.max(1.15)
    }
}

fn build_blocks(
    archetype: &ArchetypeSpec,
    scene: &ResolvedScene,
    is_end: bool,
    has_media: bool,
    max_w: f32,
    shrink: f32,
) -> (Vec<Block>, Vec<String>) {
    let t = &archetype.typography;
    let p = &archetype.palette;
    let mut clipped: Vec<String> = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();

    if !is_end && matches!(scene.kind, SceneKind::Chapter | SceneKind::Hook) {
        let fs = (26.0 * shrink).max(24.0);
        blocks.push(Block {
            role: "body".into(),
            kind: BlockKind::Text,
            lines: vec![if scene.kind == SceneKind::Hook { "HOOK" } else { "CHAPTER" }.into()],
            font_px: fs,
            bold: true,
            mono: true,
            color: p.accent_secondary.clone(),
            line_height: 1.2,
            prefix: None,
            prefix_color: p.accent.clone(),
        });
    }

    let headline_base = if is_end || (!has_media && scene.kind == SceneKind::Hook) {
        t.hero_px
    } else {
        t.title_px
    };
    let headline_fs = (headline_base * shrink).max(28.0);
    let lines = fit_text(
        &scene.headline,
        max_w,
        headline_fs,
        true,
        3,
        "headline",
        &mut clipped,
    );
    blocks.push(Block {
        role: "headline".into(),
        kind: BlockKind::Text,
        lines,
        font_px: headline_fs,
        bold: true,
        mono: false,
        color: p.primary.clone(),
        line_height: t.line_height,
        prefix: None,
        prefix_color: p.accent.clone(),
    });

    if let Some(body) = scene.body.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let body_fs = (t.body_px * shrink).max(t.min_body_px);
        let lines = fit_text(body, max_w, body_fs, false, 3, "body", &mut clipped);
        blocks.push(Block {
            role: "body".into(),
            kind: BlockKind::Text,
            lines,
            font_px: body_fs,
            bold: false,
            mono: false,
            color: p.muted.clone(),
            line_height: 1.3,
            prefix: None,
            prefix_color: p.accent.clone(),
        });
    }

    if !scene.points.is_empty() {
        let body_fs = (t.body_px * shrink).max(t.min_body_px);
        let steps = archetype.id == "informative";
        let indent = body_fs * 1.25;
        for (i, point) in scene.points.iter().take(6).enumerate() {
            let lines = fit_text(
                point,
                (max_w - indent).max(body_fs * 4.0),
                body_fs,
                false,
                2,
                "point",
                &mut clipped,
            );
            let prefix = if steps {
                format!("{:02}", i + 1)
            } else {
                "•".to_string()
            };
            blocks.push(Block {
                role: "body".into(),
                kind: BlockKind::Text,
                lines,
                font_px: body_fs,
                bold: false,
                mono: false,
                color: p.primary.clone(),
                line_height: 1.25,
                prefix: Some(prefix),
                prefix_color: p.accent.clone(),
            });
        }
    }

    if !scene.annotations.is_empty() {
        let note_fs = (30.0 * shrink).max(t.min_body_px);
        for note in scene.annotations.iter().take(2) {
            let lines = fit_text(note, max_w, note_fs, false, 2, "annotation", &mut clipped);
            blocks.push(Block {
                role: "body".into(),
                kind: BlockKind::Text,
                lines,
                font_px: note_fs,
                bold: false,
                mono: false,
                color: p.accent_secondary.clone(),
                line_height: 1.25,
                prefix: None,
                prefix_color: p.accent.clone(),
            });
        }
    }

    if let Some(cta) = scene.cta.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let cta_fs = (t.body_px * shrink).max(t.min_body_px);
        let lines = fit_text(&cta, (max_w - 64.0).max(cta_fs * 4.0), cta_fs, true, 1, "cta", &mut clipped);
        blocks.push(Block {
            role: "body".into(),
            kind: BlockKind::Cta,
            lines,
            font_px: cta_fs,
            bold: true,
            mono: false,
            color: "#0A0C12".into(),
            line_height: 1.2,
            prefix: None,
            prefix_color: p.accent.clone(),
        });
    }

    (blocks, clipped)
}

fn total_blocks_height(blocks: &[Block]) -> f32 {
    let gaps = blocks.len().saturating_sub(1) as f32 * 14.0;
    blocks.iter().map(Block::height).sum::<f32>() + gaps
}

fn fit_blocks(
    archetype: &ArchetypeSpec,
    scene: &ResolvedScene,
    is_end: bool,
    has_media: bool,
    max_w: f32,
    max_h: f32,
) -> (Vec<Block>, Vec<String>) {
    let mut best: Option<(Vec<Block>, Vec<String>, f32)> = None;
    for step in 0..=12 {
        let shrink = (1.0 - step as f32 * 0.05).max(0.40);
        let (blocks, clipped) = build_blocks(archetype, scene, is_end, has_media, max_w, shrink);
        let height = total_blocks_height(&blocks);
        let fits = height <= max_h + 0.5 && clipped.is_empty();
        if fits {
            return (blocks, clipped);
        }
        best = Some((blocks, clipped, height));
    }
    let Some((blocks, mut clipped, height)) = best else {
        return (Vec::new(), vec!["layout produced no blocks".to_string()]);
    };
    if height > max_h + 0.5 {
        clipped.push(format!(
            "text block overflows its card ({height:.0}px needed, {max_h:.0}px available)"
        ));
    }
    (blocks, clipped)
}

struct Canvas {
    svg: String,
    boxes: Vec<FrameBox>,
    texts: Vec<TextMeta>,
}

impl Canvas {
    fn new(width: u32, height: u32, bg: &str, defs: &str) -> Self {
        let mut svg = String::new();
        svg.push_str(&format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">"##
        ));
        svg.push_str(defs);
        svg.push_str(&format!(r##"<rect width="{width}" height="{height}" fill="{bg}"/>"##));
        Self {
            svg,
            boxes: Vec::new(),
            texts: Vec::new(),
        }
    }

    fn push_box(&mut self, role: &str, x1: f32, y1: f32, x2: f32, y2: f32) {
        self.boxes.push(FrameBox {
            role: role.to_string(),
            x1,
            y1,
            x2,
            y2,
        });
    }

    fn text_el(
        &mut self,
        text: &str,
        x: f32,
        baseline: f32,
        font_px: f32,
        bold: bool,
        family: &str,
        fill: &str,
        anchor: &str,
        letter_spacing: Option<f32>,
        role: &str,
    ) -> f32 {
        let width = measure_text(text, font_px, bold)
            + letter_spacing.unwrap_or(0.0) * text.chars().count().saturating_sub(1) as f32;
        let weight = if bold { "700" } else { "400" };
        let anchor_attr = match anchor {
            "middle" => r##" text-anchor="middle""##,
            "end" => r##" text-anchor="end""##,
            _ => "",
        };
        let ls = letter_spacing
            .map(|v| format!(r##" letter-spacing="{v:.1}""##))
            .unwrap_or_default();
        self.svg.push_str(&format!(
            r##"<text x="{x:.1}" y="{baseline:.1}"{anchor_attr} font-family="{}" font-size="{font_px:.1}" font-weight="{weight}"{ls} fill="{fill}">{}</text>"##,
            xml_escape(family),
            xml_escape(text)
        ));
        self.texts.push(TextMeta {
            role: role.to_string(),
            font_px,
        });
        width
    }

    fn rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: &str,
        rx: f32,
        stroke: Option<&str>,
        stroke_opacity: Option<f32>,
    ) {
        let st = stroke
            .map(|c| {
                format!(
                    r##" stroke="{c}" stroke-width="2" stroke-opacity="{:.2}""##,
                    stroke_opacity.unwrap_or(1.0)
                )
            })
            .unwrap_or_default();
        self.svg.push_str(&format!(
            r##"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="{rx:.1}" fill="{fill}"{st}/>"##
        ));
    }

}

fn embed_still(path: &Path) -> Result<(String, String)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        other => bail!(
            "media still {} has unsupported format `{other}`; expected png or jpeg",
            path.display()
        ),
    };
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed reading media still {}", path.display()))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok((mime.to_string(), b64))
}

/// Normalize a scene media file to a PNG/JPEG still for SVG embedding.
/// For video clips, extract one frame at `at_sec` (clamped modulo clip duration).
pub fn prepare_media_still(
    path: &Path,
    is_video: bool,
    at_sec: f64,
    out_dir: &Path,
    tag: &str,
) -> Result<std::path::PathBuf> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !is_video && matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
        return Ok(path.to_path_buf());
    }
    std::fs::create_dir_all(out_dir)?;
    let out = out_dir.join(format!("{tag}.png"));
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args(["-y", "-hide_banner", "-loglevel", "error"]);
    if is_video {
        let dur = crate::video::tts::ffprobe_duration_sec(path).unwrap_or(0.0);
        let t = if dur > 0.0 { at_sec.rem_euclid(dur) } else { 0.0 };
        cmd.args(["-ss", &format!("{t:.3}")]);
    }
    cmd.arg("-i").arg(path).args(["-frames:v", "1"]).arg(&out);
    let output = cmd
        .output()
        .with_context(|| format!("failed to launch ffmpeg for media {}", path.display()))?;
    if !output.status.success() {
        bail!(
            "failed converting media {} to still: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
/// Render one beat as a deterministic 3-zone SVG frame (Header 0–18%,
/// Stage 18–80%, Caption Lane 82–96%) using the archetype design tokens.
pub fn render_frame_svg(
    archetype: &ArchetypeSpec,
    layout: &AspectLayout,
    scene: &ResolvedScene,
    caption_lines: &[String],
    still: Option<&Path>,
) -> Result<FrameBuild> {
    let w = layout.width as f32;
    let h = layout.height as f32;
    let tall = layout.height > layout.width;
    let pad = if tall { 64.0 } else { 96.0 };
    let card_pad = if tall { 26.0 } else { 32.0 };
    let header_bottom = h * archetype.layout.header_pct[1] as f32 / 100.0;
    let stage_top = h * archetype.layout.stage_pct[0] as f32 / 100.0;
    let stage_bottom = h * archetype.layout.stage_pct[1] as f32 / 100.0;
    let stage_h = stage_bottom - stage_top;
    let lane_top = h * archetype.layout.caption_lane_pct[0] as f32 / 100.0;
    let lane_bottom = h * archetype.layout.caption_lane_pct[1] as f32 / 100.0;
    let lane_h = lane_bottom - lane_top;

    let is_end = scene.kind == SceneKind::EndCard;
    let has_media = still.is_some() && !is_end;

    let mut media_rect: Option<(f32, f32, f32, f32)> = None;
    let mut text_card: Option<(f32, f32, f32, f32)> = None;
    let mut end_centered = false;
    let max_w: f32;
    let max_h: f32;

    if is_end {
        end_centered = true;
        max_w = (w - 2.0 * pad).min(if tall { w - 2.0 * pad } else { 1500.0 });
        max_h = stage_h - 40.0;
    } else if has_media && !tall {
        let avail_w = w - 2.0 * pad;
        let gap = 44.0;
        let media_pct = layout.media_width_pct.clamp(25, 70) as f32;
        let media_w = avail_w * media_pct / 100.0;
        let text_w = avail_w - media_w - gap;
        let card_y = stage_top + 20.0;
        let card_h = stage_h - 40.0;
        text_card = Some((pad, card_y, text_w, card_h));
        media_rect = Some((pad + text_w + gap, card_y, media_w, card_h));
        max_w = text_w - 2.0 * card_pad;
        max_h = card_h - 2.0 * card_pad;
    } else if has_media && tall {
        let media_h = (stage_h - 24.0) * 0.42;
        let media_y = stage_top + 12.0;
        media_rect = Some((pad, media_y, w - 2.0 * pad, media_h));
        let card_y = media_y + media_h + 20.0;
        let card_h = (stage_bottom - 20.0 - card_y).max(80.0);
        text_card = Some((pad, card_y, w - 2.0 * pad, card_h));
        max_w = w - 2.0 * pad - 2.0 * card_pad;
        max_h = card_h - 2.0 * card_pad;
    } else {
        let card_w = if tall { w - 2.0 * pad } else { (w - 2.0 * pad).min(1480.0) };
        max_w = card_w - 2.0 * card_pad;
        max_h = stage_h - 48.0 - 2.0 * card_pad;
    }

    let (blocks, mut clipped) = fit_blocks(archetype, scene, is_end, has_media, max_w, max_h);
    let total_h = total_blocks_height(&blocks);

    // Caption pill geometry + font fitting.
    let cap_base = archetype.typography.caption_px;
    let cap_min = archetype.typography.min_caption_px;
    let mut cap_fs = cap_base;
    let max_pill_text_w = w * 0.88 - 68.0;
    let lines: Vec<String> = caption_lines
        .iter()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    let lines = if lines.is_empty() {
        clipped.push("caption pill is empty".into());
        vec![String::new()]
    } else {
        lines
    };
    while lines.iter().any(|l| measure_text(l, cap_fs, true) > max_pill_text_w) && cap_fs > cap_min {
        cap_fs -= 1.0;
    }
    if lines.iter().any(|l| measure_text(l, cap_fs, true) > max_pill_text_w) {
        clipped.push("caption line is wider than the caption pill".into());
    }
    let max_line_w = lines
        .iter()
        .map(|l| measure_text(l, cap_fs, true))
        .fold(0.0_f32, f32::max);
    let pill_w = (max_line_w + 68.0).min(w - 48.0);
    let cap_step = cap_fs * 1.2;
    let pill_h = (lines.len() as f32 - 1.0) * cap_step + cap_fs * 1.06 + 28.0;
    if pill_h > lane_h + 0.5 {
        clipped.push(format!(
            "caption pill height {pill_h:.0}px exceeds caption lane {lane_h:.0}px"
        ));
    }
    let pill_x = (w - pill_w) / 2.0;
    let pill_y = lane_top + ((lane_h - pill_h) / 2.0).max(0.0);

    // Media definition + card background.
    let still_data = match (still, media_rect) {
        (Some(p), Some(_)) => Some(embed_still(p)?),
        _ => None,
    };
    let defs = if let Some((mx, my, mw, mh)) = media_rect {
        format!(
            r##"<defs><clipPath id="mediaClip"><rect x="{mx:.1}" y="{my:.1}" width="{mw:.1}" height="{mh:.1}" rx="28"/></clipPath></defs>"##
        )
    } else {
        String::new()
    };
    let mut canvas = Canvas::new(
        layout.width,
        layout.height,
        &archetype.palette.background,
        &defs,
    );

    // Header lane.
    let center_y = header_bottom / 2.0;
    let eye_fs = 30.0;
    let eye_base = center_y + 0.28 * eye_fs;
    let eye_spacing = 2.0;
    let eye_w = canvas.text_el(
        &scene.eyebrow,
        pad,
        eye_base,
        eye_fs,
        true,
        &archetype.typography.mono,
        &archetype.palette.accent,
        "start",
        Some(eye_spacing),
        "header",
    );
    canvas.push_box(
        "header",
        pad,
        eye_base - 0.78 * eye_fs,
        pad + eye_w,
        eye_base + 0.28 * eye_fs,
    );
    let brand = format!("QUEL · {}", archetype.label.to_uppercase());
    let brand_fs = 26.0;
    let brand_base = center_y + 0.28 * brand_fs;
    let brand_w = canvas.text_el(
        &brand,
        w - pad,
        brand_base,
        brand_fs,
        false,
        &archetype.typography.mono,
        &archetype.palette.muted,
        "end",
        Some(1.5),
        "header",
    );
    canvas.push_box(
        "header",
        w - pad - brand_w,
        brand_base - 0.78 * brand_fs,
        w - pad,
        brand_base + 0.28 * brand_fs,
    );

    // Media card + embedded still.
    if let (Some((mx, my, mw, mh)), Some((mime, b64))) = (media_rect, still_data) {
        canvas.rect(
            mx,
            my,
            mw,
            mh,
            &archetype.palette.surface,
            28.0,
            Some("#94A3B8"),
            Some(0.24),
        );
        let inset = 12.0;
        canvas.svg.push_str(&format!(
            r##"<g clip-path="url(#mediaClip)"><image x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" preserveAspectRatio="xMidYMid meet" href="data:{};base64,{}"/></g>"##,
            mx + inset,
            my + inset,
            (mw - 2.0 * inset).max(1.0),
            (mh - 2.0 * inset).max(1.0),
            mime,
            b64
        ));
        canvas.push_box("media", mx, my, mx + mw, my + mh);
    }

    // Compute text-card geometry for solo layouts, then draw card background.
    let (card_x, card_y, card_w, card_h) = if is_end {
        (0.0, 0.0, 0.0, 0.0)
    } else if let Some(rect) = text_card {
        rect
    } else {
        let card_w = max_w + 2.0 * card_pad;
        let card_h = total_h + 2.0 * card_pad;
        let card_x = (w - card_w) / 2.0;
        let card_y = stage_top + ((stage_h - card_h) / 2.0).max(12.0);
        (card_x, card_y, card_w, card_h)
    };
    if !is_end {
        canvas.rect(
            card_x,
            card_y,
            card_w,
            card_h,
            &archetype.palette.surface,
            28.0,
            Some("#94A3B8"),
            Some(0.24),
        );
    }

    // Draw text blocks.
    let align_center = end_centered;
    let text_left = if is_end {
        w / 2.0
    } else {
        card_x + card_pad
    };
    let mut cursor = if is_end {
        stage_top + ((stage_h - total_h) / 2.0).max(8.0)
    } else if text_card.is_some() {
        card_y + card_pad + ((card_h - 2.0 * card_pad - total_h) / 2.0).max(0.0)
    } else {
        card_y + card_pad
    };
    for block in &blocks {
        let fs = block.font_px;
        let family = if block.mono {
            &archetype.typography.mono
        } else if block.bold {
            &archetype.typography.display
        } else {
            &archetype.typography.body
        };
        match block.kind {
            BlockKind::Cta => {
                let max_w_line = block
                    .lines
                    .iter()
                    .map(|l| measure_text(l, fs, true))
                    .fold(0.0_f32, f32::max);
                let pill_w = max_w_line + 64.0;
                let pill_h = fs + 36.0;
                let px = if align_center {
                    (w - pill_w) / 2.0
                } else {
                    text_left
                };
                canvas.rect(
                    px,
                    cursor,
                    pill_w,
                    pill_h,
                    &archetype.palette.accent,
                    pill_h / 2.0,
                    None,
                    None,
                );
                let baseline = cursor + 18.0 + 0.78 * fs;
                let line = block.lines.first().map(String::as_str).unwrap_or("");
                canvas.text_el(
                    line,
                    px + 32.0,
                    baseline,
                    fs,
                    true,
                    family,
                    &block.color,
                    "start",
                    None,
                    &block.role,
                );
                canvas.push_box(&block.role, px, cursor, px + pill_w, cursor + pill_h);
                cursor += pill_h;
            }
            BlockKind::Text => {
                let line_step = block.line_step();
                let base = cursor + 0.78 * fs;
                let prefix_indent = if block.prefix.is_some() { fs * 1.25 } else { 0.0 };
                let draw_x = if align_center {
                    w / 2.0
                } else {
                    text_left + prefix_indent
                };
                let anchor = if align_center { "middle" } else { "start" };
                let max_line_w = block
                    .lines
                    .iter()
                    .map(|l| measure_text(l, fs, block.bold))
                    .fold(0.0_f32, f32::max);
                for (i, line) in block.lines.iter().enumerate() {
                    let y = base + i as f32 * line_step;
                    if i == 0
                        && let Some(prefix) = &block.prefix
                    {
                        canvas.text_el(
                            prefix,
                            text_left,
                            y,
                            fs,
                            true,
                            &archetype.typography.mono,
                            &block.prefix_color,
                            "start",
                            None,
                            &block.role,
                        );
                    }
                    canvas.text_el(
                        line,
                        draw_x,
                        y,
                        fs,
                        block.bold,
                        family,
                        &block.color,
                        anchor,
                        None,
                        &block.role,
                    );
                }
                let (x1, x2) = if align_center {
                    (w / 2.0 - max_line_w / 2.0, w / 2.0 + max_line_w / 2.0)
                } else {
                    (text_left, draw_x + max_line_w)
                };
                let box_h = (block.lines.len() as f32 - 1.0) * line_step + fs * 1.06;
                canvas.push_box(&block.role, x1, cursor, x2, cursor + box_h);
                cursor += block.height();
            }
        }
        cursor += 14.0;
    }

    // Caption lane pill (strictly inside 82–96%).
    canvas.rect(
        pill_x,
        pill_y,
        pill_w,
        pill_h,
        &archetype.palette.caption_bg,
        pill_h / 2.0,
        Some("#FFFFFF"),
        Some(0.18),
    );
    for (i, line) in lines.iter().enumerate() {
        let baseline = pill_y + 14.0 + 0.78 * cap_fs + i as f32 * cap_step;
        canvas.text_el(
            line,
            w / 2.0,
            baseline,
            cap_fs,
            true,
            &archetype.typography.body,
            &archetype.palette.caption_fg,
            "middle",
            None,
            "caption",
        );
    }
    canvas.push_box("caption", pill_x, pill_y, pill_x + pill_w, pill_y + pill_h);

    let has_content = blocks
        .iter()
        .any(|b| b.lines.iter().any(|l| !l.trim().is_empty()))
        || has_media;
    canvas.svg.push_str("</svg>");
    let Canvas { svg, boxes, texts } = canvas;
    Ok(FrameBuild {
        svg,
        boxes,
        texts,
        clipped,
        has_media,
        has_content,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::archetypes;

    fn sample_scene() -> ResolvedScene {
        ResolvedScene {
            id: "s1".into(),
            kind: SceneKind::Hook,
            eyebrow: "QUEL".into(),
            headline: "Launch without overlaps".into(),
            body: Some("Pure Rust SVG frames, no browser".into()),
            points: vec!["Zone grid".into(), "Caption lane".into()],
            annotations: vec![],
            cta: None,
            media_path: None,
            media_is_video: false,
        }
    }

    #[test]
    fn frame_svg_uses_three_zones_and_token_fonts() {
        let spec = archetypes::load("product_launch").unwrap();
        let layout = spec.aspect("16:9").unwrap();
        let scene = sample_scene();
        let frame = render_frame_svg(
            &spec,
            layout,
            &scene,
            &["Line one".into(), "Line two".into()],
            None,
        )
        .expect("frame renders");
        assert!(frame.svg.contains("width=\"1920\" height=\"1080\""));
        assert!(frame.svg.contains("font-size=\"30.0\""), "header token");
        assert!(frame.has_content);
        assert!(frame.clipped.is_empty(), "clipped: {:?}", frame.clipped);
        let roles: Vec<&str> = frame.boxes.iter().map(|b| b.role.as_str()).collect();
        assert!(roles.contains(&"header"));
        assert!(roles.contains(&"headline"));
        assert!(roles.contains(&"caption"));
        // Header boxes stay in the top 18%; caption pill stays in 82–96%.
        for b in &frame.boxes {
            if b.role == "header" {
                assert!(b.y2 <= 1080.0 * 0.18 + 1.0, "header box {b:?}");
            }
            if b.role == "caption" {
                assert!(b.y1 >= 1080.0 * 0.82 - 1.0 && b.y2 <= 1080.0 * 0.96 + 1.0, "caption box {b:?}");
            }
        }
    }
}
