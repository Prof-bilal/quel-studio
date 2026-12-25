//! Local video engine ported from `quel-core/src/video`.
//!
//! This crate owns the full renderer (storyboard, capture, TTS, mix, encode).
//! Do not replace these modules with the MCP client shim that lives in Quel.

pub mod archetypes;
pub mod audio_mix;
pub mod avatar;
pub mod brand;
pub mod critic;
pub mod frame;
pub mod grounding;
pub mod linter;
pub mod local_tts;
pub mod modes;
pub mod planner;
pub mod product_context;
pub mod render;
pub mod sfx;
pub mod stock_media;
pub mod storyboard;
pub mod tts;

pub use archetypes::{ArchetypeSpec, all as all_archetypes, load as load_archetype};
pub use audio_mix::{
    AudioCredit, AudioMixPlan, BGM_MOODS, CreditsFile, KOKORO_SUPPORTED_LANGS, LOUDNORM_FILTER,
    NORMALIZE_BRANCH_FILTER, RegionalTtsProvider, SIDECHAIN_DUCK_FILTER, TARGET_LRA, TARGET_LUFS,
    TARGET_TP_DB, build_audio_mix_plan, build_freesound_cc0_search_url, direction_for_lang,
    execute_audio_mix, load_lexicon_json_for_lang, resolve_voice_preset,
};
pub use sfx::{
    ALL_SFX_IDS, DEFAULT_SFX_GAIN_DB, SfxEvent, auto_sfx_for_primitive, enforce_sfx_budget,
    ensure_cached_sfx_wav, synthesize_sfx_wav,
};
pub use brand::{
    BrandColors, BrandFonts, CaptionMode, ProjectBrandFile, ResolvedStyleTokens, StyleKitId,
    load_project_brand, safe_font_family, safe_hex, style_kit_defaults,
};
pub use critic::{
    CriticFixAction, CriticIssue, CriticReport, CriticSeverity, MAX_AUTO_HEAL_RETRIES,
    PublishVerdict, SceneHealPatch, compute_heal_patch, detect_near_blank_uniform_ratio,
    draw_red_box_overlay, finalize_verdict, is_near_blank_frame, parse_tier2_critic_json,
    scan_terminal_capture, stitch_contact_sheet,
};
pub use grounding::{
    BANNED_STOCK_TROPES, PRODUCT_RELEVANCE_MIN_RATIO, ProductRelevance,
    assign_layouts, editorial_prompt_violation, enforce_product_relevance,
    fit_scene_durations, route_visual_type, screen_editorial_prompt,
};
pub use linter::{CHECK_NAMES, LintFailure, LintReport, check_frames};
pub use product_context::{
    BrandPalette, ProductContext, ProductContextInput, ProductMetric, ProductType,
    build_product_context,
};
pub use render::{
    BrandKit, QaFailure, QaReport, RenderEvent, RenderEventCallback, RenderOptions, RenderProgress,
    RenderReport, RenderScene, RenderStage, RenderTimeline, SCENE_TAIL_PAD_SEC, render_storyboard,
    render_storyboard_with_progress,
};
pub use planner::{
    DirectorLlmConfig, VIDEO_PLANNER_UNAVAILABLE_MSG, VideoDirectorPlan, VideoPlannerRoute,
    build_director_chat_prompt, build_director_retry_prompt, build_director_system_prompt,
    build_director_system_prompt_for_blueprint, build_director_user_prompt,
    check_showcase_capture_commands, choose_video_planner_route, detect_git_origin_url,
    execute_director_captures, normalize_git_remote_url, parse_director_plan_json,
    plan_video_with_llm, save_failed_director_plan, validate_director_reply,
};
pub use storyboard::{
    BANNED_META_PROMPT_PHRASES, BoundaryRow, CompareSide, MetricInput, Scene, SceneKind,
    SceneLayout, SpotlightCard, Storyboard, TtsProvider, VideoMode, VisualType,
    check_meta_prompt_narration,
};
pub use modes::{
    AudioPolicy, ModeBlueprint, SafeZones, all_builtin_blueprints,
    auto_repair_storyboard_for_blueprint, blueprint_id_for_mode, load_blueprint,
    mode_skips_cli_capture, resolve_mode_alias, validate_storyboard_against_blueprint,
    video_mode_for_blueprint,
};
pub use stock_media::{
    MIN_STOCK_WIDTH_PX, STOCK_CACHE_TTL, StockCredit, StockCreditsFile, WIKIMEDIA_USER_AGENT,
    build_openverse_search_url, build_pixabay_photo_url, build_pixabay_video_url,
    build_wikimedia_search_url, is_cache_fresh, is_safe_stock_url, is_verified_free_license,
    stock_media_allowed_for_mode,
};
pub use local_tts::{
    LocalTtsBackend, TtsLexicon, detect_local_tts, load_alignment, load_tts_lexicon,
    normalize_tts_text, normalize_tts_text_with_lexicon, split_sentences, synthesize_scene_voice,
};
pub use tts::{CaptionBeat, WordTiming, build_caption_beats, ffprobe_duration_sec, word_timings};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_beats_are_bounded_for_vertical_aspect() {
        let beats = build_caption_beats(
            "Quel locks every scene to the measured voice clip and keeps captions to two short lines.",
            4.2,
            "9:16",
            3.0,
        );
        assert!(!beats.is_empty());
        for beat in &beats {
            assert!(beat.lines.len() <= 2);
            for line in &beat.lines {
                assert!(line.chars().count() <= 26, "vertical line too long: {line}");
            }
        }
        assert!((beats.last().unwrap().end - 4.2).abs() < 1e-6);
    }
}
