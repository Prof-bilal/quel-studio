//! LLM Video Director Planner for all 3 modes (`marketing`, `technical`, `presenter`).
//!
//! Replaces the old mechanical sentence-splitter so raw user prompt instructions,
//! resolution specs (`1080p`, `30fps`), or driver names (`TerminalDriver`) never
//! leak into spoken narration or captions.

use crate::studio::capture::{
    AbortFlag, CaptureApproval, CapturePlan, CaptureStep, CaptureTargetType, ShotEntry,
    driver_for,
};
use crate::video::product_context::ProductContext;
use crate::video::storyboard::{Storyboard, VideoMode, check_meta_prompt_narration};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct DirectorLlmConfig {
    pub endpoint: String,
    pub api_key: Option<String>,
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RawCaptureItem {
    #[serde(default)]
    pub id: String,
    #[serde(default = "default_capture_type")]
    pub target_type: String,
    #[serde(default)]
    pub app_command: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub window: Option<String>,
    #[serde(default)]
    pub steps: Vec<CaptureStep>,
    #[serde(default)]
    pub min_duration_s: Option<f64>,
}

fn default_capture_type() -> String {
    "terminal".to_string()
}

#[derive(Debug, Clone)]
pub struct VideoDirectorPlan {
    pub capture_plan: Vec<CapturePlan>,
    pub storyboard: Storyboard,
}

pub fn build_director_system_prompt(mode: VideoMode) -> String {
    let bp_id = crate::video::modes::blueprint_id_for_mode(mode);
    match crate::video::modes::load_blueprint(bp_id, None) {
        Ok(bp) => build_director_system_prompt_for_blueprint(&bp),
        Err(_) => build_director_system_prompt_for_blueprint_json(bp_id, ""),
    }
}

/// Director system prompt driven by any of the 8 built-in `ModeBlueprint`s.
pub fn build_director_system_prompt_for_blueprint(bp: &crate::video::modes::ModeBlueprint) -> String {
    let bp_json = serde_json::to_string_pretty(bp).unwrap_or_default();
    build_director_system_prompt_for_blueprint_json(&bp.id, &bp_json)
}

fn build_director_system_prompt_for_blueprint_json(bp_id: &str, bp_json: &str) -> String {
    let mode_visuals = match bp_id {
        "technical" => {
            "Use distinct visual_type values: title_hook, captured_video_zoom, boundary_matrix (with boundary_rows), yaml_code_card (with code_snippet + steps), scorecard_5row (with boundary_rows)."
        }
        "youtube-explainer" => {
            "Use distinct visual_type values: title_hook, presenter_with_side_callouts (with callout_pills), compare_split_card (with compare_left + compare_right), step_flow_diagram (with steps), spotlight_card_row (with cards)."
        }
        _ => {
            "Use distinct visual_type values: title_hook, sprawl_collapse_diagram, captured_video_zoom, live_tui_mockup, metric_chart, kinetic_cta."
        }
    };
    let capture_rule = match bp_id {
        "x-launch" | "reels-short" | "landing-loop" => {
            "\n6. Showcase capture rule: `capture_plan` MUST showcase the ACTUAL running product (real TUI/app launch, interactive workflow, approval/diff UI, or web UI). FORBID boring repository plumbing commands like `fd`, `ls`, `rg`, `grep`, `find`, `cargo metadata`, or `cat` as showcase shots. Reserve `cargo test` and CLI diagnostics strictly for `technical` mode."
        }
        "technical" => {
            "\n6. Capture rule: real CLI diagnostics, `cargo test` summaries, or live terminal/web workflows are encouraged for `technical` mode."
        }
        _ => "",
    };
    let stock_note = if crate::video::stock_media::stock_media_allowed_for_mode(bp_id) {
        "\n5. Stock media (CC0/PD only via Openverse, Wikimedia Commons, or Pixabay when configured) is permitted for this mode; keep license metadata intact for `credits.json`."
    } else {
        "\n5. Do NOT use external stock imagery for this mode; keep all visuals 100% product-grounded."
    };
    format!(
        "You are Quel's Video Director Planner. Output ONLY a single JSON object with keys `capture_plan` (array of concrete CLI/web/desktop captures to run BEFORE rendering) and `storyboard` (strictly following the ModeBlueprint below).\n\
         Rules:\n\
         1. Spoken `voiceover` and `caption` must be natural human narration ONLY. NEVER copy raw prompt instructions, resolution specs (1080p, 30fps), or internal driver names (TerminalDriver, WebDriver, Playwright DOM QA, PRODUCT GROUNDING, SCENE-BY-SCENE).\n\
         2. Every non-end-card scene must use a distinct `visual_type` and non-repeating consecutive `layout` with real structured payload data. NEVER invent names like `single_metric` or `kinetic_endcard`, and NEVER wrap scene fields inside a nested `payload` object.\n\
         3. {mode_visuals}\n\
            Exact allowed `visual_type` values: captured_video_zoom, captured_ui_zoom, live_tui_mockup, product_diagram, metric_chart, editorial_art, sprawl_collapse_diagram, boundary_matrix, yaml_code_card, scorecard_5row, presenter_with_side_callouts, compare_split_card, step_flow_diagram, spotlight_card_row.\n\
            Exact allowed `layout` values: title_hook, kinetic_headline_caption, tilted_stage_pan, spotlight_modal, cursor_action_toast, stacked_deck, svg_flow_draw, ken_burns_archival, quote_pull, full_bleed_hero, split_feature, split_diagram, centered_ui_showcase, three_card_bento, live_tui_mockup, metric_spotlight, mascot_beat, kinetic_cta.\n\
         4. Always obey `slot_skeleton`, `allowed_primitives`, `banned_primitives`, `min_sec`, `max_sec`, and `max_beat_sec`.{stock_note}{capture_rule}\n\n\
         Minimal schema example (match these exact key names):\n\
         {{\"capture_plan\":[{{\"id\":\"shot_1\",\"target_type\":\"terminal\",\"app_command\":[\"app\",\"--help\"]}}],\"storyboard\":{{\"title\":\"Example\",\"scenes\":[{{\"id\":\"s1\",\"kind\":\"hook\",\"headline\":\"Short title\",\"voiceover\":\"Natural spoken sentence.\",\"visual_type\":\"live_tui_mockup\",\"layout\":\"title_hook\",\"duration_sec\":5}}]}}}}\n\n\
         ModeBlueprint:\n{bp_json}"
    )
}

/// Normalize a git remote URL (SSH or HTTPS) into a clean `https://...` URL without trailing `.git`.
pub fn normalize_git_remote_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = if let Some(rest) = trimmed.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        format!("https://{host}/{}", path.trim_start_matches('/'))
    } else if let Some(rest) = trimmed.strip_prefix("ssh://git@") {
        format!("https://{}", rest.trim_start_matches('/'))
    } else if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        trimmed.to_string()
    } else {
        return None;
    };
    Some(normalized.trim_end_matches('/').trim_end_matches(".git").to_string())
}

/// Read the real repository URL from `git remote get-url origin` inside `project_dir`.
pub fn detect_git_origin_url(project_dir: &Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(project_dir)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    normalize_git_remote_url(&raw)
}

/// Reject boring repo-plumbing commands (`fd`, `ls`, `rg`, `grep`, `find`, `cargo metadata`, `cat`)
/// in showcase modes (`x-launch`, `reels-short`, `landing-loop`).
pub fn check_showcase_capture_commands(bp_id: &str, capture_plan: &[CapturePlan]) -> Vec<String> {
    let is_showcase = matches!(bp_id, "x-launch" | "reels-short" | "landing-loop");
    if !is_showcase {
        return Vec::new();
    }
    let mut errs = Vec::new();
    let banned_bins = ["fd", "ls", "rg", "grep", "find", "cat"];
    for plan in capture_plan {
        let Some(first) = plan.app_command.first() else {
            continue;
        };
        let bin = first
            .rsplit('/')
            .next()
            .unwrap_or(first)
            .to_ascii_lowercase();
        let is_cargo_metadata = bin == "cargo"
            && plan
                .app_command
                .get(1)
                .is_some_and(|s| s.eq_ignore_ascii_case("metadata"));
        if banned_bins.contains(&bin.as_str()) || is_cargo_metadata {
            errs.push(format!(
                "capture_plan `{}` uses repo-plumbing command `{}` which is forbidden in `{bp_id}` showcase mode; capture the real running product/UI instead",
                plan.id,
                plan.app_command.join(" ")
            ));
        }
    }
    errs
}

pub fn build_director_user_prompt(
    user_prompt: &str,
    mode: VideoMode,
    product_ctx: &ProductContext,
) -> String {
    let features = product_ctx.feature_names.join(", ");
    let metrics = product_ctx
        .metrics
        .iter()
        .take(6)
        .map(|m| format!("{}: {}", m.label, m.value))
        .collect::<Vec<_>>()
        .join("; ");
    let repo_url = product_ctx.repo_url.as_deref().unwrap_or("none");
    format!(
        "User request:\n{user_prompt}\n\n\
         Target mode: {}\n\
         Product name: {}\n\
         Repo URL (use verbatim; NEVER invent a different URL): {repo_url}\n\
         Features: {features}\n\
         Metrics: {metrics}\n\
         Return valid JSON only.",
        mode.as_str(),
        product_ctx.brand_name,
    )
}

/// Which engine plans a `/videogen:<mode> <prompt>` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoPlannerRoute {
    /// A direct API provider / local model is configured in `/providers`.
    DirectProvider,
    /// No provider configured, but this active CLI agent bot can plan.
    ActiveAgent(String),
    /// Neither a provider nor an active agent is available.
    Unavailable,
}

/// Resolution order: configured `/providers` model first, then the active CLI
/// agent bot, otherwise unavailable.
pub fn choose_video_planner_route(
    provider_configured: bool,
    active_agent: Option<String>,
) -> VideoPlannerRoute {
    if provider_configured {
        return VideoPlannerRoute::DirectProvider;
    }
    match active_agent.map(|a| a.trim().to_string()).filter(|a| !a.is_empty()) {
        Some(bot) => VideoPlannerRoute::ActiveAgent(bot),
        None => VideoPlannerRoute::Unavailable,
    }
}

pub const VIDEO_PLANNER_UNAVAILABLE_MSG: &str = "Video Director needs an LLM to plan from a prompt. Either connect a model in /providers, OR select an active @bot (e.g. @devin, @opencode, @claude), OR pass an explicit storyboard.json path.";

/// Single-message Director prompt (contract + request) for routing through an
/// agent runtime that builds its own system prompt.
pub fn build_director_chat_prompt(
    bp: &crate::video::modes::ModeBlueprint,
    user_prompt: &str,
    product_ctx: &ProductContext,
) -> String {
    let sys = build_director_system_prompt_for_blueprint(bp);
    let mut user = build_director_user_prompt(user_prompt, VideoMode::Marketing, product_ctx);
    user = user.replacen(
        &format!("Target mode: {}", VideoMode::Marketing.as_str()),
        &format!("Target mode: {}", bp.id),
        1,
    );
    format!(
        "{sys}\n\n---\nThis is a pure JSON-generation task. Do NOT edit files or run tools. Reply with the single JSON object only.\n\n{user}"
    )
}

pub fn build_director_retry_prompt(validation_error: &str) -> String {
    format!(
        "Your previous JSON failed validation:\n{validation_error}\n\nFix every error above and reply with the single corrected JSON object only (keys `capture_plan` and `storyboard`). Do NOT edit files or run tools."
    )
}

/// Write the raw rejected Director reply to `<project>/.quel/video/last_failed_director_plan.json`
/// for fast debugging. Returns the saved path on success.
pub fn save_failed_director_plan(project_dir: &Path, raw: &str) -> Option<std::path::PathBuf> {
    let dir = project_dir.join(".quel/video");
    let path = dir.join("last_failed_director_plan.json");
    if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&path, raw).is_ok() {
        Some(path)
    } else {
        None
    }
}

/// Parse an agent/LLM reply and validate it against the blueprint, collecting
/// ALL validation errors at once. The Meta-Prompt Guard runs strictly.
pub fn validate_director_reply(
    raw: &str,
    mode: VideoMode,
    blueprint: &crate::video::modes::ModeBlueprint,
    project_dir: &Path,
) -> std::result::Result<VideoDirectorPlan, String> {
    let mut plan = parse_director_plan_json(raw, mode, project_dir).map_err(|e| format!("{e:#}"))?;
    crate::video::modes::auto_repair_storyboard_for_blueprint(&mut plan.storyboard, blueprint);
    let mut errs =
        crate::video::modes::validate_storyboard_against_blueprint(&plan.storyboard, blueprint);
    errs.extend(check_showcase_capture_commands(&blueprint.id, &plan.capture_plan));
    for scene in &plan.storyboard.scenes {
        let narration = scene
            .voiceover
            .as_deref()
            .or(scene.caption.as_deref())
            .unwrap_or("")
            .trim();
        if narration.is_empty() {
            errs.push(format!("scene `{}` has empty narration/voiceover", scene.id));
        }
    }
    if errs.is_empty() {
        Ok(plan)
    } else {
        let bullet_list = errs
            .iter()
            .map(|e| format!("- {e}"))
            .collect::<Vec<_>>()
            .join("\n");
        let snippet: String = extract_json_object(raw)
            .map(|s| s.chars().take(280).collect())
            .unwrap_or_else(|_| raw.trim().chars().take(200).collect());
        Err(format!("{bullet_list}\nOffending snippet: {snippet}"))
    }
}

/// Extract the outermost balanced `{ ... }` JSON object, respecting string literals
/// and escaped quotes, after stripping Markdown code fences and UTF-8 BOM.
fn extract_json_object(raw: &str) -> Result<String> {
    let stripped = raw.trim().trim_start_matches('\u{feff}').trim();
    // If fenced with ```json ... ``` or ``` ... ```, prefer the fenced block body.
    let candidate = if let Some(fence_start) = stripped.find("```") {
        let after = &stripped[fence_start + 3..];
        let body = after
            .find('\n')
            .map(|nl| &after[nl + 1..])
            .unwrap_or(after);
        body.rfind("```")
            .map(|end| body[..end].trim())
            .unwrap_or(body.trim())
    } else {
        stripped
    };

    let balanced = find_balanced_object(candidate).or_else(|| find_balanced_object(stripped));
    let Some(obj) = balanced else {
        bail!("Director reply did not contain a valid JSON object");
    };
    Ok(strip_trailing_commas_and_ctrl(obj))
}

fn find_balanced_object(s: &str) -> Option<&str> {
    let mut start: Option<usize> = None;
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escape = false;
    for (idx, ch) in s.char_indices() {
        if in_str {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => {
                if depth == 0 {
                    start = Some(idx);
                }
                depth += 1;
            }
            '}' => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0
                        && let Some(st) = start
                    {
                        return Some(&s[st..=idx]);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Remove trailing commas before `}` / `]` and stray ASCII control chars outside strings.
fn strip_trailing_commas_and_ctrl(input: &str) -> String {
    let bytes: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut in_str = false;
    let mut escape = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = bytes[i];
        if in_str {
            out.push(ch);
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_str = true;
            out.push(ch);
            i += 1;
            continue;
        }
        if (ch as u32) < 0x20 && !matches!(ch, '\t' | '\r' | '\n') {
            i += 1;
            continue;
        }
        if ch == ',' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_whitespace() {
                j += 1;
            }
            if j < bytes.len() && matches!(bytes[j], '}' | ']') {
                i += 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn coerce_f64(val: &serde_json::Value) -> Option<f64> {
    if let Some(n) = val.as_f64() {
        return Some(n);
    }
    val.as_str()?.trim().parse::<f64>().ok()
}

fn coerce_id(val: Option<&serde_json::Value>, prefix: &str, index: usize) -> String {
    match val {
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
        Some(serde_json::Value::Number(n)) => format!("{prefix}{n}"),
        _ => format!("{prefix}{}", index + 1),
    }
}

fn normalize_director_value(
    mut root: serde_json::Value,
    mode: VideoMode,
    project_dir: &Path,
) -> serde_json::Value {
    let Some(obj) = root.as_object_mut() else {
        return root;
    };

    // 1. Top-level `capture_plan` aliases.
    if !obj.contains_key("capture_plan") {
        for alias in ["capturePlan", "captures", "shots"] {
            if let Some(v) = obj.remove(alias) {
                obj.insert("capture_plan".into(), v);
                break;
            }
        }
    }
    if !obj.contains_key("capture_plan") {
        obj.insert("capture_plan".into(), serde_json::Value::Array(Vec::new()));
    }

    // 2. Top-level `storyboard` aliases (`timeline`, or bare `{ "scenes": [...] }`).
    if !obj.contains_key("storyboard") {
        if let Some(tl) = obj.remove("timeline") {
            obj.insert("storyboard".into(), tl);
        } else if let Some(scenes) = obj.remove("scenes") {
            let mut sb = serde_json::Map::new();
            if let Some(t) = obj.get("title").cloned() {
                sb.insert("title".into(), t);
            }
            sb.insert("scenes".into(), scenes);
            obj.insert("storyboard".into(), serde_json::Value::Object(sb));
        }
    }

    // 3. Normalize `capture_plan` items.
    if let Some(items) = obj.get_mut("capture_plan").and_then(|v| v.as_array_mut()) {
        for (idx, item) in items.iter_mut().enumerate() {
            let Some(m) = item.as_object_mut() else {
                continue;
            };
            let id_val = m.get("id").or_else(|| m.get("capture_id"));
            let id = coerce_id(id_val, "shot_", idx);
            m.insert("id".into(), serde_json::Value::String(id));

            // If the LLM referenced an existing capture plan file via `"plan": "..."`,
            // hydrate `app_command`, `steps`, `url`, `min_duration_s`, and geometry from it.
            let missing_cmd = m
                .get("app_command")
                .and_then(|v| v.as_array())
                .is_none_or(|a| a.is_empty());
            if missing_cmd
                && !m.contains_key("command")
                && !m.contains_key("cmd")
                && !m.contains_key("shell")
                && !m.contains_key("action")
                && let Some(plan_ref) = m.get("plan").and_then(|v| v.as_str()).map(str::trim)
                && !plan_ref.is_empty()
            {
                let ref_path = Path::new(plan_ref);
                let resolved = if ref_path.is_absolute() {
                    ref_path.to_path_buf()
                } else {
                    project_dir.join(ref_path)
                };
                if let Ok(raw_ref) = std::fs::read_to_string(&resolved)
                    && let Ok(serde_json::Value::Object(ref_obj)) =
                        serde_json::from_str::<serde_json::Value>(&raw_ref)
                {
                    for key in [
                        "target_type",
                        "app_command",
                        "url",
                        "window",
                        "steps",
                        "min_duration_s",
                        "terminal_cols",
                        "terminal_rows",
                    ] {
                        if let Some(val) = ref_obj.get(key) {
                            let should_copy = match m.get(key) {
                                None | Some(serde_json::Value::Null) => true,
                                Some(serde_json::Value::Array(a)) => a.is_empty(),
                                _ => false,
                            };
                            if should_copy {
                                m.insert(key.into(), val.clone());
                            }
                        }
                    }
                }
            }

            if !m.contains_key("app_command") {
                for alias in ["command", "cmd", "shell", "action"] {
                    if let Some(v) = m.remove(alias) {
                        let arr = match v {
                            serde_json::Value::Array(a) => serde_json::Value::Array(a),
                            serde_json::Value::String(s) => serde_json::Value::Array(
                                s.split_whitespace()
                                    .map(|t| serde_json::Value::String(t.to_string()))
                                    .collect(),
                            ),
                            _ => serde_json::Value::Array(Vec::new()),
                        };
                        m.insert("app_command".into(), arr);
                        break;
                    }
                }
            }
            if !m.contains_key("target_type") {
                for alias in ["driver", "type", "kind"] {
                    if let Some(v) = m.remove(alias) {
                        m.insert("target_type".into(), v);
                        break;
                    }
                }
            }
            if !m.contains_key("target_type") {
                let inferred = if m.get("url").and_then(|v| v.as_str()).is_some_and(|u| !u.is_empty()) {
                    "web"
                } else {
                    "terminal"
                };
                m.insert("target_type".into(), serde_json::Value::String(inferred.into()));
            }
            if !m.contains_key("steps")
                && let Some(cues) = m.remove("cues")
            {
                m.insert("steps".into(), cues);
            }
            if !m.contains_key("min_duration_s")
                && let Some(dur) = m.remove("duration_sec")
                && let Some(n) = coerce_f64(&dur)
            {
                m.insert("min_duration_s".into(), serde_json::json!(n));
            } else if let Some(dur) = m.get("min_duration_s").cloned()
                && let Some(n) = coerce_f64(&dur)
            {
                m.insert("min_duration_s".into(), serde_json::json!(n));
            }
        }
    }

    // 4. Normalize `storyboard` and its `scenes`.
    if let Some(sb) = obj.get_mut("storyboard").and_then(|v| v.as_object_mut()) {
        sb.entry("archetype".to_string())
            .or_insert_with(|| serde_json::Value::String("product_launch".into()));
        sb.entry("title".to_string())
            .or_insert_with(|| serde_json::Value::String("Quel Video".into()));
        if let Some(scenes) = sb.get_mut("scenes").and_then(|v| v.as_array_mut()) {
            let (min_dur, max_dur) = mode.scene_duration_bounds(false);
            for (idx, sc) in scenes.iter_mut().enumerate() {
                let Some(s) = sc.as_object_mut() else {
                    continue;
                };
                let id_val = s.get("id").or_else(|| s.get("scene_id"));
                let id = coerce_id(id_val, "s", idx);
                s.insert("id".into(), serde_json::Value::String(id));

                if !s.contains_key("headline")
                    && let Some(t) = s.remove("title")
                {
                    s.insert("headline".into(), t);
                }
                if !s.contains_key("voiceover") {
                    for alias in ["narration", "script", "vo"] {
                        if let Some(v) = s.remove(alias) {
                            s.insert("voiceover".into(), v);
                            break;
                        }
                    }
                }
                if !s.contains_key("layout") {
                    for alias in ["primitive", "template"] {
                        if let Some(v) = s.remove(alias) {
                            s.insert("layout".into(), v);
                            break;
                        }
                    }
                }
                if !s.contains_key("visual_type")
                    && let Some(v) = s.remove("visual")
                {
                    s.insert("visual_type".into(), v);
                }
                // Map invented LLM layout/visual drift names onto real renderer enums.
                if let Some(ly) = s.get("layout").and_then(|v| v.as_str()).map(|x| x.trim().to_ascii_lowercase()) {
                    let mapped_layout = match ly.as_str() {
                        "single_metric" => Some("metric_spotlight"),
                        "kinetic_endcard" | "end_card" | "endcard" => Some("kinetic_cta"),
                        _ => None,
                    };
                    if let Some(m) = mapped_layout {
                        s.insert("layout".into(), serde_json::Value::String(m.into()));
                    }
                }
                if let Some(vt) = s.get("visual_type").and_then(|v| v.as_str()).map(|x| x.trim().to_ascii_lowercase()) {
                    let mapped_vt = match vt.as_str() {
                        "single_metric" => Some("metric_chart"),
                        "kinetic_endcard" | "kinetic_cta" => {
                            s.entry("layout".to_string())
                                .or_insert_with(|| serde_json::Value::String("kinetic_cta".into()));
                            Some("product_diagram")
                        }
                        _ => None,
                    };
                    if let Some(m) = mapped_vt {
                        s.insert("visual_type".into(), serde_json::Value::String(m.into()));
                    }
                }
                // Flatten nested `payload` wrapper (e.g. `payload.metric` / `payload.value`).
                if let Some(serde_json::Value::Object(payload)) = s.remove("payload") {
                    if !s.contains_key("metrics")
                        && (payload.contains_key("metric") || payload.contains_key("value"))
                    {
                        let label = payload
                            .get("metric")
                            .or_else(|| payload.get("label"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("Metric")
                            .to_string();
                        let val_str = match payload.get("value") {
                            Some(serde_json::Value::String(vs)) => vs.clone(),
                            Some(other) => other.to_string(),
                            None => String::new(),
                        };
                        if !val_str.is_empty() {
                            s.insert(
                                "metrics".into(),
                                serde_json::json!([{ "label": label, "value": val_str }]),
                            );
                        }
                    }
                    for key in [
                        "code_snippet",
                        "steps",
                        "boundary_rows",
                        "callout_pills",
                        "cards",
                        "points",
                        "features",
                        "metrics",
                    ] {
                        if !s.contains_key(key)
                            && let Some(v) = payload.get(key).cloned()
                        {
                            s.insert(key.into(), v);
                        }
                    }
                }
                if let Some(vt) = s.get("visual_type").and_then(|v| v.as_str()).map(str::to_string)
                    && let Some(canon) = crate::video::storyboard::VisualType::from_str_loose(&vt)
                {
                    s.insert(
                        "visual_type".into(),
                        serde_json::Value::String(canon.as_str().into()),
                    );
                }
                if let Some(dur_v) = s.get("duration_sec").cloned()
                    && let Some(mut d) = coerce_f64(&dur_v)
                {
                    // Auto-clamp minor duration drifts (±15% outside scene bounds).
                    if d < min_dur && d >= min_dur * 0.85 {
                        d = min_dur;
                    } else if d > max_dur && d <= max_dur * 1.15 {
                        d = max_dur;
                    }
                    s.insert("duration_sec".into(), serde_json::json!(d));
                }
                s.entry("expect_error".to_string())
                    .or_insert(serde_json::Value::Bool(false));
            }
        }
    }

    root
}

/// Parse and validate a Video Director JSON response for any of the 3 modes.
pub fn parse_director_plan_json(
    raw: &str,
    mode: VideoMode,
    project_dir: &Path,
) -> Result<VideoDirectorPlan> {
    let json_str = extract_json_object(raw)?;
    let raw_parsed: serde_json::Value =
        serde_json::from_str(&json_str).context("Director reply was not valid JSON")?;
    let parsed = normalize_director_value(raw_parsed, mode, project_dir);
    let sb_val = parsed
        .get("storyboard")
        .cloned()
        .context("Director plan is missing `storyboard` / `scenes`")?;
    let mut storyboard: Storyboard =
        serde_json::from_value(sb_val).context("Director `storyboard` schema mismatch")?;
    storyboard.mode = Some(mode);
    if storyboard.scenes.len() < 2 {
        bail!("Video Director returned fewer than 2 scenes");
    }
    let meta_violations = check_meta_prompt_narration(&storyboard);
    if !meta_violations.is_empty() {
        bail!(
            "Meta-prompt guard rejected generated storyboard:\n  - {}",
            meta_violations.join("\n  - ")
        );
    }

    let shots_dir = project_dir.join(".quel/media/shots");
    let mut capture_plan = Vec::new();
    if let Some(items) = parsed.get("capture_plan").and_then(|v| v.as_array()) {
        for (idx, item_val) in items.iter().enumerate() {
            let item: RawCaptureItem = serde_json::from_value(item_val.clone())
                .with_context(|| format!("invalid capture_plan item #{}", idx + 1))?;
            let id = if item.id.trim().is_empty() {
                format!("shot_{}", idx + 1)
            } else {
                item.id
            };
            let target_type = match item.target_type.trim().to_ascii_lowercase().as_str() {
                "web" | "webdriver" | "browser" => CaptureTargetType::Web,
                "desktop" | "gui" => CaptureTargetType::Desktop,
                _ => CaptureTargetType::Terminal,
            };
            capture_plan.push(CapturePlan {
                id,
                target_type,
                shots_dir: shots_dir.clone(),
                app_command: item.app_command,
                url: item.url,
                steps: item.steps,
                window: item.window,
                input_actions: Vec::new(),
                output_path: None,
                manual_guided: false,
                min_duration_s: item.min_duration_s,
                terminal_cols: None,
                terminal_rows: None,
            });
        }
    }
    Ok(VideoDirectorPlan {
        capture_plan,
        storyboard,
    })
}

/// Plan a video storyboard + capture plan using the configured LLM endpoint.
/// Fails cleanly if no LLM is configured/reachable (never falls back to slicing raw prompt text).
pub async fn plan_video_with_llm(
    user_prompt: &str,
    mode: VideoMode,
    project_dir: &Path,
    product_ctx: &ProductContext,
    llm: Option<&DirectorLlmConfig>,
) -> Result<VideoDirectorPlan> {
    let Some(cfg) = llm else {
        bail!(
            "No LLM model is configured for Video Director planning. Select a model in /providers or pass an explicit storyboard.json path."
        );
    };
    let blueprint = crate::video::modes::load_blueprint(
        crate::video::modes::blueprint_id_for_mode(mode),
        Some(project_dir),
    )?;
    let sys = build_director_system_prompt(mode);
    let user = build_director_user_prompt(user_prompt, mode, product_ctx);
    let mut messages = vec![
        serde_json::json!({ "role": "system", "content": sys }),
        serde_json::json!({ "role": "user", "content": user }),
    ];
    let mut last_err = String::new();
    for attempt in 0..2 {
        let body = serde_json::json!({
            "model": cfg.model,
            "messages": messages,
            "temperature": if attempt == 0 { 0.3 } else { 0.1 },
            "response_format": { "type": "json_object" }
        });
        let mut req = crate::http::shared_http_client()
            .post(&cfg.endpoint)
            .json(&body);
        if let Some(key) = cfg.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
            req = req.bearer_auth(key);
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("Video Director LLM request failed ({})", cfg.endpoint))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            bail!("Video Director LLM returned {status}: {}", text.chars().take(240).collect::<String>());
        }
        let payload: serde_json::Value = resp
            .json()
            .await
            .context("Video Director LLM returned invalid JSON envelope")?;
        let content = payload
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .or_else(|| payload.pointer("/message/content").and_then(|v| v.as_str()))
            .context("Video Director LLM response missing message content")?;
        match parse_director_plan_json(content, mode, project_dir) {
            Ok(plan) => {
                let errs = crate::video::modes::validate_storyboard_against_blueprint(
                    &plan.storyboard,
                    &blueprint,
                );
                if errs.is_empty() {
                    return Ok(plan);
                }
                last_err = errs.join("; ");
            }
            Err(err) => {
                last_err = format!("{err:#}");
            }
        }
        if attempt == 0 {
            messages.push(serde_json::json!({ "role": "assistant", "content": content }));
            messages.push(serde_json::json!({
                "role": "user",
                "content": format!("Validation failed:\n{last_err}\nFix every error and return valid JSON only.")
            }));
        }
    }
    bail!("Video Director plan failed blueprint validation after retry: {last_err}")
}

/// Execute automated CLI/web capture plans before rendering, writing `shots/manifest.json`.
/// Desktop captures are NOT auto-executed without explicit user approval in `/dev-studio`.
pub async fn execute_director_captures(
    plans: &[CapturePlan],
    abort: &AbortFlag,
) -> Result<(Vec<ShotEntry>, Vec<CapturePlan>)> {
    let mut captured = Vec::new();
    let mut needs_approval = Vec::new();
    for plan in plans {
        if abort.is_triggered() {
            bail!("Capture aborted before completing capture_plan");
        }
        if plan.target_type == CaptureTargetType::Desktop {
            needs_approval.push(plan.clone());
            continue;
        }
        std::fs::create_dir_all(&plan.shots_dir)?;
        let approval = CaptureApproval::grant(plan);
        let driver = driver_for(plan.target_type);
        let entries = driver.capture(plan, &approval, abort).await?;
        captured.extend(entries);
    }
    Ok((captured, needs_approval))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_director_plan_json_for_all_three_modes() {
        let samples = [
            (
                VideoMode::Marketing,
                r#"```json
                {
                  "capture_plan": [
                    { "id": "cli-demo", "target_type": "terminal", "app_command": ["quel", "--demo"], "min_duration_s": 3.0 }
                  ],
                  "storyboard": {
                    "title": "Quel Launch",
                    "scenes": [
                      { "id": "s1", "kind": "hook", "headline": "One terminal.", "voiceover": "Run ten agents in one lightweight terminal.", "visual_type": "sprawl_collapse_diagram" },
                      { "id": "s2", "kind": "end_card", "headline": "Try Quel.", "voiceover": "Explore the repository today." }
                    ]
                  }
                }
                ```"#,
            ),
            (
                VideoMode::Technical,
                r#"{
                  "capture_plan": [
                    { "id": "warden-doc", "target_type": "terminal", "app_command": ["warden", "doctor"] }
                  ],
                  "storyboard": {
                    "title": "Warden Deep Dive",
                    "scenes": [
                      {
                        "id": "s1",
                        "kind": "beat",
                        "headline": "Hard boundaries.",
                        "voiceover": "Warden enforces allow and deny policies in the kernel.",
                        "visual_type": "boundary_matrix",
                        "boundary_rows": [{ "label": "~/.ssh", "status": "DENIED", "detail": "masked" }]
                      },
                      {
                        "id": "s2",
                        "kind": "beat",
                        "headline": "Declarative policy.",
                        "voiceover": "Policies live in a single reviewed YAML file.",
                        "visual_type": "yaml_code_card",
                        "code_snippet": "network:\n  allow: [api.github.com]"
                      },
                      {
                        "id": "s3",
                        "kind": "end_card",
                        "headline": "Audit ready.",
                        "voiceover": "Verify every run locally."
                      }
                    ]
                  }
                }"#,
            ),
            (
                VideoMode::Presenter,
                r#"{
                  "capture_plan": [],
                  "storyboard": {
                    "title": "Quel Presenter",
                    "scenes": [
                      {
                        "id": "s1",
                        "kind": "hook",
                        "headline": "Meet Quel.",
                        "voiceover": "Here is how your agent team stays isolated.",
                        "visual_type": "presenter_with_side_callouts",
                        "callout_pills": ["Local-first", "Zero cloud"]
                      },
                      {
                        "id": "s2",
                        "kind": "beat",
                        "headline": "Before vs after.",
                        "voiceover": "Compare scattered tabs with one shared thread.",
                        "visual_type": "compare_split_card",
                        "compare_left": { "title": "Before", "items": ["5 tabs"] },
                        "compare_right": { "title": "After", "items": ["1 binary"] }
                      },
                      { "id": "s3", "kind": "end_card", "headline": "Get started.", "voiceover": "Run Quel tonight." }
                    ]
                  }
                }"#,
            ),
        ];

        for (mode, json) in samples {
            let plan = parse_director_plan_json(json, mode, Path::new("/tmp/proj"))
                .expect("valid director JSON must parse");
            assert_eq!(plan.storyboard.mode, Some(mode));
            assert!(plan.storyboard.scenes.len() >= 2);
        }
    }

    #[test]
    fn meta_prompt_guard_rejects_raw_prompt_instructions() {
        let bad = r#"{
          "capture_plan": [],
          "storyboard": {
            "title": "Bad",
            "scenes": [
              { "id": "s1", "kind": "hook", "headline": "H", "voiceover": "Render in 1080p 30fps using TerminalDriver." },
              { "id": "s2", "kind": "end_card", "headline": "End", "voiceover": "Bye." }
            ]
          }
        }"#;
        let err = parse_director_plan_json(bad, VideoMode::Technical, Path::new("/tmp"))
            .expect_err("meta-prompt phrases must be rejected");
        let msg = format!("{err:#}");
        assert!(msg.contains("1080p"));
        assert!(msg.contains("30fps"));
        assert!(msg.contains("terminaldriver"));
    }

    #[test]
    fn planner_route_prefers_provider_then_active_agent_then_errors() {
        assert_eq!(
            choose_video_planner_route(true, Some("@devin".into())),
            VideoPlannerRoute::DirectProvider
        );
        assert_eq!(
            choose_video_planner_route(false, Some("@devin".into())),
            VideoPlannerRoute::ActiveAgent("@devin".into())
        );
        assert_eq!(choose_video_planner_route(false, None), VideoPlannerRoute::Unavailable);
        assert_eq!(
            choose_video_planner_route(false, Some("  ".into())),
            VideoPlannerRoute::Unavailable
        );
        assert!(VIDEO_PLANNER_UNAVAILABLE_MSG.contains("/providers"));
        assert!(VIDEO_PLANNER_UNAVAILABLE_MSG.contains("@bot"));
    }

    #[test]
    fn director_reply_validation_rejects_meta_leaks_and_accepts_blueprint_valid_json() {
        let bp = crate::video::modes::load_blueprint("technical", None).unwrap();
        let bad = r#"{"capture_plan":[],"storyboard":{"title":"Bad","scenes":[
          {"id":"s1","kind":"hook","headline":"H","voiceover":"Render in 1080p using TerminalDriver."},
          {"id":"s2","kind":"end_card","headline":"End","voiceover":"Bye."}]}}"#;
        let err = validate_director_reply(bad, VideoMode::Technical, &bp, Path::new("/tmp"))
            .expect_err("meta-prompt leak must be rejected");
        assert!(err.to_ascii_lowercase().contains("terminaldriver"));
        assert!(validate_director_reply("not json", VideoMode::Technical, &bp, Path::new("/tmp")).is_err());
        assert!(build_director_retry_prompt("x").contains("corrected JSON"));
        assert!(build_director_system_prompt_for_blueprint(&bp).contains("\"id\": \"technical\""));
    }

    #[test]
    fn capture_plan_missing_id_autofills_shot_1_and_passes() {
        let raw = r#"{
          "capture_plan": [
            { "target_type": "terminal", "app_command": ["warden", "doctor"] }
          ],
          "storyboard": {
            "title": "Warden Check",
            "scenes": [
              { "id": "s1", "kind": "hook", "headline": "Sandboxed.", "voiceover": "Run agents inside strict kernel boundaries.", "visual_type": "boundary_matrix" },
              { "id": "s2", "kind": "end_card", "headline": "Try Warden.", "voiceover": "Audit every run locally." }
            ]
          }
        }"#;
        let plan = parse_director_plan_json(raw, VideoMode::Technical, Path::new("/tmp/proj"))
            .expect("missing capture_plan id must auto-fill");
        assert_eq!(plan.capture_plan.len(), 1);
        assert_eq!(plan.capture_plan[0].id, "shot_1");
    }

    #[test]
    fn prose_wrapped_fenced_json_with_trailing_commas_parses_cleanly() {
        let raw = "Sure! Here is your plan:\n```json\n{\n  \"capture_plan\": [\n    { \"command\": \"quel --demo\", \"cues\": [], },\n  ],\n  \"storyboard\": {\n    \"title\": \"Quel\",\n    \"scenes\": [\n      { \"id\": \"s1\", \"kind\": \"hook\", \"headline\": \"One terminal.\", \"voiceover\": \"Run ten agents locally.\", \"visual_type\": \"live_tui_mockup\", },\n      { \"id\": \"s2\", \"kind\": \"end_card\", \"headline\": \"Go.\", \"voiceover\": \"Try it today.\", },\n    ],\n  },\n}\n```\nHope this helps! {not json}";
        let plan = parse_director_plan_json(raw, VideoMode::Marketing, Path::new("/tmp/proj"))
            .expect("prose + fences + trailing commas must parse cleanly");
        assert_eq!(plan.capture_plan.len(), 1);
        assert_eq!(plan.capture_plan[0].id, "shot_1");
        assert_eq!(plan.capture_plan[0].app_command, vec!["quel", "--demo"]);
        assert_eq!(plan.storyboard.scenes.len(), 2);
    }

    #[test]
    fn aliases_and_string_duration_normalize_cleanly() {
        let raw = r#"{
          "capturePlan": [
            { "id": 2, "cmd": "warden status", "driver": "terminal", "extra_unknown_key": true }
          ],
          "scenes": [
            { "scene_id": 1, "title": "Safe by default", "narration": "Every command stays inside its sandbox.", "duration_sec": "6", "visual": "boundary_matrix" },
            { "title": "Ship fast", "vo": "Review clean diffs before merging.", "duration_sec": "13.0", "kind": "end_card" }
          ]
        }"#;
        let plan = parse_director_plan_json(raw, VideoMode::Technical, Path::new("/tmp/proj"))
            .expect("aliases and string numbers must normalize cleanly");
        assert_eq!(plan.capture_plan[0].id, "shot_2");
        assert_eq!(plan.capture_plan[0].app_command, vec!["warden", "status"]);
        assert_eq!(plan.storyboard.scenes[0].id, "s1");
        assert_eq!(plan.storyboard.scenes[0].headline, "Safe by default");
        assert_eq!(
            plan.storyboard.scenes[0].voiceover.as_deref(),
            Some("Every command stays inside its sandbox.")
        );
        assert_eq!(plan.storyboard.scenes[0].duration_sec, Some(6.0));
        // 13.0 is within +15% of Technical max_dur (12.0), so clamped to 12.0.
        assert_eq!(plan.storyboard.scenes[1].duration_sec, Some(12.0));
        assert_eq!(plan.storyboard.scenes[1].id, "s2");
    }

    #[test]
    fn quality_and_safety_failures_still_rejected_and_garbage_saves_dump() {
        let bp = crate::video::modes::load_blueprint("technical", None).unwrap();
        // Banned primitive / meta leak / empty narration must still be rejected.
        let bad_meta = r#"{"capture_plan":[],"storyboard":{"title":"Bad","scenes":[
          {"id":"s1","kind":"hook","headline":"H","voiceover":"Use TerminalDriver to record this."},
          {"id":"s2","kind":"end_card","headline":"End","voiceover":""}]}}"#;
        let err = validate_director_reply(bad_meta, VideoMode::Technical, &bp, Path::new("/tmp"))
            .expect_err("meta leak must still be rejected");
        assert!(err.to_ascii_lowercase().contains("terminaldriver"));

        let empty_narration = r#"{"capture_plan":[],"storyboard":{"title":"Empty","scenes":[
          {"id":"s1","kind":"hook","headline":"H","voiceover":"   "},
          {"id":"s2","kind":"end_card","headline":"End","voiceover":"Done."}]}}"#;
        let err2 =
            validate_director_reply(empty_narration, VideoMode::Technical, &bp, Path::new("/tmp"))
                .expect_err("empty narration must still be rejected");
        assert!(err2.contains("empty narration"));

        // Unrecoverable garbage saves `.quel/video/last_failed_director_plan.json`.
        let tmp = std::env::temp_dir().join(format!("quel-plan-dump-{}", uuid::Uuid::new_v4()));
        let saved = save_failed_director_plan(&tmp, "totally not json{{{")
            .expect("dump file must be written");
        assert!(saved.ends_with(".quel/video/last_failed_director_plan.json"));
        assert_eq!(
            std::fs::read_to_string(&saved).unwrap(),
            "totally not json{{{"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn normalizes_capture_id_action_payload_single_metric_and_kinetic_endcard() {
        let raw = r#"{
          "capture_plan": [
            { "capture_id": "demo_tui", "action": "quel --demo" }
          ],
          "storyboard": {
            "title": "Quel Launch",
            "scenes": [
              {
                "id": "s1",
                "kind": "beat",
                "headline": "Tiny footprint.",
                "voiceover": "Quel runs your multi-agent team in just eighteen megabytes.",
                "visual_type": "single_metric",
                "layout": "single_metric",
                "payload": { "metric": "Idle RAM", "value": "18 MB" }
              },
              {
                "id": "s2",
                "kind": "end_card",
                "headline": "Try Quel.",
                "voiceover": "Clone the repo and run it tonight.",
                "visual_type": "kinetic_endcard",
                "layout": "kinetic_endcard"
              }
            ]
          }
        }"#;
        let plan = parse_director_plan_json(raw, VideoMode::Marketing, Path::new("/tmp/proj"))
            .expect("drift aliases must normalize cleanly");
        assert_eq!(plan.capture_plan[0].id, "demo_tui");
        assert_eq!(plan.capture_plan[0].app_command, vec!["quel", "--demo"]);
        assert_eq!(
            plan.storyboard.scenes[0].visual_type,
            Some(crate::video::storyboard::VisualType::MetricChart)
        );
        assert_eq!(
            plan.storyboard.scenes[0].layout,
            Some(crate::video::storyboard::SceneLayout::MetricSpotlight)
        );
        assert_eq!(plan.storyboard.scenes[0].metrics.len(), 1);
        assert_eq!(plan.storyboard.scenes[0].metrics[0].label, "Idle RAM");
        assert_eq!(plan.storyboard.scenes[0].metrics[0].value, "18 MB");
        assert_eq!(
            plan.storyboard.scenes[1].layout,
            Some(crate::video::storyboard::SceneLayout::KineticCta)
        );
    }

    #[test]
    fn showcase_capture_rule_rejects_fd_and_rg_in_x_launch_and_preserves_git_url() {
        let bp_launch = crate::video::modes::load_blueprint("x-launch", None).unwrap();
        let bp_tech = crate::video::modes::load_blueprint("technical", None).unwrap();
        let make_plan = |cmd: &[&str]| {
            vec![CapturePlan {
                id: "shot_1".into(),
                target_type: CaptureTargetType::Terminal,
                shots_dir: std::path::PathBuf::from("/tmp/shots"),
                app_command: cmd.iter().map(|s| s.to_string()).collect(),
                url: None,
                steps: Vec::new(),
                window: None,
                input_actions: Vec::new(),
                output_path: None,
                manual_guided: false,
                min_duration_s: None,
                terminal_cols: None,
                terminal_rows: None,
            }]
        };
        assert!(!check_showcase_capture_commands(&bp_launch.id, &make_plan(&["fd", "-e", "rs"])).is_empty());
        assert!(!check_showcase_capture_commands(&bp_launch.id, &make_plan(&["rg", "TODO"])).is_empty());
        assert!(!check_showcase_capture_commands(&bp_launch.id, &make_plan(&["cargo", "metadata"])).is_empty());
        assert!(check_showcase_capture_commands(&bp_launch.id, &make_plan(&["quel", "--demo"])).is_empty());
        assert!(check_showcase_capture_commands(&bp_tech.id, &make_plan(&["rg", "TODO"])).is_empty());

        // Git remote URL normalization preserves exact repo path verbatim.
        assert_eq!(
            normalize_git_remote_url("git@github.com:Prof-bilal/quel.git").as_deref(),
            Some("https://github.com/Prof-bilal/quel")
        );
        assert_eq!(
            normalize_git_remote_url("https://github.com/Prof-bilal/quel.git").as_deref(),
            Some("https://github.com/Prof-bilal/quel")
        );
        let mut ctx = crate::video::product_context::build_product_context(
            &crate::video::product_context::ProductContextInput {
                project_dir: std::path::PathBuf::from("/tmp"),
                shots_dir: std::path::PathBuf::from("/tmp"),
                brand_override: Some("Quel".into()),
                target_url: None,
                palette: None,
                extra_metrics: Vec::new(),
            },
        )
        .expect("product context");
        ctx.repo_url = Some("https://github.com/Prof-bilal/quel".into());
        let prompt = build_director_user_prompt("launch video", VideoMode::Marketing, &ctx);
        assert!(prompt.contains("https://github.com/Prof-bilal/quel"));
        assert!(prompt.contains("verbatim"));
    }

    #[tokio::test]
    async fn planner_fails_cleanly_without_llm_config() {
        let ctx = crate::video::product_context::build_product_context(
            &crate::video::product_context::ProductContextInput {
                project_dir: std::path::PathBuf::from("/tmp"),
                shots_dir: std::path::PathBuf::from("/tmp"),
                brand_override: Some("Warden".into()),
                target_url: None,
                palette: None,
                extra_metrics: Vec::new(),
            },
        )
        .expect("product context");
        let err = plan_video_with_llm("make a video", VideoMode::Technical, Path::new("/tmp"), &ctx, None)
            .await
            .expect_err("must refuse mechanical prompt slicing when no LLM is configured");
        assert!(format!("{err:#}").contains("/providers"));
    }
}
