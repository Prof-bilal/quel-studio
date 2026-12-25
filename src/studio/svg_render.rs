use crate::studio::{NanoBananaResult, StudioReview};
use anyhow::{Context, Result, bail};
use std::path::Path;
use std::sync::{Arc, OnceLock};

static SYSTEM_FONTS: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();

fn system_font_db() -> Arc<resvg::usvg::fontdb::Database> {
    SYSTEM_FONTS
        .get_or_init(|| {
            let mut db = resvg::usvg::fontdb::Database::new();
            db.load_system_fonts();
            // Sandboxed/headless environments may have no system fonts at
            // all; embed the studio font pack so SVG text always resolves.
            for data in [
                include_bytes!("../../assets/studio/fonts/Inter-Regular.ttf").as_slice(),
                include_bytes!("../../assets/studio/fonts/Inter-Bold.ttf").as_slice(),
                include_bytes!("../../assets/studio/fonts/LiberationSans-Regular.ttf").as_slice(),
                include_bytes!("../../assets/studio/fonts/LiberationSans-Bold.ttf").as_slice(),
                include_bytes!("../../assets/studio/fonts/LiberationMono-Regular.ttf").as_slice(),
                include_bytes!("../../assets/studio/fonts/LiberationMono-Bold.ttf").as_slice(),
            ] {
                let _ = db.load_font_data(data.to_vec());
            }
            let _ = db.set_sans_serif_family("Inter");
            let _ = db.set_monospace_family("Liberation Mono");
            let _ = db.set_serif_family("Liberation Sans");
            Arc::new(db)
        })
        .clone()
}

fn has_svg_root(svg_xml: &str) -> bool {
    let mut rest = svg_xml.trim_start();
    loop {
        if rest.starts_with("<?xml") {
            if let Some(end) = rest.find("?>") {
                rest = rest[end + 2..].trim_start();
                continue;
            }
            return false;
        }
        if rest.starts_with("<!--") {
            if let Some(end) = rest.find("-->") {
                rest = rest[end + 3..].trim_start();
                continue;
            }
            return false;
        }
        break;
    }
    rest.get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("<svg"))
}

fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "local-svg".to_string()
    } else {
        out.chars().take(48).collect()
    }
}

/// Rasterize an SVG string into a crisp 2x PNG (max 2560px) and save both `.svg` and `.png`.
pub fn render_svg_string_to_png(
    svg_xml: &str,
    out_dir: &Path,
    slug: &str,
) -> Result<NanoBananaResult> {
    if !has_svg_root(svg_xml) {
        bail!("SVG render failed: input must have a root <svg> element");
    }

    let db = system_font_db();
    let font_resolver = resvg::usvg::FontdbResolver::new(move || db);
    let resolvers = resvg::usvg::Resolvers {
        font: &font_resolver,
        ..Default::default()
    };
    let options = resvg::usvg::Options {
        font_family: "DejaVu Sans".to_string(),
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_str(svg_xml, &options, &resolvers)
        .context("failed to parse SVG XML")?;

    let size = tree.size();
    let src_w = size.width().max(1.0);
    let src_h = size.height().max(1.0);
    let max_scale = 2560.0 / src_w.max(src_h);
    let scale = 2.0_f32.min(max_scale).max(0.0001);
    let out_w = (src_w * scale).round().clamp(1.0, 2560.0) as u32;
    let out_h = (src_h * scale).round().clamp(1.0, 2560.0) as u32;
    let scale_x = out_w as f32 / src_w;
    let scale_y = out_h as f32 / src_h;

    let mut pixmap = resvg::tiny_skia::Pixmap::new(out_w, out_h)
        .context("failed to allocate SVG raster buffer")?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale_x, scale_y),
        &mut pixmap.as_mut(),
    );
    let png_bytes = pixmap
        .encode_png()
        .context("failed to encode rendered SVG as PNG")?;

    std::fs::create_dir_all(out_dir)
        .with_context(|| format!("failed creating SVG output directory {}", out_dir.display()))?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let stem = format!("{}-{}", slugify(slug), &id[..8]);
    let svg_path = out_dir.join(format!("{stem}.svg"));
    let png_path = out_dir.join(format!("{stem}.png"));
    std::fs::write(&svg_path, svg_xml)
        .with_context(|| format!("failed writing {}", svg_path.display()))?;
    std::fs::write(&png_path, &png_bytes)
        .with_context(|| format!("failed writing {}", png_path.display()))?;

    Ok(NanoBananaResult {
        path: png_path,
        model: "local/resvg-svg ($0 offline)".into(),
        caption: Some(format!(
            "Rendered locally with resvg at {out_w}×{out_h} px (2× crisp vector raster, $0 offline). SVG source: `{}`",
            svg_path.display()
        )),
        bytes_written: png_bytes.len(),
        review: None,
    })
}

/// Rasterize an SVG string at its native pixel size, so a 640x360 SVG becomes a 640x360 PNG.
pub fn render_svg_string_to_png_exact(
    svg_xml: &str,
    out_dir: &Path,
    slug: &str,
) -> Result<NanoBananaResult> {
    std::fs::create_dir_all(out_dir)
        .with_context(|| format!("failed creating SVG output directory {}", out_dir.display()))?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let stem = format!("{}-{}", slugify(slug), &id[..8]);
    let svg_path = out_dir.join(format!("{stem}.svg"));
    let png_path = out_dir.join(format!("{stem}.png"));
    std::fs::write(&svg_path, svg_xml)
        .with_context(|| format!("failed writing {}", svg_path.display()))?;
    let (out_w, out_h) = render_svg_to_png_file(svg_xml, &png_path)?;
    let bytes_written = std::fs::metadata(&png_path).map(|m| m.len() as usize).unwrap_or(0);
    Ok(NanoBananaResult {
        path: png_path,
        model: "local/resvg-svg ($0 offline)".into(),
        caption: Some(format!(
            "Rendered locally with resvg at {out_w}×{out_h} px (native size, $0 offline). SVG source: `{}`",
            svg_path.display()
        )),
        bytes_written,
        review: None,
    })
}

/// Rasterize an SVG frame to a PNG at the exact SVG pixel size (no upscaling).
/// Used by the video engine to turn still SVG frames into FFmpeg inputs.
pub fn render_svg_to_png_file(svg_xml: &str, out_png: &Path) -> Result<(u32, u32)> {
    if !has_svg_root(svg_xml) {
        bail!("SVG render failed: input must have a root <svg> element");
    }
    let db = system_font_db();
    let font_resolver = resvg::usvg::FontdbResolver::new(move || db);
    let resolvers = resvg::usvg::Resolvers {
        font: &font_resolver,
        ..Default::default()
    };
    let options = resvg::usvg::Options {
        font_family: "DejaVu Sans".to_string(),
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_str(svg_xml, &options, &resolvers)
        .context("failed to parse SVG XML")?;
    let size = tree.size();
    let width = size.width().max(1.0).round() as u32;
    let height = size.height().max(1.0).round() as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)
        .context("failed to allocate SVG raster buffer")?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(width as f32 / size.width(), height as f32 / size.height()),
        &mut pixmap.as_mut(),
    );
    let png_bytes = pixmap
        .encode_png()
        .context("failed to encode rendered SVG as PNG")?;
    if let Some(parent) = out_png.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed creating output directory {}", parent.display()))?;
    }
    std::fs::write(out_png, &png_bytes)
        .with_context(|| format!("failed writing {}", out_png.display()))?;
    Ok((width, height))
}

#[derive(Debug, Clone, Copy)]
struct SvgTheme {
    bg: &'static str,
    primary: &'static str,
    muted: &'static str,
    accent: &'static str,
    bars: &'static str,
    bar: &'static str,
    border: &'static str,
}

fn has_word(low: &str, word: &str) -> bool {
    low.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|w| w == word)
}

fn detect_theme(prompt: &str) -> SvgTheme {
    let low = prompt.to_ascii_lowercase();
    // Avoid matching "light" inside words such as "lightweight" or "highlight".
    let wants_light = low.contains("white bg")
        || low.contains("white background")
        || low.contains("light background")
        || low.contains("light mode")
        || low.contains("on white")
        || has_word(&low, "light");
    if wants_light {
        SvgTheme {
            bg: "#FFFFFF",
            primary: "#0F172A",
            muted: "#64748B",
            accent: "#0F766E",
            bars: "#E2E8F0",
            bar: "#94A3B8",
            border: "#CBD5E1",
        }
    } else {
        SvgTheme {
            bg: "#0B0F17",
            primary: "#F8FAFC",
            muted: "#94A3B8",
            accent: "#14B8A6",
            bars: "#1E293B",
            bar: "#475569",
            border: "#334155",
        }
    }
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

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        out.push('…');
        out
    }
}

fn normalize_ws(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_raw_svg_block(prompt: &str) -> Option<String> {
    let lower = prompt.to_ascii_lowercase();
    let start = lower.find("<svg")?;
    let end_rel = lower[start..].find("</svg>")?;
    let end = start + end_rel + "</svg>".len();
    prompt.get(start..end).map(|s| s.trim().to_string())
}

fn strip_theme_prefix(raw: &str) -> String {
    let mut s = raw.trim();
    let lower = s.to_ascii_lowercase();
    for prefix in [
        "white background",
        "white bg",
        "light background",
        "light mode",
        "light",
        "dark background",
        "dark mode",
        "dark bg",
        "dark",
    ] {
        if lower.starts_with(prefix) {
            let rest = &s[prefix.len()..];
            if rest.is_empty()
                || rest
                    .chars()
                    .next()
                    .is_some_and(|c| !c.is_ascii_alphanumeric())
            {
                s = rest
                    .trim_start_matches(|c: char| {
                        c.is_whitespace() || matches!(c, ':' | '-' | '=' | '—' | '–' | ',')
                    })
                    .trim();
            }
            break;
        }
    }
    s.to_string()
}

fn clean_label(raw: &str) -> String {
    let mut label = raw
        .trim()
        .trim_matches(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '-' | '*' | '+' | '•' | '–' | '—' | ':' | '=' | '"' | '`'
                )
        })
        .trim();
    if let Some((_, after)) = label.rsplit_once(':') {
        label = after.trim();
    }
    for sep in [". ", "? ", "! "] {
        if let Some(idx) = label.rfind(sep) {
            let tail = label[idx + sep.len()..].trim();
            if !tail.is_empty() {
                label = tail;
            }
        }
    }
    let label = strip_theme_prefix(label);
    truncate_chars(&label, 80)
}

fn is_theme_label(label: &str) -> bool {
    matches!(
        label.trim().to_ascii_lowercase().as_str(),
        "white bg"
            | "white background"
            | "light"
            | "light background"
            | "light mode"
            | "dark"
            | "dark bg"
            | "dark background"
            | "dark mode"
    )
}

/// Find a numeric token and its short unit (for example `0.47 MB`, `42ms`, `18%`).
fn find_value_token(input: &str) -> Option<(usize, usize)> {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let start = i;
            let mut j = i;
            while j < bytes.len()
                && (bytes[j].is_ascii_digit() || bytes[j] == b'.' || bytes[j] == b',')
            {
                j += 1;
            }
            let mut num_end = j;
            while num_end > start && matches!(bytes[num_end - 1], b'.' | b',') {
                num_end -= 1;
            }
            if num_end == start {
                i += 1;
                continue;
            }
            let mut unit_start = num_end;
            while unit_start < bytes.len() && bytes[unit_start] == b' ' {
                unit_start += 1;
            }
            let mut unit_end = unit_start;
            while unit_end < bytes.len()
                && (bytes[unit_end].is_ascii_alphabetic()
                    || bytes[unit_end] == b'%'
                    || bytes[unit_end] == b'/')
            {
                unit_end += 1;
            }
            let unit_len = unit_end - unit_start;
            if (1..=4).contains(&unit_len) {
                return Some((start, unit_end));
            }
            i = num_end;
            continue;
        }
        i += 1;
    }
    None
}

fn parse_numeric_item(segment: &str) -> Option<(String, String)> {
    let seg = segment
        .trim()
        .trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '-' | '*' | '+' | '•' | '–' | '—')
        })
        .trim();
    if seg.is_empty() {
        return None;
    }

    if let Some((left, right)) = seg.split_once('=') {
        let label = clean_label(left);
        if let Some((start, end)) = find_value_token(right) {
            let value = right[start..end].trim().to_string();
            if !label.is_empty() && !is_theme_label(&label) {
                return Some((label, value));
            }
        }
    }

    if let Some((left, right)) = seg.split_once(':') {
        let label = clean_label(left);
        let low = label.to_ascii_lowercase();
        if !label.is_empty()
            && !is_theme_label(&low)
            && !label.chars().all(|c| c.is_ascii_digit())
        {
            let trimmed_right = right.trim_start();
            if let Some((start, end)) = find_value_token(trimmed_right)
                && start == 0
            {
                return Some((label, trimmed_right[start..end].trim().to_string()));
            }
        }
    }

    if let Some((start, end)) = find_value_token(seg) {
        let label = clean_label(&seg[..start]);
        if !label.is_empty()
            && label.chars().count() <= 40
            && !is_theme_label(&label)
            && !label.chars().all(|c| c.is_ascii_digit())
        {
            return Some((label, seg[start..end].trim().to_string()));
        }
    }
    None
}

/// Split prompt data on separators while preserving thousands separators (`1,950`).
fn split_item_segments(prompt: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let bytes = prompt.as_bytes();
    let mut start = 0usize;
    for i in 0..bytes.len() {
        let b = bytes[i];
        let is_comma_thousands = b == b','
            && i > 0
            && i + 1 < bytes.len()
            && bytes[i - 1].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit();
        let is_sep = matches!(b, b'\n' | b';' | b'|') || (b == b',' && !is_comma_thousands);
        let is_bullet_sep = prompt[i..].starts_with('•');
        if is_sep || is_bullet_sep {
            if start < i {
                segments.push(&prompt[start..i]);
            }
            start = i + if is_bullet_sep { '•'.len_utf8() } else { 1 };
        }
    }
    if start < prompt.len() {
        segments.push(&prompt[start..]);
    }
    segments
}

fn extract_numeric_items(prompt: &str) -> Vec<(String, String)> {
    let mut items: Vec<(String, String)> = Vec::new();
    for raw_segment in split_item_segments(prompt) {
        if let Some((label, value)) = parse_numeric_item(raw_segment)
            && !items.iter().any(|(existing_label, existing_value)| {
                existing_label == &label && existing_value == &value
            })
        {
            items.push((label, value));
        }
    }
    items
}

fn parse_numeric_value(value: &str) -> f64 {
    let numeric: String = value
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
        .filter(|c| *c != ',')
        .collect();
    numeric.parse::<f64>().unwrap_or(0.0)
}

fn derive_title(prompt: &str, items: &[(String, String)]) -> String {
    // Prefer explicit title/headline/hook fields.
    for line in prompt.lines() {
        let trimmed = line.trim();
        for prefix in ["title:", "headline:", "hook:"] {
            if let Some(rest) = strip_prefix_ci(trimmed, prefix) {
                let rest = rest.trim();
                if !rest.is_empty() {
                    return truncate_chars(rest, 90);
                }
            }
        }
    }

    let first_line = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(prompt)
        .trim();
    if let Some((before, right)) = first_line.split_once(':') {
        let before_trimmed = before.trim();
        let low = before_trimmed.to_ascii_lowercase();
        let directive = low.starts_with("create ")
            || low.starts_with("make ")
            || low.starts_with("design ")
            || low.starts_with("generate ")
            || low.starts_with("build ");
        if !before_trimmed.is_empty()
            && !is_theme_label(&low)
            && !directive
            && !before_trimmed.contains('=')
            && !before_trimmed.chars().all(|c| c.is_ascii_digit())
            && !right.trim().is_empty()
        {
            return truncate_chars(before_trimmed, 64);
        }
    }

    // A single benchmark item often carries a redundant "benchmark card" suffix.
    if items.len() == 1 {
        let label = items[0].0.trim();
        let low = label.to_ascii_lowercase();
        for suffix in [" benchmark card", " benchmark", " card"] {
            if let Some(stripped) = label.strip_suffix(suffix)
                && !stripped.trim().is_empty()
                && low.ends_with(suffix)
            {
                return truncate_chars(stripped.trim(), 64);
            }
        }
    }

    if items.is_empty() {
        let cleaned = strip_theme_prefix(first_line);
        let cleaned =
            cleaned.trim_matches(|c: char| matches!(c, ':' | '-' | '—' | '–') || c.is_whitespace());
        if !cleaned.is_empty() {
            return truncate_chars(cleaned, 64);
        }
    }
    "Performance Comparison".to_string()
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.len() < prefix.len() {
        return None;
    }
    if text[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&text[prefix.len()..])
    } else {
        None
    }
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

fn measure_text(text: &str, font_size: f32, bold: bool) -> f32 {
    let width: f32 = text.chars().map(char_width_factor).sum::<f32>() * font_size;
    if bold { width * 1.06 } else { width }
}

fn truncate_to_width(text: &str, max_width: f32, font_size: f32, bold: bool) -> String {
    if measure_text(text, font_size, bold) <= max_width {
        return text.to_string();
    }
    let ellipsis = "…";
    let budget = (max_width - measure_text(ellipsis, font_size, bold)).max(0.0);
    let mut out = String::new();
    let mut used = 0.0;
    for ch in text.chars() {
        let w = char_width_factor(ch) * font_size * if bold { 1.06 } else { 1.0 };
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str(ellipsis);
    out
}

fn wrap_text_width(text: &str, max_width: f32, font_size: f32, bold: bool) -> Vec<String> {
    let max_width = max_width.max(font_size * 1.5);
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_w = 0.0_f32;
    for word in normalize_ws(text).split_whitespace() {
        let word_w = measure_text(word, font_size, bold);
        if word_w > max_width {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            let mut chunk = String::new();
            let mut chunk_w = 0.0;
            for ch in word.chars() {
                let w = char_width_factor(ch) * font_size * if bold { 1.06 } else { 1.0 };
                if !chunk.is_empty() && chunk_w + w > max_width {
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
        let space_w = if current.is_empty() { 0.0 } else { font_size * 0.30 };
        if !current.is_empty() && current_w + space_w + word_w > max_width {
            lines.push(std::mem::take(&mut current));
            current_w = 0.0;
        }
        if !current.is_empty() {
            current.push(' ');
            current_w += font_size * 0.30;
        }
        current.push_str(word);
        current_w += word_w;
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

fn fit_wrapped(
    text: &str,
    max_width: f32,
    font_size: f32,
    bold: bool,
    max_lines: usize,
) -> (Vec<String>, bool) {
    let mut lines = wrap_text_width(text, max_width, font_size, bold);
    if lines.len() <= max_lines {
        return (lines, false);
    }
    lines.truncate(max_lines.max(1));
    if let Some(last) = lines.last_mut() {
        *last = truncate_to_width(last, max_width, font_size, bold);
    }
    (lines, true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Anchor {
    Start,
    Middle,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoxKind {
    Text,
    Bar,
}

#[derive(Debug, Clone)]
struct LayoutBox {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    label: String,
    kind: BoxKind,
}

struct SvgDoc {
    svg: String,
    boxes: Vec<LayoutBox>,
    rendered: Vec<String>,
    truncated: bool,
    width: u32,
    height: u32,
    safe_margin: f32,
}

impl SvgDoc {
    fn new(width: u32, height: u32, bg: &str, safe_margin: f32) -> Self {
        let mut svg = String::new();
        svg.push_str(&format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">"##
        ));
        svg.push_str(&format!(
            r##"<rect width="{width}" height="{height}" fill="{bg}"/>"##
        ));
        Self {
            svg,
            boxes: Vec::new(),
            rendered: Vec::new(),
            truncated: false,
            width,
            height,
            safe_margin,
        }
    }

    fn raw(&mut self, fragment: &str) {
        self.svg.push_str(fragment);
    }

    fn rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: &str,
        rx: f32,
        opacity: Option<f32>,
        stroke: Option<(&str, f32)>,
    ) {
        let op = opacity
            .map(|o| format!(r##" fill-opacity="{o:.2}""##))
            .unwrap_or_default();
        let st = stroke
            .map(|(c, sw)| format!(r##" stroke="{c}" stroke-width="{sw:.1}""##))
            .unwrap_or_default();
        self.svg.push_str(&format!(
            r##"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="{rx:.1}" fill="{fill}"{op}{st}/>"##
        ));
    }

    fn bar_box(&mut self, x: f32, y: f32, w: f32, h: f32, label: &str) {
        self.boxes.push(LayoutBox {
            x1: x,
            y1: y,
            x2: x + w,
            y2: y + h,
            label: label.to_string(),
            kind: BoxKind::Bar,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        x: f32,
        y: f32,
        anchor: Anchor,
        text: &str,
        font_size: f32,
        bold: bool,
        mono: bool,
        fill: &str,
        letter_spacing: Option<f32>,
    ) -> f32 {
        let width = measure_text(text, font_size, bold)
            + letter_spacing.unwrap_or(0.0) * text.chars().count().saturating_sub(1) as f32;
        let (x1, x2) = match anchor {
            Anchor::Start => (x, x + width),
            Anchor::Middle => (x - width / 2.0, x + width / 2.0),
            Anchor::End => (x - width, x),
        };
        self.boxes.push(LayoutBox {
            x1,
            y1: y - font_size * 0.78,
            x2,
            y2: y + font_size * 0.28,
            label: text.to_string(),
            kind: BoxKind::Text,
        });
        self.rendered.push(text.to_string());
        let family = if mono {
            "DejaVu Sans Mono, monospace"
        } else {
            "Inter, DejaVu Sans, sans-serif"
        };
        let weight = if bold { "700" } else { "400" };
        let anchor_attr = match anchor {
            Anchor::Start => "",
            Anchor::Middle => r##" text-anchor="middle""##,
            Anchor::End => r##" text-anchor="end""##,
        };
        let ls = letter_spacing
            .map(|v| format!(r##" letter-spacing="{v:.1}""##))
            .unwrap_or_default();
        self.svg.push_str(&format!(
            r##"<text x="{x:.1}" y="{y:.1}"{anchor_attr} font-family="{family}" font-size="{font_size:.1}" font-weight="{weight}"{ls} fill="{fill}">{}</text>"##,
            xml_escape(text)
        ));
        width
    }

    #[allow(clippy::too_many_arguments)]
    fn wrapped(
        &mut self,
        x: f32,
        y: f32,
        anchor: Anchor,
        text: &str,
        max_width: f32,
        font_size: f32,
        bold: bool,
        mono: bool,
        fill: &str,
        line_height: f32,
        max_lines: usize,
    ) -> (f32, bool) {
        let (lines, truncated) = fit_wrapped(text, max_width, font_size, bold, max_lines);
        if truncated {
            self.truncated = true;
        }
        let mut cur_y = y;
        for (idx, line) in lines.iter().enumerate() {
            if idx > 0 {
                cur_y += line_height;
            }
            self.text(x, cur_y, anchor, line, font_size, bold, mono, fill, None);
        }
        (cur_y, truncated)
    }

    fn finish(mut self) -> CardBuild {
        self.svg.push_str("</svg>");
        CardBuild {
            svg: self.svg,
            boxes: self.boxes,
            rendered: self.rendered,
            truncated: self.truncated,
            width: self.width,
            height: self.height,
            safe_margin: self.safe_margin,
        }
    }
}

struct CardBuild {
    svg: String,
    boxes: Vec<LayoutBox>,
    rendered: Vec<String>,
    truncated: bool,
    width: u32,
    height: u32,
    safe_margin: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardTemplate {
    Benchmark,
    XPost,
    LinkedInPost,
    GitHubSocial,
    Editorial,
}

impl CardTemplate {
    fn label(self) -> &'static str {
        match self {
            Self::Benchmark => "benchmark_chart",
            Self::XPost => "x_post_card",
            Self::LinkedInPost => "linkedin_post_card",
            Self::GitHubSocial => "github_social_preview",
            Self::Editorial => "editorial_card",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SocialPlatform {
    X,
    LinkedIn,
    GitHub,
}

impl SocialPlatform {
    fn label(self) -> &'static str {
        match self {
            Self::X => "X",
            Self::LinkedIn => "LINKEDIN",
            Self::GitHub => "GITHUB",
        }
    }
}

fn has_x_post_intent(low: &str) -> bool {
    let has_x_token = low
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
        .any(|w| w == "x" || w == "x.com");
    has_x_token
        && (low.contains("post")
            || low.contains("thread")
            || low.contains("card")
            || low.contains("launch")
            || low.contains("social")
            || low.contains("visual"))
}

fn detect_platform(low: &str) -> Option<SocialPlatform> {
    if has_word(low, "github")
        || low.contains("github.com")
        || low.contains("social preview")
        || low.contains("repo card")
    {
        Some(SocialPlatform::GitHub)
    } else if has_word(low, "linkedin") || low.contains("linkedin.com") {
        Some(SocialPlatform::LinkedIn)
    } else if has_word(low, "twitter") || low.contains("x.com") || has_x_post_intent(low) {
        Some(SocialPlatform::X)
    } else {
        None
    }
}

fn has_explicit_benchmark_intent(low: &str) -> bool {
    has_word(low, "benchmark")
        || has_word(low, "chart")
        || has_word(low, "graph")
        || has_word(low, "infographic")
        || has_word(low, "comparison")
        || has_word(low, "compare")
        || low.contains(" vs ")
        || low.contains("data visual")
}

fn has_benchmark_intent(low: &str, items: &[(String, String)]) -> bool {
    let explicit = has_explicit_benchmark_intent(low);
    let data_units = low.contains("mib")
        || low.contains("mb")
        || low.contains("gb")
        || low.contains("ms")
        || low.contains("pss")
        || low.contains("rss")
        || low.contains("latency")
        || low.contains("throughput")
        || low.contains("memory")
        || low.contains("faster")
        || low.contains("smaller");
    let equal_signs = low.matches('=').count() >= 2;
    !items.is_empty() && (explicit || (items.len() >= 2 && data_units && equal_signs))
}

fn parse_ratio(aspect_ratio: Option<&str>) -> Option<(u32, u32)> {
    let raw = aspect_ratio?.trim();
    let (a, b) = raw.split_once(':')?;
    let rw: u32 = a.trim().parse().ok()?;
    let rh: u32 = b.trim().parse().ok()?;
    if rw == 0 || rh == 0 {
        return None;
    }
    Some((rw, rh))
}

fn canvas_for_ratio(rw: u32, rh: u32) -> (u32, u32) {
    match (rw, rh) {
        (16, 9) => (1600, 900),
        (2, 1) => (1280, 640),
        (1, 1) => (1080, 1080),
        (4, 5) => (1080, 1350),
        (9, 16) => (1080, 1920),
        (3, 2) => (1200, 800),
        (3, 1) => (1500, 500),
        _ => {
            let width = 1600.0;
            let height = (width * rh as f32 / rw as f32).clamp(480.0, 1920.0);
            ((width as u32).max(640), ((height as u32) / 2 * 2).max(320))
        }
    }
}

fn choose_canvas(
    low: &str,
    template: CardTemplate,
    platform: Option<SocialPlatform>,
    aspect_ratio: Option<&str>,
) -> (u32, u32) {
    if template == CardTemplate::GitHubSocial {
        return (1280, 640);
    }
    if let Some((rw, rh)) = parse_ratio(aspect_ratio) {
        return canvas_for_ratio(rw, rh);
    }
    match template {
        CardTemplate::XPost => {
            if low.contains("portrait") || low.contains("vertical") || low.contains("4:5") {
                (1080, 1350)
            } else if low.contains("square") || low.contains("1:1") {
                (1080, 1080)
            } else {
                (1600, 900)
            }
        }
        CardTemplate::LinkedInPost => {
            if low.contains("landscape")
                || low.contains("wide")
                || low.contains("link preview")
                || low.contains("1.91")
            {
                (1200, 628)
            } else if low.contains("square") || low.contains("1:1") {
                (1080, 1080)
            } else {
                (1080, 1350)
            }
        }
        CardTemplate::Benchmark => match platform {
            Some(SocialPlatform::X) => (1600, 900),
            Some(SocialPlatform::LinkedIn) => (1080, 1350),
            Some(SocialPlatform::GitHub) => (1280, 640),
            None => (1600, 900),
        },
        CardTemplate::Editorial => {
            if low.contains("portrait") || low.contains("vertical") {
                (1080, 1350)
            } else {
                (1600, 900)
            }
        }
        CardTemplate::GitHubSocial => (1280, 640),
    }
}

fn detect_template(
    prompt: &str,
    aspect_ratio: Option<&str>,
    items: &[(String, String)],
) -> (CardTemplate, Option<SocialPlatform>, (u32, u32)) {
    let low = prompt.to_ascii_lowercase();
    let platform = detect_platform(&low);
    let social_format = low.contains("post")
        || low.contains("thread")
        || low.contains("card")
        || low.contains("social")
        || low.contains("preview")
        || low.contains("template")
        || low.contains("carousel");
    let explicit_bench = has_explicit_benchmark_intent(&low);
    let bench_by_data = has_benchmark_intent(&low, items);
    let template = if explicit_bench || (bench_by_data && !(platform.is_some() && social_format)) {
        CardTemplate::Benchmark
    } else {
        match platform {
            Some(SocialPlatform::GitHub) => CardTemplate::GitHubSocial,
            Some(SocialPlatform::LinkedIn) => CardTemplate::LinkedInPost,
            Some(SocialPlatform::X) => CardTemplate::XPost,
            None => CardTemplate::Editorial,
        }
    };
    let canvas = choose_canvas(&low, template, platform, aspect_ratio);
    (template, platform, canvas)
}

/// True when the prompt asks for crisp text/data/social template output. Such
/// prompts should use the deterministic local vector renderer instead of a
/// diffusion model that garbles text or invents numbers.
pub fn prompt_prefers_vector_template(prompt: &str) -> bool {
    if extract_raw_svg_block(prompt).is_some() {
        return true;
    }
    let low = prompt.to_ascii_lowercase();
    let items = extract_numeric_items(prompt);
    let (template, _, _) = detect_template(prompt, None, &items);
    if template != CardTemplate::Editorial {
        return true;
    }
    [
        "infographic",
        "benchmark",
        "chart",
        "social preview",
        "hook-ready",
        "linkedin",
        "github",
        "twitter",
        "x post",
        "thread",
        "carousel",
        "launch card",
        "template",
    ]
    .iter()
    .any(|needle| low.contains(needle))
}

#[derive(Debug, Clone, Default)]
struct PromptContent {
    title: String,
    subtitle: Option<String>,
    points: Vec<String>,
    stats: Vec<(String, String)>,
    repo: Option<String>,
}

fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (idx, ch) in chars.iter().enumerate() {
        current.push(*ch);
        let is_end = matches!(ch, '.' | '!' | '?');
        let next_is_space = chars.get(idx + 1).is_some_and(|c| c.is_whitespace());
        if is_end && next_is_space {
            let trimmed = current.trim().to_string();
            if !trimmed.is_empty() {
                out.push(trimmed);
            }
            current.clear();
        }
    }
    let trimmed = current.trim().to_string();
    if !trimmed.is_empty() {
        out.push(trimmed);
    }
    out
}

fn strip_directive_sentence(sentence: &str) -> String {
    let trimmed = sentence.trim().trim_matches(['"', '\'']);
    let low = trimmed.to_ascii_lowercase();
    let is_directive = ["create ", "make ", "design ", "generate ", "build ", "render ", "draw "]
        .iter()
        .any(|verb| low.starts_with(verb));
    if !is_directive {
        return trimmed.to_string();
    }
    let earliest = [" about ", " for ", " showing ", " that ", " with ", ":"]
        .into_iter()
        .filter_map(|marker| low.find(marker).map(|idx| (idx, marker)))
        .min_by_key(|(idx, _)| *idx);
    if let Some((idx, marker)) = earliest {
        let rest = trimmed[idx + marker.len()..].trim();
        if !rest.is_empty() {
            return rest.trim_matches([':', '-', '—', '–', ' ']).to_string();
        }
    }
    String::new()
}

fn split_long_candidate(text: &str) -> Vec<String> {
    if text.chars().count() <= 96 {
        return vec![text.to_string()];
    }
    let mut parts = Vec::new();
    let mut rest = text.trim().to_string();
    while rest.chars().count() > 96 {
        let low = rest.to_ascii_lowercase();
        let best = [" while ", " where ", " which ", " and ", "; ", " — ", " - "]
            .into_iter()
            .filter_map(|marker| low.find(marker).filter(|idx| *idx > 24).map(|idx| (idx, marker)))
            .min_by_key(|(idx, _)| *idx);
        let Some((idx, marker)) = best else {
            break;
        };
        let head = rest[..idx].trim();
        if !head.is_empty() {
            parts.push(head.to_string());
        }
        rest = rest[idx + marker.len()..].trim().to_string();
    }
    if !rest.is_empty() {
        parts.push(rest);
    }
    parts
}

fn is_style_only(sentence: &str) -> bool {
    let low = sentence.trim().to_ascii_lowercase();
    if low.is_empty() {
        return true;
    }
    let style_words = [
        "minimalist",
        "premium",
        "studio-grade",
        "well-structured",
        "well structured",
        "hook-ready",
        "hook ready",
        "corrected",
        "clean design",
        "dark mode",
        "dark background",
        "white bg",
        "white background",
        "vector svg",
        "16:9",
        "1:1",
        "4:5",
    ];
    let has_style = style_words.iter().any(|w| low.contains(w));
    let has_content = low.split_whitespace().count() > 4
        && (low.contains("about")
            || low.contains("launch")
            || low.contains("cut")
            || low.contains("save")
            || low.contains("fast")
            || low.contains("memory")
            || low.contains("agent")
            || low.contains("bot")
            || low.contains("repo")
            || low.contains("v")
            || low.contains("vs"));
    has_style && !has_content
}

fn extract_repo(prompt: &str) -> Option<String> {
    for raw in prompt.split_whitespace() {
        let token = raw
            .trim_matches(|c: char| {
                !(c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
            })
            .trim_end_matches(['.', ',', ';', ':']);
        if token.starts_with("http") || token.starts_with('/') || token.ends_with('/') {
            continue;
        }
        let mut parts = token.split('/');
        let owner = parts.next().unwrap_or("");
        let repo = parts.next().unwrap_or("");
        if parts.next().is_some() || owner.is_empty() || repo.is_empty() {
            continue;
        }
        let valid = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                && s.chars().any(|c| c.is_ascii_alphanumeric())
        };
        if valid(owner) && valid(repo) {
            return Some(format!("{owner}/{repo}"));
        }
    }
    None
}

fn extract_prompt_content(
    prompt: &str,
    items: &[(String, String)],
    platform: Option<SocialPlatform>,
) -> PromptContent {
    let mut explicit_title: Option<String> = None;
    let mut explicit_subtitle: Option<String> = None;
    let mut bullets: Vec<String> = Vec::new();
    let mut candidates: Vec<String> = Vec::new();
    let repo = extract_repo(prompt);

    for raw_line in prompt.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let without_marker = trimmed
            .trim_start_matches(|c: char| matches!(c, '-' | '*' | '•' | '+') || c.is_whitespace());
        let is_bullet = without_marker.len() != trimmed.len();
        let mut body = without_marker.to_string();
        let mut keyed = false;
        for (prefix, target) in [
            ("title:", 0),
            ("headline:", 0),
            ("hook:", 0),
            ("tagline:", 0),
            ("subtitle:", 1),
            ("repo:", 2),
            ("repository:", 2),
        ] {
            if let Some(rest) = strip_prefix_ci(body.trim(), prefix) {
                let value = rest.trim().trim_matches(['"', '\'']).to_string();
                if !value.is_empty() {
                    match target {
                        0 => explicit_title = Some(value),
                        1 => explicit_subtitle = Some(value),
                        _ => {}
                    }
                }
                keyed = true;
                break;
            }
        }
        if keyed {
            continue;
        }
        body = strip_theme_prefix(&body);
        if body.trim().is_empty() || is_theme_label(&body) {
            continue;
        }
        let stripped = strip_directive_sentence(&body);
        if stripped.trim().is_empty() {
            continue;
        }
        if is_bullet {
            if !is_style_only(&stripped) {
                bullets.push(stripped.trim().to_string());
            }
            continue;
        }
        for sentence in split_sentences(&stripped) {
            let cleaned = sentence
                .trim()
                .trim_matches(|c: char| matches!(c, '-' | '—' | '–' | ':' | ' '))
                .to_string();
            if cleaned.is_empty() || is_style_only(&cleaned) {
                continue;
            }
            let mut keyed_sentence = false;
            for (prefix, target) in [
                ("title:", 0),
                ("headline:", 0),
                ("hook:", 0),
                ("tagline:", 1),
                ("subtitle:", 1),
                ("repo:", 2),
                ("repository:", 2),
            ] {
                if let Some(rest) = strip_prefix_ci(cleaned.trim(), prefix) {
                    let value = rest.trim().trim_matches(['"', '\'', '.']).to_string();
                    if !value.is_empty() {
                        match target {
                            0 if explicit_title.is_none() => explicit_title = Some(value),
                            1 if explicit_subtitle.is_none() => explicit_subtitle = Some(value),
                            _ => {}
                        }
                    }
                    keyed_sentence = true;
                    break;
                }
            }
            if keyed_sentence {
                continue;
            }
            if let Some(ref repo_name) = repo
                && normalize_ws(&cleaned)
                    .trim_end_matches('.')
                    .eq_ignore_ascii_case(repo_name)
            {
                continue;
            }
            // Keep numeric metric lines in stats rather than repeated prose.
            if items.iter().any(|(label, _)| {
                normalize_ws(label).eq_ignore_ascii_case(&normalize_ws(&cleaned))
            }) {
                continue;
            }
            for part in split_long_candidate(&cleaned) {
                candidates.push(part);
            }
        }
    }

    let mut points = bullets;
    let mut title = explicit_title.unwrap_or_default();
    let mut subtitle = explicit_subtitle;

    if platform == Some(SocialPlatform::GitHub)
        && let Some(ref repo_name) = repo
    {
        title = repo_name.clone();
    }

    if title.is_empty() {
        if let Some(first) = candidates.first() {
            title = first.clone();
            candidates.remove(0);
        } else if let Some((label, value)) = items.first() {
            title = truncate_chars(label, 80);
            if subtitle.is_none() {
                subtitle = Some(format!("{value}"));
            }
        } else {
            title = "Quel Studio".to_string();
        }
    }

    // Do not repeat the title in the subtitle/points.
    let title_norm = normalize_ws(&title).to_ascii_lowercase();
    candidates.retain(|c| normalize_ws(c).to_ascii_lowercase() != title_norm);
    // Drop prose sentences that only restate the stat items already shown in chips.
    if !items.is_empty() {
        candidates.retain(|candidate| {
            let low = candidate.to_ascii_lowercase();
            let contains_all_values = items
                .iter()
                .all(|(_, value)| low.contains(&normalize_ws(value).to_ascii_lowercase()));
            let has_assignment = low.contains('=') || low.contains(':');
            !(contains_all_values && has_assignment)
        });
    }
    if subtitle.is_none()
        && let Some(first) = candidates.first()
    {
        let candidate = first.clone();
        if !is_style_only(&candidate) && candidate.chars().count() <= 140 {
            subtitle = Some(candidate);
            candidates.remove(0);
        }
    }
    for candidate in candidates {
        let norm = normalize_ws(&candidate).to_ascii_lowercase();
        if norm.is_empty()
            || norm == title_norm
            || points
                .iter()
                .any(|p| normalize_ws(p).to_ascii_lowercase() == norm)
        {
            continue;
        }
        points.push(candidate);
        if points.len() >= 6 {
            break;
        }
    }
    for (label, value) in items {
        let label = label.trim();
        if !label.is_empty()
            && !points
                .iter()
                .any(|p| normalize_ws(p).eq_ignore_ascii_case(&normalize_ws(label)))
        {
            // Social templates render items as stat chips; only editorial keeps inline lines.
            if platform.is_none() {
                points.push(format!("{label}: {value}"));
            }
        }
    }

    PromptContent {
        title: truncate_chars(&title, 120),
        subtitle: subtitle.map(|s| truncate_chars(&s, 180)),
        points: points.into_iter().take(5).collect(),
        stats: items.to_vec(),
        repo,
    }
}

fn safe_margin(width: u32, height: u32) -> f32 {
    let min_dim = width.min(height) as f32;
    (min_dim * 0.08).clamp(64.0, 96.0)
}

fn format_footer(
    doc: &mut SvgDoc,
    theme: &SvgTheme,
    m: f32,
    w: f32,
    h: f32,
    small_size: f32,
    left: &str,
    right: &str,
) {
    let footer_y = h - m * 0.55;
    doc.text(
        m,
        footer_y,
        Anchor::Start,
        left,
        small_size,
        false,
        false,
        theme.muted,
        Some(small_size * 0.06),
    );
    doc.text(
        w - m,
        footer_y,
        Anchor::End,
        right,
        small_size,
        false,
        false,
        theme.muted,
        None,
    );
}

fn build_benchmark_card(
    prompt: &str,
    content: &PromptContent,
    title: &str,
    items: &[(String, String)],
    platform: Option<SocialPlatform>,
    theme: SvgTheme,
    width: u32,
    height: u32,
    compact: bool,
) -> CardBuild {
    let w = width as f32;
    let h = height as f32;
    let m = safe_margin(width, height);
    let mut doc = SvgDoc::new(width, height, theme.bg, m);
    let min_dim = w.min(h);
    let title_size = (min_dim * if compact { 0.050 } else { 0.058 }).clamp(34.0, 60.0);
    let body_size = (min_dim * 0.030).clamp(19.0, 29.0);
    let small_size = (min_dim * 0.020).clamp(13.0, 19.0);

    let top = m * 0.80;
    doc.rect(m, top, 64.0, 6.0, theme.accent, 3.0, None, None);
    let eyebrow = match platform {
        Some(p) => format!("BENCHMARK · {}", p.label()),
        None => "BENCHMARK · DATA CARD".to_string(),
    };
    doc.text(
        m,
        top + small_size * 2.2,
        Anchor::Start,
        &eyebrow,
        small_size,
        true,
        false,
        theme.muted,
        Some(small_size * 0.18),
    );

    let mut cur_y = top + small_size * 2.2 + title_size * 1.25;
    let max_title_w = w - 2.0 * m;
    let title_lines = if compact { 2 } else { 2 };
    let (title_end, _) = doc.wrapped(
        m,
        cur_y,
        Anchor::Start,
        title,
        max_title_w,
        title_size,
        true,
        false,
        theme.primary,
        title_size * 1.10,
        title_lines,
    );
    cur_y = title_end;

    if let Some(subtitle) = content.subtitle.as_deref()
        && !subtitle.trim().is_empty()
    {
        cur_y = title_end + title_size * 0.28 + body_size * 1.05;
        let (sub_end, _) = doc.wrapped(
            m,
            cur_y,
            Anchor::Start,
            subtitle,
            max_title_w,
            body_size,
            false,
            false,
            theme.muted,
            body_size * 1.25,
            1,
        );
        cur_y = sub_end;
    }

    let footer_y = h - m * 0.55;
    let mut log_scale = false;

    if items.len() == 1 {
        let (label, value) = &items[0];
        let value_size = (min_dim * if compact { 0.12 } else { 0.14 }).clamp(58.0, 132.0);
        let avail_top = cur_y + body_size * 1.2;
        let avail_bottom = footer_y - small_size * 2.2;
        let center = (avail_top + avail_bottom) / 2.0;
        let label_line_h = body_size * 1.20;
        let label_lines = wrap_text_width(label, max_title_w, body_size, true);
        let block_h = label_lines.len() as f32 * label_line_h + value_size * 1.05;
        let mut y = (center - block_h / 2.0 + body_size * 0.85).max(avail_top + body_size);
        for (idx, line) in label_lines.iter().enumerate() {
            if idx > 0 {
                y += label_line_h;
            }
            doc.text(
                m,
                y,
                Anchor::Start,
                line,
                body_size,
                true,
                false,
                theme.accent,
                None,
            );
        }
        let value_y = y + value_size * 0.92;
        doc.text(
            m,
            value_y,
            Anchor::Start,
            value,
            value_size,
            true,
            true,
            theme.primary,
            None,
        );
        doc.rect(
            m,
            value_y + value_size * 0.20,
            120.0,
            4.0,
            theme.accent,
            2.0,
            None,
            None,
        );
    } else {
        let min_idx = items
            .iter()
            .enumerate()
            .filter(|(_, (_, value))| parse_numeric_value(value) > 0.0)
            .min_by(|a, b| {
                parse_numeric_value(&a.1.1)
                    .partial_cmp(&parse_numeric_value(&b.1.1))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(idx, _)| idx);
        let max_idx = items
            .iter()
            .enumerate()
            .filter(|(_, (_, value))| parse_numeric_value(value) > 0.0)
            .max_by(|a, b| {
                parse_numeric_value(&a.1.1)
                    .partial_cmp(&parse_numeric_value(&b.1.1))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(idx, _)| idx);

        let mut chart_top = cur_y + body_size * 1.1;
        if !items.is_empty()
            && let (Some(min_i), Some(max_i)) = (min_idx, max_idx)
            && min_i != max_i
        {
            let (min_label, min_value) = &items[min_i];
            let (max_label, max_value) = &items[max_i];
            let min_num = parse_numeric_value(min_value);
            let max_num = parse_numeric_value(max_value);
            let hero_label_size = (min_dim * 0.024).clamp(16.0, 24.0);
            let hero_value_size = (min_dim * if compact { 0.075 } else { 0.088 }).clamp(38.0, 84.0);
            let gap = m * 0.55;
            let col_w = (w - 2.0 * m - gap) / 2.0;
            let hero_top = chart_top;
            let label_y = hero_top + hero_label_size * 1.3;
            let (left_label_end, _) = doc.wrapped(
                m,
                label_y,
                Anchor::Start,
                min_label,
                col_w,
                hero_label_size,
                true,
                false,
                theme.muted,
                hero_label_size * 1.18,
                1,
            );
            let right_x = m + col_w + gap;
            let (right_label_end, _) = doc.wrapped(
                right_x,
                label_y,
                Anchor::Start,
                max_label,
                col_w,
                hero_label_size,
                true,
                false,
                theme.muted,
                hero_label_size * 1.18,
                1,
            );
            let value_y = left_label_end.max(right_label_end) + hero_value_size * 0.95;
            doc.text(
                m,
                value_y,
                Anchor::Start,
                min_value,
                hero_value_size,
                true,
                true,
                theme.accent,
                None,
            );
            doc.text(
                right_x,
                value_y,
                Anchor::Start,
                max_value,
                hero_value_size,
                true,
                true,
                theme.primary,
                None,
            );
            let note_y = value_y + hero_value_size * 0.28 + hero_label_size * 1.25;
            if min_num > 0.0 && max_num > min_num {
                let ratio = max_num / min_num;
                doc.text(
                    m,
                    note_y,
                    Anchor::Start,
                    &format!("{ratio:.1}× smaller"),
                    hero_label_size * 1.1,
                    true,
                    false,
                    theme.accent,
                    None,
                );
            }
            if max_num > 0.0 && min_num > 0.0 && max_num / min_num >= 50.0 {
                doc.text(
                    right_x,
                    note_y,
                    Anchor::Start,
                    "Log scale",
                    hero_label_size,
                    false,
                    false,
                    theme.muted,
                    None,
                );
            }
            chart_top = note_y + hero_label_size * 0.42 + body_size * 0.9;
        }

        let n = items.len().max(1);
        let avail_top = chart_top;
        let avail_bottom = footer_y - small_size * 1.7;
        let avail_h = (avail_bottom - avail_top).max(20.0);
        let row_h = (avail_h / n as f32).max(18.0).min(if compact { 62.0 } else { 84.0 });
        let block_h = row_h * n as f32;
        let start_y = avail_top + ((avail_h - block_h) * 0.25).max(0.0);
        let font_size = (row_h * 0.40).clamp(14.0, 27.0);
        let bar_h = (row_h * 0.34).clamp(9.0, 24.0);
        let label_col_w = ((w - 2.0 * m) * 0.28).clamp(150.0, 360.0);
        let value_width = items
            .iter()
            .map(|(_, value)| measure_text(value, font_size, true))
            .fold(0.0_f32, f32::max)
            + small_size * 1.3;
        let track_x = m + label_col_w + small_size * 0.9;
        let value_x = w - m;
        let track_w = (value_x - value_width - small_size * 1.3 - track_x).max(80.0);
        let max_label_lines = if row_h >= font_size * 2.35 { 2 } else { 1 };

        let min_val = items
            .iter()
            .map(|(_, v)| parse_numeric_value(v))
            .filter(|v| *v > 0.0)
            .fold(f64::INFINITY, f64::min);
        let max_val = items
            .iter()
            .map(|(_, v)| parse_numeric_value(v))
            .fold(0.0_f64, f64::max)
            .max(0.0001);
        log_scale = min_val.is_finite() && min_val > 0.0 && max_val / min_val >= 50.0;

        for (idx, (label, value)) in items.iter().enumerate() {
            let row_top = start_y + idx as f32 * row_h;
            let track_y = row_top + (row_h - bar_h) / 2.0;
            let num = parse_numeric_value(value);
            let track_w_f64 = track_w as f64;
            let bar_w = if log_scale && num > 0.0 && min_val.is_finite() {
                let span = max_val.log10() - min_val.log10();
                if span > 0.0 {
                    (((num.log10() - min_val.log10()) / span) * track_w_f64)
                        .clamp(0.0, track_w_f64) as f32
                } else {
                    0.0
                }
            } else {
                ((num / max_val) * track_w_f64).clamp(0.0, track_w_f64) as f32
            };
            let bar_color = if Some(idx) == min_idx {
                theme.accent
            } else {
                theme.bar
            };
            let (lines, _) = fit_wrapped(label, label_col_w, font_size, true, max_label_lines);
            if lines.len() == 1 {
                let baseline = row_top + row_h * 0.5 + font_size * 0.34;
                doc.text(
                    m,
                    baseline,
                    Anchor::Start,
                    &lines[0],
                    font_size,
                    true,
                    false,
                    theme.primary,
                    None,
                );
            } else {
                let line_h = font_size * 1.12;
                let baseline = row_top + (row_h - line_h * (lines.len() as f32 - 1.0)) * 0.5
                    + font_size * 0.30;
                for (li, line) in lines.iter().enumerate() {
                    doc.text(
                        m,
                        baseline + li as f32 * line_h,
                        Anchor::Start,
                        line,
                        font_size,
                        true,
                        false,
                        theme.primary,
                        None,
                    );
                }
            }
            doc.rect(
                track_x,
                track_y,
                track_w,
                bar_h,
                theme.bars,
                bar_h / 2.0,
                Some(0.55),
                None,
            );
            if bar_w > 0.0 {
                doc.rect(
                    track_x,
                    track_y,
                    bar_w,
                    bar_h,
                    bar_color,
                    bar_h / 2.0,
                    None,
                    None,
                );
                doc.bar_box(track_x, track_y, bar_w, bar_h, value);
            }
            let value_baseline = row_top + row_h * 0.5 + font_size * 0.34;
            doc.text(
                value_x,
                value_baseline,
                Anchor::End,
                value,
                font_size,
                true,
                true,
                theme.primary,
                None,
            );
        }
    }

    let footer_left = if log_scale {
        format!("QUEL STUDIO · {} · LOG SCALE · EXACT VALUES", series_label(prompt, platform))
    } else {
        format!("QUEL STUDIO · {} · EXACT VALUES", series_label(prompt, platform))
    };
    format_footer(
        &mut doc,
        &theme,
        m,
        w,
        h,
        small_size,
        &footer_left,
        "resvg · $0 offline",
    );
    doc.finish()
}

fn series_label(prompt: &str, platform: Option<SocialPlatform>) -> String {
    if let Some(p) = platform {
        return p.label().to_string();
    }
    let low = prompt.to_ascii_lowercase();
    for unit in ["MiB", "MB", "GB", "ms", "PSS", "RSS", "latency", "memory"] {
        if low.contains(&unit.to_ascii_lowercase()) {
            return unit.to_ascii_uppercase();
        }
    }
    "BENCHMARK".to_string()
}

fn build_x_post_card(
    content: &PromptContent,
    platform: SocialPlatform,
    theme: SvgTheme,
    width: u32,
    height: u32,
    compact: bool,
) -> CardBuild {
    let w = width as f32;
    let h = height as f32;
    let m = safe_margin(width, height);
    let mut doc = SvgDoc::new(width, height, theme.bg, m);
    let min_dim = w.min(h);
    let title_size = (min_dim * if compact { 0.052 } else { 0.070 }).clamp(34.0, 72.0);
    let body_size = (min_dim * 0.030).clamp(19.0, 30.0);
    let small_size = (min_dim * 0.019).clamp(13.0, 18.0);
    let footer_y = h - m * 0.55;
    let center_title = content.points.is_empty() && content.subtitle.is_none();

    // Subtle corner accent panel; keeps the canvas lively without hurting text contrast.
    doc.rect(w - m * 2.6, m * 0.8, m * 1.8, 6.0, theme.accent, 3.0, None, None);
    doc.text(
        m,
        m * 0.8 + small_size * 2.2,
        Anchor::Start,
        &format!("{} · POST CARD", platform.label()),
        small_size,
        true,
        false,
        theme.muted,
        Some(small_size * 0.18),
    );

    let max_w = w - 2.0 * m;
    let mut y = m * 0.8 + small_size * 2.2 + title_size * 1.25;
    if center_title {
        y += (h * 0.07).min(90.0);
    }
    let (title_end, _) = doc.wrapped(
        m,
        y,
        Anchor::Start,
        &content.title,
        max_w,
        title_size,
        true,
        false,
        theme.primary,
        title_size * 1.08,
        3,
    );
    y = title_end;

    if let Some(subtitle) = content.subtitle.as_deref() {
        y = title_end + title_size * 0.28 + body_size * 1.05;
        let (sub_end, _) = doc.wrapped(
            m,
            y,
            Anchor::Start,
            subtitle,
            max_w,
            body_size,
            false,
            false,
            theme.muted,
            body_size * 1.25,
            2,
        );
        y = sub_end;
    }

    let mut points = content.points.clone();
    if points.is_empty() && content.stats.is_empty() {
        points.push(content.title.clone());
    }

    if !points.is_empty() {
        y += body_size * 1.15;
        let point_size = body_size;
        let line_h = point_size * 1.20;
        let row_gap = body_size * 0.62;
        let max_point_rows = 5;
        for (idx, point) in points.iter().take(max_point_rows).enumerate() {
            let (lines, _) = fit_wrapped(point, max_w - body_size * 1.4, point_size, false, 2);
            if y + point_size * 1.2 > footer_y - small_size * 2.2 {
                doc.truncated = true;
                break;
            }
            doc.text(
                m,
                y,
                Anchor::Start,
                &format!("0{}", idx + 1),
                small_size,
                true,
                true,
                theme.accent,
                None,
            );
            let mut line_y = y;
            for (li, line) in lines.iter().enumerate() {
                if li > 0 {
                    line_y += line_h;
                }
                doc.text(
                    m + body_size * 1.4,
                    line_y,
                    Anchor::Start,
                    line,
                    point_size,
                    false,
                    false,
                    theme.primary,
                    None,
                );
            }
            y = line_y + line_h + row_gap;
        }
    }

    if !content.stats.is_empty() {
        let stat_count = content.stats.len().min(3);
        let stat_gap = m * 0.35;
        let stat_w = (w - 2.0 * m - stat_gap * (stat_count as f32 - 1.0)) / stat_count as f32;
        let stat_h = body_size * 2.5;
        let content_bottom = footer_y - small_size * 2.2;
        let stat_y = if center_title {
            let avail_top = y + body_size * 1.6;
            (avail_top + (content_bottom - avail_top - stat_h).max(0.0) * 0.48).max(avail_top)
        } else {
            (y + body_size * 0.7).min(content_bottom - stat_h)
        };
        for (idx, (label, value)) in content.stats.iter().take(stat_count).enumerate() {
            let x = m + idx as f32 * (stat_w + stat_gap);
            doc.rect(
                x,
                stat_y,
                stat_w,
                stat_h,
                theme.bars,
                body_size * 0.35,
                Some(0.30),
                Some((theme.border, 1.0)),
            );
            doc.text(
                x + body_size * 0.55,
                stat_y + body_size * 1.15,
                Anchor::Start,
                value,
                body_size * 1.15,
                true,
                true,
                theme.accent,
                None,
            );
            let _ = doc.wrapped(
                x + body_size * 0.55,
                stat_y + body_size * 2.12,
                Anchor::Start,
                label,
                stat_w - body_size * 1.0,
                small_size,
                false,
                false,
                theme.muted,
                small_size * 1.15,
                1,
            );
        }
    }

    format_footer(
        &mut doc,
        &theme,
        m,
        w,
        h,
        small_size,
        &format!("QUEL STUDIO · {} · HOOK CARD", platform.label()),
        "resvg · $0 offline",
    );
    doc.finish()
}

fn build_linkedin_card(
    content: &PromptContent,
    platform: SocialPlatform,
    theme: SvgTheme,
    width: u32,
    height: u32,
    compact: bool,
) -> CardBuild {
    let w = width as f32;
    let h = height as f32;
    let m = safe_margin(width, height);
    let mut doc = SvgDoc::new(width, height, theme.bg, m);
    let min_dim = w.min(h);
    let title_size = (min_dim * if compact { 0.048 } else { 0.064 }).clamp(32.0, 68.0);
    let body_size = (min_dim * 0.030).clamp(19.0, 30.0);
    let small_size = (min_dim * 0.020).clamp(13.0, 19.0);
    let footer_y = h - m * 0.55;

    doc.rect(m, m * 0.8, 64.0, 6.0, theme.accent, 3.0, None, None);
    doc.text(
        m,
        m * 0.8 + small_size * 2.2,
        Anchor::Start,
        &format!("{} · INSIGHT", platform.label()),
        small_size,
        true,
        false,
        theme.muted,
        Some(small_size * 0.18),
    );
    let max_w = w - 2.0 * m;
    let mut y = m * 0.8 + small_size * 2.2 + title_size * 1.25;
    if content.points.is_empty() {
        y += ((h - 300.0).max(0.0) * 0.35).min(380.0);
    }
    let (title_end, _) = doc.wrapped(
        m,
        y,
        Anchor::Start,
        &content.title,
        max_w,
        title_size,
        true,
        false,
        theme.primary,
        title_size * 1.08,
        3,
    );
    y = title_end;

    if let Some(subtitle) = content.subtitle.as_deref() {
        y = title_end + title_size * 0.28 + body_size * 1.05;
        let (sub_end, _) = doc.wrapped(
            m,
            y,
            Anchor::Start,
            subtitle,
            max_w,
            body_size,
            false,
            false,
            theme.muted,
            body_size * 1.25,
            2,
        );
        y = sub_end;
    }

    if !content.stats.is_empty() {
        let stat_count = content.stats.len().min(3);
        let stat_gap = m * 0.30;
        let stat_w = (w - 2.0 * m - stat_gap * (stat_count as f32 - 1.0)) / stat_count as f32;
        y += body_size * 1.25;
        let stat_h = body_size * 2.5;
        for (idx, (label, value)) in content.stats.iter().take(stat_count).enumerate() {
            let x = m + idx as f32 * (stat_w + stat_gap);
            doc.rect(
                x,
                y,
                stat_w,
                stat_h,
                theme.bars,
                body_size * 0.35,
                Some(0.30),
                Some((theme.border, 1.0)),
            );
            doc.text(
                x + body_size * 0.55,
                y + body_size * 1.15,
                Anchor::Start,
                value,
                body_size * 1.05,
                true,
                true,
                theme.accent,
                None,
            );
            doc.wrapped(
                x + body_size * 0.55,
                y + body_size * 2.12,
                Anchor::Start,
                label,
                stat_w - body_size * 1.0,
                small_size,
                false,
                false,
                theme.muted,
                small_size * 1.10,
                1,
            );
        }
        y += stat_h;
    }

    let mut points = content.points.clone();
    if points.is_empty() && content.stats.is_empty() {
        points.push(content.title.clone());
    }
    if !points.is_empty() {
        y += body_size * 1.15;
        doc.rect(m, y, max_w, 2.0, theme.border, 0.0, Some(0.65), None);
        y += body_size * 1.35;
        let point_size = body_size;
        let line_h = point_size * 1.22;
        let row_gap = body_size * 0.55;
        let max_points = 5;
        for (idx, point) in points.iter().take(max_points).enumerate() {
            let circle_r = small_size * 0.78;
            let line_x = m + circle_r * 2.0 + small_size * 0.6;
            let (lines, _) = fit_wrapped(point, w - m - line_x, point_size, false, 2);
            if y + point_size * 1.15 > footer_y - small_size * 2.2 {
                doc.truncated = true;
                break;
            }
            doc.raw(&format!(
                r##"<circle cx="{:.1}" cy="{:.1}" r="{:.1}" fill="{}"/>"##,
                m + circle_r,
                y - point_size * 0.28,
                circle_r,
                theme.accent
            ));
            doc.text(
                m + circle_r,
                y - point_size * 0.28 + small_size * 0.28,
                Anchor::Middle,
                &format!("{}", idx + 1),
                small_size * 0.9,
                true,
                true,
                theme.bg,
                None,
            );
            let mut line_y = y;
            for (li, line) in lines.iter().enumerate() {
                if li > 0 {
                    line_y += line_h;
                }
                doc.text(
                    line_x,
                    line_y,
                    Anchor::Start,
                    line,
                    point_size,
                    false,
                    false,
                    theme.primary,
                    None,
                );
            }
            y = line_y + line_h + row_gap;
        }
    }

    format_footer(
        &mut doc,
        &theme,
        m,
        w,
        h,
        small_size,
        &format!("QUEL STUDIO · {} · SAVE · SHARE", platform.label()),
        "resvg · $0 offline",
    );
    doc.finish()
}

fn build_github_card(
    content: &PromptContent,
    theme: SvgTheme,
    width: u32,
    height: u32,
    compact: bool,
) -> CardBuild {
    let w = width as f32;
    let h = height as f32;
    let m = 64.0_f32;
    let mut doc = SvgDoc::new(width, height, theme.bg, m);
    let center_x = w / 2.0;
    // Keep critical text inside the centre 640x640 safe square used by square crops.
    let max_w = 640.0_f32;
    let title_size = if compact { 50.0 } else { 62.0 };
    let body_size = 24.0;
    let small_size = 15.0;
    let footer_y = h - 34.0;

    doc.rect(center_x - 32.0, 158.0, 64.0, 6.0, theme.accent, 3.0, None, None);
    doc.text(
        center_x,
        192.0,
        Anchor::Middle,
        "GITHUB · SOCIAL PREVIEW",
        small_size,
        true,
        false,
        theme.muted,
        Some(2.4),
    );

    let title = if let Some(repo) = content.repo.as_deref() {
        repo
    } else {
        content.title.as_str()
    };
    let mut y = 260.0;
    let (title_end, _) = doc.wrapped(
        center_x,
        y,
        Anchor::Middle,
        title,
        max_w,
        title_size,
        true,
        true,
        theme.primary,
        title_size * 1.08,
        if compact { 1 } else { 2 },
    );
    y = title_end;

    if let Some(subtitle) = content.subtitle.as_deref() {
        y = title_end + title_size * 0.28 + body_size * 1.05;
        let (sub_end, _) = doc.wrapped(
            center_x,
            y,
            Anchor::Middle,
            subtitle,
            max_w,
            body_size,
            false,
            false,
            theme.muted,
            body_size * 1.28,
            2,
        );
        y = sub_end;
    }

    let mut chip_items: Vec<(String, String)> = content.stats.clone();
    if chip_items.is_empty() {
        for point in content.points.iter().take(2) {
            let words: Vec<&str> = point.split_whitespace().collect();
            if words.len() <= 5 {
                chip_items.push((point.clone(), String::new()));
            }
        }
    }
    if !chip_items.is_empty() {
        let chip_count = chip_items.len().min(3);
        let chip_gap = 12.0;
        let chip_max_w = (max_w - chip_gap * (chip_count as f32 - 1.0)) / chip_count as f32;
        let text_width = chip_items
            .iter()
            .take(chip_count)
            .map(|(label, value)| {
                measure_text(if value.is_empty() { label } else { value }, small_size + 2.0, true)
            })
            .fold(0.0_f32, f32::max)
            + 32.0;
        let chip_w = text_width.min(chip_max_w);
        let total_w = chip_w * chip_count as f32 + chip_gap * (chip_count as f32 - 1.0);
        let start_x = center_x - total_w / 2.0;
        let chip_y = (footer_y - 58.0).max(y + 22.0);
        for (idx, (label, value)) in chip_items.iter().take(chip_count).enumerate() {
            let x = start_x + idx as f32 * (chip_w + chip_gap);
            doc.rect(
                x,
                chip_y,
                chip_w,
                30.0,
                theme.bars,
                15.0,
                Some(0.45),
                Some((theme.border, 1.0)),
            );
            let text = if value.is_empty() { label } else { value };
            let fitted = truncate_to_width(text, chip_w - 24.0, small_size + 1.0, true);
            doc.text(
                x + chip_w / 2.0,
                chip_y + 20.0,
                Anchor::Middle,
                &fitted,
                small_size + 1.0,
                true,
                false,
                theme.primary,
                None,
            );
        }
    }

    format_footer(
        &mut doc,
        &theme,
        m,
        w,
        h,
        small_size,
        "QUEL STUDIO · GITHUB SOCIAL PREVIEW · 1280×640",
        "solid background · under 1 MB",
    );
    doc.finish()
}

fn build_editorial_card(
    content: &PromptContent,
    theme: SvgTheme,
    width: u32,
    height: u32,
    compact: bool,
) -> CardBuild {
    let w = width as f32;
    let h = height as f32;
    let m = safe_margin(width, height);
    let mut doc = SvgDoc::new(width, height, theme.bg, m);
    let min_dim = w.min(h);
    let title_size = (min_dim * if compact { 0.048 } else { 0.064 }).clamp(32.0, 68.0);
    let body_size = (min_dim * 0.030).clamp(19.0, 30.0);
    let small_size = (min_dim * 0.020).clamp(13.0, 19.0);

    doc.rect(m, m * 0.8, 64.0, 6.0, theme.accent, 3.0, None, None);
    doc.text(
        m,
        m * 0.8 + small_size * 2.2,
        Anchor::Start,
        "QUEL STUDIO",
        small_size,
        true,
        false,
        theme.muted,
        Some(small_size * 0.18),
    );
    let max_w = w - 2.0 * m;
    let mut y = m * 0.8 + small_size * 2.2 + title_size * 1.25;
    let (title_end, _) = doc.wrapped(
        m,
        y,
        Anchor::Start,
        &content.title,
        max_w,
        title_size,
        true,
        false,
        theme.primary,
        title_size * 1.08,
        3,
    );
    y = title_end;

    if let Some(subtitle) = content.subtitle.as_deref() {
        y = title_end + title_size * 0.28 + body_size * 1.05;
        let (sub_end, _) = doc.wrapped(
            m,
            y,
            Anchor::Start,
            subtitle,
            max_w,
            body_size,
            false,
            false,
            theme.muted,
            body_size * 1.25,
            2,
        );
        y = sub_end;
    }

    let footer_y = h - m * 0.55;
    y += body_size * 1.2;
    doc.rect(m, y, max_w, 2.0, theme.border, 0.0, Some(0.65), None);
    y += body_size * 1.3;

    let mut points = content.points.clone();
    if points.is_empty() {
        points.push(content.title.clone());
    }
    let point_size = body_size;
    let line_h = point_size * 1.23;
    let gap = body_size * 0.55;
    let max_points = 5;
    for (idx, point) in points.iter().take(max_points).enumerate() {
        let (lines, _) = fit_wrapped(point, max_w - body_size * 1.2, point_size, false, 2);
        if y + point_size * 1.2 > footer_y - small_size * 2.2 {
            doc.truncated = true;
            break;
        }
        doc.text(
            m,
            y,
            Anchor::Start,
            "•",
            point_size,
            true,
            false,
            theme.accent,
            None,
        );
        let mut line_y = y;
        for (li, line) in lines.iter().enumerate() {
            if li > 0 {
                line_y += line_h;
            }
            doc.text(
                m + body_size * 1.2,
                line_y,
                Anchor::Start,
                line,
                point_size,
                idx == 0,
                false,
                if idx == 0 { theme.primary } else { theme.muted },
                None,
            );
        }
        y = line_y + line_h + gap;
    }

    format_footer(
        &mut doc,
        &theme,
        m,
        w,
        h,
        small_size,
        "QUEL STUDIO · EDITORIAL CARD · EXACT TEXT",
        "resvg · $0 offline",
    );
    doc.finish()
}

fn review_card(
    build: &CardBuild,
    content: &PromptContent,
    items: &[(String, String)],
    template: CardTemplate,
    title: &str,
    attempts: u32,
) -> StudioReview {
    let template_name = template.label().to_string();
    let mut required: Vec<String> = Vec::new();
    let mut push_req = |value: &str| {
        let norm = normalize_ws(value);
        if !norm.is_empty() && !required.iter().any(|r| r == &norm) {
            required.push(norm);
        }
    };

    match template {
        CardTemplate::Benchmark => {
            push_req(title);
            for (label, value) in items {
                push_req(label);
                push_req(value);
            }
        }
        CardTemplate::GitHubSocial => {
            push_req(content.repo.as_deref().unwrap_or(&content.title));
            if let Some(s) = &content.subtitle {
                push_req(s);
            }
            for p in content.points.iter().take(2) {
                push_req(p);
            }
            for (label, value) in content.stats.iter().take(3) {
                push_req(if value.is_empty() { label } else { value });
            }
        }
        _ => {
            push_req(&content.title);
            if let Some(s) = &content.subtitle {
                push_req(s);
            }
            for p in content.points.iter().take(if matches!(template, CardTemplate::XPost) { 5 } else { 5 }) {
                push_req(p);
            }
            for (label, value) in content.stats.iter().take(3) {
                push_req(label);
                push_req(value);
            }
        }
    }

    let combined = normalize_ws(&build.rendered.join(" "));
    let mut missing = Vec::new();
    let mut matched = 0usize;
    for req in &required {
        if combined.contains(req) {
            matched += 1;
        } else {
            missing.push(req.clone());
        }
    }
    let coverage = if required.is_empty() {
        100u8
    } else {
        ((matched * 100) / required.len()) as u8
    };

    let mut warnings = Vec::new();
    let tol = 8.0_f32;
    let min_x = build.safe_margin * 0.72 - tol;
    let min_y = build.safe_margin * 0.55 - tol;
    let max_x = build.width as f32 - build.safe_margin * 0.72 + tol;
    let max_y = build.height as f32 - build.safe_margin * 0.45 + tol;
    let mut out_of_bounds = 0usize;
    for b in &build.boxes {
        if b.x1 < min_x || b.y1 < min_y || b.x2 > max_x || b.y2 > max_y {
            out_of_bounds += 1;
            if warnings.len() < 4 {
                warnings.push(format!("out of safe bounds: {}", truncate_chars(&b.label, 36)));
            }
        }
    }

    let mut overlaps = 0usize;
    for i in 0..build.boxes.len() {
        for j in (i + 1)..build.boxes.len() {
            let a = &build.boxes[i];
            let b = &build.boxes[j];
            if a.kind != BoxKind::Text && b.kind != BoxKind::Text {
                continue;
            }
            let ix = (a.x2.min(b.x2) - a.x1.max(b.x1)).max(0.0);
            let iy = (a.y2.min(b.y2) - a.y1.max(b.y1)).max(0.0);
            if ix * iy > 40.0 {
                overlaps += 1;
                if warnings.len() < 8 {
                    warnings.push(format!(
                        "overlap: {} <-> {}",
                        truncate_chars(&a.label, 24),
                        truncate_chars(&b.label, 24)
                    ));
                }
            }
        }
    }

    if build.truncated {
        warnings.push("some text was truncated to fit the canvas".to_string());
    }
    if !missing.is_empty() {
        warnings.push(format!(
            "missing prompt content: {}",
            missing
                .iter()
                .take(3)
                .map(|m| truncate_chars(m, 32))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    let mut checks = Vec::new();
    checks.push(format!(
        "layout bounds: {}",
        if out_of_bounds == 0 { "ok" } else { "failed" }
    ));
    checks.push(format!(
        "text overlap: {}",
        if overlaps == 0 { "ok" } else { "failed" }
    ));
    checks.push(format!(
        "text fit: {}",
        if build.truncated { "failed" } else { "ok" }
    ));
    checks.push(format!("prompt coverage: {coverage}%"));

    let passed =
        missing.is_empty() && !build.truncated && out_of_bounds == 0 && overlaps == 0;
    StudioReview {
        template: template_name,
        width: build.width,
        height: build.height,
        passed,
        attempts,
        prompt_coverage: coverage,
        checks,
        warnings,
    }
}

fn build_template(
    prompt: &str,
    template: CardTemplate,
    platform: Option<SocialPlatform>,
    content: &PromptContent,
    title: &str,
    items: &[(String, String)],
    theme: SvgTheme,
    width: u32,
    height: u32,
    compact: bool,
) -> CardBuild {
    match template {
        CardTemplate::Benchmark => build_benchmark_card(
            prompt, content, title, items, platform, theme, width, height, compact,
        ),
        CardTemplate::XPost => build_x_post_card(
            content,
            platform.unwrap_or(SocialPlatform::X),
            theme,
            width,
            height,
            compact,
        ),
        CardTemplate::LinkedInPost => build_linkedin_card(
            content,
            platform.unwrap_or(SocialPlatform::LinkedIn),
            theme,
            width,
            height,
            compact,
        ),
        CardTemplate::GitHubSocial => build_github_card(content, theme, width, height, compact),
        CardTemplate::Editorial => build_editorial_card(content, theme, width, height, compact),
    }
}

fn review_caption(review: &StudioReview) -> String {
    let state = if review.passed { "passed" } else { "needs attention" };
    let mut line = format!(
        "Review: {state} · template `{}` · {}×{} px · prompt coverage {}% · attempts {}",
        review.template, review.width, review.height, review.prompt_coverage, review.attempts
    );
    if !review.warnings.is_empty() {
        line.push_str(&format!(" · notes: {}", review.warnings.join("; ")));
    }
    line
}

/// Generate a local vector image using an optional aspect ratio hint.
pub fn generate_local_brand_svg_image_with_aspect(
    prompt: &str,
    out_dir: &Path,
    aspect_ratio: Option<&str>,
) -> Result<NanoBananaResult> {
    if let Some(raw_svg) = extract_raw_svg_block(prompt) {
        let mut result = render_svg_string_to_png(&raw_svg, out_dir, "local-svg")?;
        result.review = Some(StudioReview {
            template: "raw_svg".to_string(),
            width: 0,
            height: 0,
            passed: true,
            attempts: 1,
            prompt_coverage: 100,
            checks: vec!["raw SVG provided by prompt".to_string()],
            warnings: Vec::new(),
        });
        return Ok(result);
    }

    let theme = detect_theme(prompt);
    let items = extract_numeric_items(prompt);
    let (template, platform, (width, height)) = detect_template(prompt, aspect_ratio, &items);
    let content = extract_prompt_content(prompt, &items, platform);
    let title = match template {
        CardTemplate::Benchmark => derive_title(prompt, &items),
        CardTemplate::GitHubSocial => content
            .repo
            .clone()
            .unwrap_or_else(|| content.title.clone()),
        _ => content.title.clone(),
    };

    let mut last: Option<(CardBuild, StudioReview)> = None;
    for (attempt_idx, compact) in [false, true].into_iter().enumerate() {
        let build = build_template(
            prompt, template, platform, &content, &title, &items, theme, width, height, compact,
        );
        let review = review_card(
            &build,
            &content,
            &items,
            template,
            &title,
            (attempt_idx + 1) as u32,
        );
        let passed = review.passed;
        last = Some((build, review));
        if passed {
            break;
        }
    }
    let Some((build, review)) = last else {
        anyhow::bail!("SVG layout produced no candidate frames");
    };
    let mut result = render_svg_string_to_png(&build.svg, out_dir, &title)?;
    let svg_path = result.path.with_extension("svg");
    result.caption = Some(format!(
        "Template: `{}` · {}×{} px · {}\nRendered locally with resvg ($0 offline). SVG source: `{}`",
        review.template,
        review.width,
        review.height,
        review_caption(&review),
        svg_path.display()
    ));
    result.review = Some(review);
    Ok(result)
}

/// Render raw SVG content or generate a clean, platform-aware vector card from a text prompt.
pub fn generate_local_brand_svg_image(prompt: &str, out_dir: &Path) -> Result<NanoBananaResult> {
    generate_local_brand_svg_image_with_aspect(prompt, out_dir, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("quel-svg-{label}-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn raw_svg_renders_valid_png_and_saves_svg_pair() {
        let tmp = temp_dir("raw");
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 450"><rect width="800" height="450" fill="#FFFFFF"/><text x="48" y="120" font-family="DejaVu Sans, sans-serif" font-size="42" fill="#111827">Quel SVG</text></svg>"##;
        let result = render_svg_string_to_png(svg, &tmp, "raw-test").expect("SVG should render");
        assert!(result.path.exists());
        assert_eq!(
            result.path.extension().and_then(|e| e.to_str()),
            Some("png")
        );
        let png = std::fs::read(&result.path).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let svg_path = result.path.with_extension("svg");
        assert!(svg_path.exists());
        assert_eq!(std::fs::read_to_string(&svg_path).unwrap(), svg);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn white_bg_benchmark_card_preserves_all_exact_numbers_and_png() {
        let tmp = temp_dir("bench");
        let prompt = "white bg: Rust daemon = 0.47 MB, Python = 10.89 MB, Node = 47.48 MB, Chromium = 261.89 MB";
        let result =
            generate_local_brand_svg_image(prompt, &tmp).expect("benchmark card should render");
        let svg = std::fs::read_to_string(result.path.with_extension("svg")).unwrap();
        assert!(svg.contains("#FFFFFF"));
        for exact in ["0.47 MB", "10.89 MB", "47.48 MB", "261.89 MB"] {
            assert!(
                svg.contains(exact),
                "SVG missing exact value {exact}: {svg}"
            );
        }
        let png = std::fs::read(&result.path).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let review = result.review.expect("review present");
        assert!(review.passed, "review should pass: {review:?}");
        assert_eq!(review.prompt_coverage, 100);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn light_word_in_lightweight_does_not_flip_theme() {
        let theme = detect_theme("lightweight dark benchmark");
        assert_eq!(theme.bg, "#0B0F17");
    }

    #[test]
    fn thousands_separator_is_not_split_into_two_items() {
        let items = extract_numeric_items("OpenBot = 1,950 MiB, Quel = 0.47 MB");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].1, "1,950 MiB");
        assert_eq!(items[1].1, "0.47 MB");
    }

    #[test]
    fn platform_templates_choose_recommended_canvas_and_pass_review() {
        for (prompt, expected_template, expected_size) in [
            (
                "Create a GitHub template for Prof-bilal/quel. Hook: 10 agents, 42 MiB idle.",
                "github_social_preview",
                (1280, 640),
            ),
            (
                "Create an X post card: Quel runs 50 agents on an 8 GB laptop. 0.00 MiB idle, 2.77 MiB with sandbox.",
                "x_post_card",
                (1600, 900),
            ),
            (
                "Create a LinkedIn post: Quel 50 agents in 60 MiB. Warden blocks unsafe actions.",
                "linkedin_post_card",
                (1080, 1350),
            ),
        ] {
            let tmp = temp_dir("template");
            let result =
                generate_local_brand_svg_image(prompt, &tmp).expect("template should render");
            let review = result.review.expect("review present");
            assert_eq!(review.template, expected_template, "{review:?}");
            assert_eq!((review.width, review.height), expected_size, "{review:?}");
            assert!(review.passed, "{prompt} -> {review:?}");
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }

    #[test]
    fn diagram_prompt_with_numbers_does_not_become_a_fake_benchmark() {
        let prompt = "Cutaway technical illustration of 10 bot actors inside one pooled chamber with 2 sandbox walls.";
        let items = extract_numeric_items(prompt);
        let (template, _, _) = detect_template(prompt, None, &items);
        assert_eq!(template, CardTemplate::Editorial);
    }
}
