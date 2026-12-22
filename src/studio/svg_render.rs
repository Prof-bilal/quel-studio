use crate::studio::gemini_image::NanoBananaResult;
use anyhow::{Context, Result, bail};
use std::path::Path;
use std::sync::{Arc, OnceLock};

static SYSTEM_FONTS: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();

fn system_font_db() -> Arc<resvg::usvg::fontdb::Database> {
    SYSTEM_FONTS
        .get_or_init(|| {
            let mut db = resvg::usvg::fontdb::Database::new();
            db.load_system_fonts();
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
    render_svg_string_to_png_scaled(svg_xml, out_dir, slug, 2.0)
}

/// Rasterize an SVG string at its native pixel size, so a 640x360 SVG becomes a 640x360 PNG.
pub fn render_svg_string_to_png_exact(
    svg_xml: &str,
    out_dir: &Path,
    slug: &str,
) -> Result<NanoBananaResult> {
    render_svg_string_to_png_scaled(svg_xml, out_dir, slug, 1.0)
}

fn render_svg_string_to_png_scaled(
    svg_xml: &str,
    out_dir: &Path,
    slug: &str,
    requested_scale: f32,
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
    let scale = requested_scale.min(max_scale).max(0.0001);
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

    let scale_note = if requested_scale <= 1.0 {
        "native size"
    } else {
        "2× crisp vector raster"
    };
    Ok(NanoBananaResult {
        path: png_path,
        model: "local/resvg-svg ($0 offline)".into(),
        caption: Some(format!(
            "Rendered locally with resvg at {out_w}×{out_h} px ({scale_note}, $0 offline). SVG source: `{}`",
            svg_path.display()
        )),
        bytes_written: png_bytes.len(),
    })
}

#[derive(Debug, Clone, Copy)]
struct SvgTheme {
    bg: &'static str,
    primary: &'static str,
    muted: &'static str,
    accent: &'static str,
    bars: &'static str,
}

fn detect_theme(prompt: &str) -> SvgTheme {
    let low = prompt.to_ascii_lowercase();
    if low.contains("white bg") || low.contains("white background") || low.contains("light") {
        SvgTheme {
            bg: "#FFFFFF",
            primary: "#111827",
            muted: "#6B7280",
            accent: "#0F766E",
            bars: "#CBD5E1",
        }
    } else {
        SvgTheme {
            bg: "#0B0F17",
            primary: "#F8FAFC",
            muted: "#94A3B8",
            accent: "#14B8A6",
            bars: "#1E293B",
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
        let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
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
        "light",
        "dark background",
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
                        c.is_whitespace() || matches!(c, ':' | '-' | '=' | '—' | '–')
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
            c.is_whitespace() || matches!(c, '-' | '*' | '+' | '•' | '–' | '—' | ':' | '=')
        })
        .trim();
    if let Some((_, after)) = label.rsplit_once(':') {
        label = after.trim();
    }
    let label = strip_theme_prefix(label);
    truncate_chars(&label, 46)
}

fn is_theme_label(label: &str) -> bool {
    matches!(
        label.trim().to_ascii_lowercase().as_str(),
        "white bg"
            | "white background"
            | "light"
            | "light background"
            | "dark"
            | "dark bg"
            | "dark background"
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
            if !label.is_empty() {
                return Some((label, value));
            }
        }
    }

    if let Some((left, right)) = seg.split_once(':') {
        let label = clean_label(left);
        let low = label.to_ascii_lowercase();
        if !label.is_empty() && !is_theme_label(&low) && !label.chars().all(|c| c.is_ascii_digit())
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
        if !label.is_empty() && !label.chars().all(|c| c.is_ascii_digit()) {
            return Some((label, seg[start..end].trim().to_string()));
        }
    }
    None
}

fn extract_numeric_items(prompt: &str) -> Vec<(String, String)> {
    let mut items: Vec<(String, String)> = Vec::new();
    for raw_segment in prompt.split(['\n', ',', ';', '•', '|']) {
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
    let first_line = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(prompt)
        .trim();
    if let Some((before, _)) = first_line.split_once(':') {
        let before = before.trim();
        let low = before.to_ascii_lowercase();
        if !before.is_empty()
            && !is_theme_label(&low)
            && !before.contains('=')
            && !before.chars().all(|c| c.is_ascii_digit())
        {
            return truncate_chars(before, 64);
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

fn wrap_words(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.is_empty() {
            current.push_str(word);
        } else if current.chars().count() + 1 + word.chars().count() <= max_chars {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(std::mem::take(&mut current));
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn build_benchmark_card(title: &str, items: &[(String, String)], theme: &SvgTheme) -> String {
    let mut svg = String::new();
    svg.push_str(r##"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="900" viewBox="0 0 1600 900">"##);
    svg.push_str(&format!(
        r##"<rect width="1600" height="900" fill="{}"/>"##,
        theme.bg
    ));
    svg.push_str(&format!(
        r##"<rect x="96" y="64" width="64" height="6" rx="3" fill="{}"/>"##,
        theme.accent
    ));
    svg.push_str(&format!(
        r##"<text x="96" y="116" font-family="Inter, DejaVu Sans, sans-serif" font-size="20" font-weight="700" letter-spacing="3" fill="{}">BENCHMARK</text>"##,
        theme.muted
    ));
    svg.push_str(&format!(
        r##"<text x="96" y="184" font-family="Inter, DejaVu Sans, sans-serif" font-size="56" font-weight="800" fill="{}">{}</text>"##,
        theme.primary,
        xml_escape(title)
    ));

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

    if items.len() >= 2
        && let (Some(min_i), Some(max_i)) = (min_idx, max_idx)
        && min_i != max_i
    {
        let (min_label, min_value) = &items[min_i];
        let (max_label, max_value) = &items[max_i];
        let min_num = parse_numeric_value(min_value);
        let max_num = parse_numeric_value(max_value);
        svg.push_str(&format!(
            r##"<text x="96" y="286" font-family="Inter, DejaVu Sans, sans-serif" font-size="24" font-weight="600" fill="{}">{}</text>"##,
            theme.muted,
            xml_escape(&truncate_chars(min_label, 28))
        ));
        svg.push_str(&format!(
            r##"<text x="96" y="392" font-family="DejaVu Sans Mono, monospace" font-size="88" font-weight="800" fill="{}">{}</text>"##,
            theme.accent,
            xml_escape(min_value)
        ));
        svg.push_str(&format!(
            r##"<text x="640" y="356" font-family="Inter, DejaVu Sans, sans-serif" font-size="30" font-weight="600" fill="{}">vs</text>"##,
            theme.muted
        ));
        svg.push_str(&format!(
            r##"<text x="760" y="286" font-family="Inter, DejaVu Sans, sans-serif" font-size="24" font-weight="600" fill="{}">{}</text>"##,
            theme.muted,
            xml_escape(&truncate_chars(max_label, 28))
        ));
        svg.push_str(&format!(
            r##"<text x="760" y="392" font-family="DejaVu Sans Mono, monospace" font-size="72" font-weight="700" fill="{}">{}</text>"##,
            theme.primary,
            xml_escape(max_value)
        ));
        if min_num > 0.0 && max_num > min_num {
            let ratio = max_num / min_num;
            svg.push_str(&format!(
                r##"<text x="1504" y="392" text-anchor="end" font-family="Inter, DejaVu Sans, sans-serif" font-size="34" font-weight="700" fill="{}">{ratio:.1}× smaller</text>"##,
                theme.accent
            ));
        }
    }

    let max_value = items
        .iter()
        .map(|(_, value)| parse_numeric_value(value))
        .fold(0.0_f64, f64::max)
        .max(0.0001);
    let n = items.len().max(1);
    let row_h = ((880.0 - 520.0) / n as f64).clamp(40.0, 78.0);
    let bar_h = if row_h >= 64.0 { 28.0 } else { 20.0 };
    let font_size = if row_h >= 64.0 { 28.0 } else { 22.0 };
    for (idx, (label, value)) in items.iter().enumerate() {
        let row_top = 520.0 + idx as f64 * row_h;
        let baseline = row_top + row_h * 0.62;
        let track_y = row_top + (row_h - bar_h) / 2.0;
        let num = parse_numeric_value(value);
        let bar_w = if max_value > 0.0 {
            ((num / max_value) * 840.0).max(if num > 0.0 { 18.0 } else { 0.0 })
        } else {
            0.0
        };
        let bar_color = if Some(idx) == min_idx {
            theme.accent
        } else {
            theme.bars
        };
        svg.push_str(&format!(
            r##"<text x="96" y="{baseline:.1}" font-family="Inter, DejaVu Sans, sans-serif" font-size="{font_size:.0}" font-weight="600" fill="{}">{}</text>"##,
            theme.primary,
            xml_escape(&truncate_chars(label, 36))
        ));
        svg.push_str(&format!(
            r##"<rect x="430" y="{track_y:.1}" width="840" height="{bar_h:.0}" rx="{rx:.0}" fill="{}" fill-opacity="0.28"/>"##,
            theme.bars,
            rx = bar_h / 2.0,
        ));
        svg.push_str(&format!(
            r##"<rect x="430" y="{track_y:.1}" width="{bar_w:.1}" height="{bar_h:.0}" rx="{rx:.0}" fill="{bar_color}"/>"##,
            rx = bar_h / 2.0,
        ));
        svg.push_str(&format!(
            r##"<text x="1504" y="{baseline:.1}" text-anchor="end" font-family="DejaVu Sans Mono, monospace" font-size="{font_size:.0}" font-weight="700" fill="{}">{}</text>"##,
            theme.primary,
            xml_escape(value)
        ));
    }

    svg.push_str(&format!(
        r##"<text x="96" y="858" font-family="Inter, DejaVu Sans, sans-serif" font-size="16" fill="{}">Rendered locally with resvg · exact vector SVG · $0 offline</text>"##,
        theme.muted
    ));
    svg.push_str("</svg>");
    svg
}

fn build_editorial_card(prompt: &str, title: &str, theme: &SvgTheme) -> String {
    let mut svg = String::new();
    svg.push_str(r##"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="900" viewBox="0 0 1600 900">"##);
    svg.push_str(&format!(
        r##"<rect width="1600" height="900" fill="{}"/>"##,
        theme.bg
    ));
    svg.push_str(&format!(
        r##"<rect x="96" y="64" width="64" height="6" rx="3" fill="{}"/>"##,
        theme.accent
    ));
    svg.push_str(&format!(
        r##"<text x="96" y="116" font-family="Inter, DejaVu Sans, sans-serif" font-size="20" font-weight="700" letter-spacing="3" fill="{}">QUEL STUDIO</text>"##,
        theme.muted
    ));

    let title_lines = wrap_words(title, 28);
    for (idx, line) in title_lines.iter().take(2).enumerate() {
        svg.push_str(&format!(
            r##"<text x="96" y="{}" font-family="Inter, DejaVu Sans, sans-serif" font-size="68" font-weight="800" fill="{}">{}</text>"##,
            210 + idx * 82,
            theme.primary,
            xml_escape(line)
        ));
    }

    let body_start = 450;
    let body_text = prompt
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.eq_ignore_ascii_case(title))
        .collect::<Vec<_>>()
        .join(" ");
    let body_text = body_text.trim();
    let points = if body_text.is_empty() {
        wrap_words(prompt, 72)
    } else {
        wrap_words(body_text, 72)
    };
    svg.push_str(&format!(
        r##"<rect x="96" y="{body_start}" width="1408" height="2" fill="{}" fill-opacity="0.35"/>"##,
        theme.bars
    ));
    for (idx, line) in points.iter().take(5).enumerate() {
        svg.push_str(&format!(
            r##"<text x="96" y="{}" font-family="Inter, DejaVu Sans, sans-serif" font-size="28" fill="{}">{}</text>"##,
            body_start + 58 + idx * 48,
            if idx == 0 { theme.primary } else { theme.muted },
            xml_escape(line)
        ));
    }
    svg.push_str(&format!(
        r##"<text x="96" y="858" font-family="Inter, DejaVu Sans, sans-serif" font-size="16" fill="{}">Rendered locally with resvg · exact vector SVG · $0 offline</text>"##,
        theme.muted
    ));
    svg.push_str("</svg>");
    svg
}

/// Render raw SVG content or generate a clean 16:9 benchmark/editorial card from a text prompt.
pub fn generate_local_brand_svg_image(prompt: &str, out_dir: &Path) -> Result<NanoBananaResult> {
    if let Some(raw_svg) = extract_raw_svg_block(prompt) {
        return render_svg_string_to_png(&raw_svg, out_dir, "local-svg");
    }

    let theme = detect_theme(prompt);
    let items = extract_numeric_items(prompt);
    let title = derive_title(prompt, &items);
    let svg = if items.is_empty() {
        build_editorial_card(prompt, &title, &theme)
    } else {
        build_benchmark_card(&title, &items, &theme)
    };
    render_svg_string_to_png(&svg, out_dir, &title)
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
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
