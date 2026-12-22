use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Stage 1: Marketing Positioning Brief (`brief.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PositioningBrief {
    pub product_name: String,
    pub tagline: String,
    pub target_audience: String,
    pub pain_point: String,
    pub key_proof: String,
    pub cta: String,
    pub channels: Vec<String>,
}

impl Default for PositioningBrief {
    fn default() -> Self {
        Self {
            product_name: "Quel".into(),
            tagline: "Multi-agent TUI workspace at 0.0% idle CPU".into(),
            target_audience: "Indie founders & Rust/AI engineers".into(),
            pain_point: "Electron AI IDEs burn gigabytes of RAM idle".into(),
            key_proof: "0.0% idle CPU, <50 MiB idle RAM, $0 commercial-safe media studio".into(),
            cta: "Star & install from GitHub".into(),
            channels: vec!["YouTube".into(), "Reels/Shorts".into(), "X".into()],
        }
    }
}

/// Safe-zone margins (in pixels) protecting captions/UI from platform overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafeZone {
    pub top_px: u32,
    pub bottom_px: u32,
    pub left_px: u32,
    pub right_px: u32,
}

impl SafeZone {
    /// 9:16 Reels/Shorts/TikTok safe zone (420px bottom clearance for captions/CTA).
    pub const fn portrait_9x16() -> Self {
        Self {
            top_px: 150,
            bottom_px: 420,
            left_px: 64,
            right_px: 120,
        }
    }

    /// 16:9 YouTube/X safe zone.
    pub const fn landscape_16x9() -> Self {
        Self {
            top_px: 48,
            bottom_px: 72,
            left_px: 72,
            right_px: 72,
        }
    }
}

/// Locked character / visual anchor for consistent multi-shot generation (`studio-bible.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualAnchor {
    pub id: String,
    pub label: String,
    pub locked_seed: u64,
    pub reference_png: PathBuf,
    pub prompt_tokens: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceProfile {
    pub engine: String,
    pub voice_id: String,
    pub speed: f32,
    pub reference_wav: Option<PathBuf>,
}

impl Default for VoiceProfile {
    fn default() -> Self {
        Self {
            engine: "kokoro-82m".into(),
            voice_id: "af_heart".into(),
            speed: 1.0,
            reference_wav: None,
        }
    }
}

/// Stage 2: Visual & Audio Bible (`studio-bible.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioBible {
    pub palette_hex: Vec<String>,
    pub fonts: Vec<String>,
    pub safe_zone_9x16: SafeZone,
    pub safe_zone_16x9: SafeZone,
    pub anchors: Vec<VisualAnchor>,
    pub voice_profile: VoiceProfile,
}

impl Default for StudioBible {
    fn default() -> Self {
        Self {
            palette_hex: vec!["#141518".into(), "#FFBD4E".into(), "#E6E8EC".into()],
            fonts: vec!["JetBrains Mono".into(), "Inter".into()],
            safe_zone_9x16: SafeZone::portrait_9x16(),
            safe_zone_16x9: SafeZone::landscape_16x9(),
            anchors: Vec::new(),
            voice_profile: VoiceProfile::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShotKind {
    AiImage,
    AiVideo,
    BrandCard,
    AutoDemo,
}

/// Stage 3: Individual shot in the storyboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoryboardShot {
    pub id: String,
    pub order: u32,
    pub kind: ShotKind,
    pub duration_secs: f32,
    pub narration: String,
    pub visual_prompt: String,
    pub anchor_id: Option<String>,
    pub vhs_tape: Option<PathBuf>,
    pub est_cost_usd: f64,
    pub rendered_clip: Option<PathBuf>,
    pub keyframe_png: Option<PathBuf>,
}

/// Stage 4/5: Dual-aspect export artifact (16:9 YouTube/X or 9:16 Reels/Shorts).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportArtifact {
    pub aspect: String,
    pub mp4_path: PathBuf,
    pub keyframe_png: PathBuf,
    pub captions_ass: PathBuf,
    pub duration_secs: f32,
}

/// Full 5-stage `/dev-studio` Marketing Project manifest.
/// Marketing Bot writes are strictly jailed to `worktree/studio/<handle>/<slug>/` with `run_shell: false`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioProject {
    pub slug: String,
    pub bot_handle: String,
    pub run_shell: bool,
    pub approved_budget_usd: f64,
    pub brief: PositioningBrief,
    pub bible: StudioBible,
    pub shots: Vec<StoryboardShot>,
    pub exports: Vec<ExportArtifact>,
}

impl StudioProject {
    pub fn new(bot_handle: impl Into<String>, slug: impl Into<String>) -> Self {
        Self {
            slug: sanitize_segment(&slug.into()),
            bot_handle: sanitize_segment(&bot_handle.into()),
            run_shell: false, // Marketing Bot is strictly write-only inside studio/ jail
            approved_budget_usd: 0.0,
            brief: PositioningBrief::default(),
            bible: StudioBible::default(),
            shots: vec![
                StoryboardShot {
                    id: "shot-01".into(),
                    order: 1,
                    kind: ShotKind::BrandCard,
                    duration_secs: 3.0,
                    narration: "Meet Quel: zero idle CPU, under 50 megabytes of RAM.".into(),
                    visual_prompt: "Dark graphite Swiss title card with warm amber accent".into(),
                    anchor_id: None,
                    vhs_tape: None,
                    est_cost_usd: 0.0,
                    rendered_clip: None,
                    keyframe_png: None,
                },
                StoryboardShot {
                    id: "shot-02".into(),
                    order: 2,
                    kind: ShotKind::AutoDemo,
                    duration_secs: 5.0,
                    narration: "Run multiple background PTY playgrounds while your bots ship code."
                        .into(),
                    visual_prompt: "Deterministic TUI split demo via VHS tape".into(),
                    anchor_id: None,
                    vhs_tape: Some(PathBuf::from("demo.tape")),
                    est_cost_usd: 0.0,
                    rendered_clip: None,
                    keyframe_png: None,
                },
            ],
            exports: Vec::new(),
        }
    }

    pub fn total_est_cost_usd(&self) -> f64 {
        self.shots.iter().map(|s| s.est_cost_usd.max(0.0)).sum()
    }

    /// Studio jail root: `<worktree>/studio/<handle>/<slug>`.
    pub fn project_dir(&self, worktree: &Path) -> PathBuf {
        studio_project_root(worktree, &self.bot_handle, &self.slug)
    }

    /// Persist `brief.json`, `studio-bible.json`, and `project.json` inside the canonical jail.
    pub fn save_manifests(&self, worktree: &Path) -> Result<PathBuf> {
        let root = self.project_dir(worktree);
        std::fs::create_dir_all(&root)
            .with_context(|| format!("failed to create studio dir {}", root.display()))?;

        let brief_path = validate_studio_path(
            worktree,
            &self.bot_handle,
            &self.slug,
            Path::new("brief.json"),
        )?;
        let bible_path = validate_studio_path(
            worktree,
            &self.bot_handle,
            &self.slug,
            Path::new("studio-bible.json"),
        )?;
        let proj_path = validate_studio_path(
            worktree,
            &self.bot_handle,
            &self.slug,
            Path::new("project.json"),
        )?;

        std::fs::write(&brief_path, serde_json::to_string_pretty(&self.brief)?)?;
        std::fs::write(&bible_path, serde_json::to_string_pretty(&self.bible)?)?;
        std::fs::write(&proj_path, serde_json::to_string_pretty(self)?)?;
        Ok(root)
    }

    /// Load `project.json` (and overlay `brief.json` + `studio-bible.json` if present) from jail.
    pub fn load_manifests(worktree: &Path, bot_handle: &str, slug: &str) -> Result<Self> {
        let proj_path =
            validate_studio_path(worktree, bot_handle, slug, Path::new("project.json"))?;
        let raw = std::fs::read_to_string(&proj_path)
            .with_context(|| format!("failed to read {}", proj_path.display()))?;
        let mut proj: Self = serde_json::from_str(&raw)?;
        proj.run_shell = false;

        let brief_path = validate_studio_path(worktree, bot_handle, slug, Path::new("brief.json"))?;
        if let Ok(b_raw) = std::fs::read_to_string(&brief_path) {
            proj.brief = serde_json::from_str(&b_raw)?;
        }
        let bible_path =
            validate_studio_path(worktree, bot_handle, slug, Path::new("studio-bible.json"))?;
        if let Ok(sb_raw) = std::fs::read_to_string(&bible_path) {
            proj.bible = serde_json::from_str(&sb_raw)?;
        }
        Ok(proj)
    }
}

pub fn sanitize_segment(raw: &str) -> String {
    let clean: String = raw
        .trim()
        .trim_start_matches('@')
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = clean.trim_matches('-');
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn studio_project_root(worktree: &Path, bot_handle: &str, slug: &str) -> PathBuf {
    worktree
        .join("studio")
        .join(sanitize_segment(bot_handle))
        .join(sanitize_segment(slug))
}

/// Strictly validate that `target` (relative or absolute) resolves inside
/// `<worktree>/studio/<handle>/<slug>/`, rejecting any `..` traversal or symlink escape.
pub fn validate_studio_path(
    worktree: &Path,
    bot_handle: &str,
    slug: &str,
    target: &Path,
) -> Result<PathBuf> {
    let root = studio_project_root(worktree, bot_handle, slug);
    std::fs::create_dir_all(&root)
        .with_context(|| format!("failed to create studio jail {}", root.display()))?;
    let canonical_root = std::fs::canonicalize(&root)
        .with_context(|| format!("failed to canonicalize studio jail {}", root.display()))?;

    // Reject explicit parent-dir traversal components immediately
    for comp in target.components() {
        if matches!(comp, Component::ParentDir) {
            bail!(
                "Path traversal rejected: `{}` escapes studio jail `{}`",
                target.display(),
                canonical_root.display()
            );
        }
    }

    let candidate = if target.is_absolute() {
        target.to_path_buf()
    } else {
        canonical_root.join(target)
    };

    // Canonicalize the deepest existing ancestor to catch symlink escapes too.
    let mut probe = candidate.as_path();
    let mut suffix = Vec::new();
    while !probe.exists() {
        if let Some(name) = probe.file_name() {
            suffix.push(name.to_os_string());
        }
        let Some(parent) = probe.parent() else {
            bail!("Invalid studio path `{}`", target.display());
        };
        probe = parent;
    }
    let mut resolved = std::fs::canonicalize(probe)?;
    for part in suffix.into_iter().rev() {
        resolved.push(part);
    }

    if !resolved.starts_with(&canonical_root) {
        bail!(
            "Path `{}` escapes studio jail `{}`",
            resolved.display(),
            canonical_root.display()
        );
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_project_manifest_roundtrip_and_path_traversal_rejection() {
        let tmp = std::env::temp_dir().join(format!("quel-studio-proj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let mut proj = StudioProject::new("@marketing", "Launch Reel v2!");
        proj.bible.anchors.push(VisualAnchor {
            id: "founder".into(),
            label: "Founder Avatar".into(),
            locked_seed: 424242,
            reference_png: PathBuf::from("refs/founder.png"),
            prompt_tokens: "dark hoodie, studio rim light".into(),
        });
        assert!(!proj.run_shell);

        let dir = proj.save_manifests(&tmp).expect("save manifests");
        assert!(dir.join("brief.json").exists());
        assert!(dir.join("studio-bible.json").exists());
        assert!(dir.join("project.json").exists());

        let loaded = StudioProject::load_manifests(&tmp, "@marketing", "Launch Reel v2!")
            .expect("load manifests");
        assert_eq!(loaded.brief, proj.brief);
        assert_eq!(loaded.bible, proj.bible);
        assert_eq!(loaded.shots.len(), proj.shots.len());
        assert!(!loaded.run_shell);

        // Path traversal outside `worktree/studio/<handle>/<slug>/` MUST be rejected
        assert!(
            validate_studio_path(
                &tmp,
                "@marketing",
                "launch-reel-v2",
                Path::new("../evil.txt")
            )
            .is_err()
        );
        assert!(
            validate_studio_path(
                &tmp,
                "@marketing",
                "launch-reel-v2",
                Path::new("/etc/passwd")
            )
            .is_err()
        );
        assert!(
            validate_studio_path(
                &tmp,
                "@marketing",
                "launch-reel-v2",
                Path::new("exports/reel-9x16.mp4")
            )
            .is_ok()
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
