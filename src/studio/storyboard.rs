use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Minimum Vision-LLM audit score (out of 100) required before a Stage-3 keyframe can advance.
pub const VISION_AUDIT_PASS_THRESHOLD: u8 = 70;

/// Current state of a `/dev-studio` storyboard manifest (`storyboard.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineStage {
    /// Stage 1: Director Agent locks shot durations, camera moves, character IDs, TTS, and A/B-roll.
    DirectorLocked,
    /// Stage 2: 1 Style Bible Frame + 3-View Character Turnaround Sheets + Scene Plates frozen.
    VisualBibleLocked,
    /// Stage 3: Every shot keyframe generated with reference conditioning & audited >= 70/100.
    KeyframesAudited,
    /// Stage 4: A-roll routed to I2V (frame-1 anchored); B-roll rendered via free ffmpeg Ken Burns.
    MotionRendered,
    /// Stage 5: Final MP4 (`-movflags +faststart`), captions, and audio assembled via external ffmpeg.
    Assembled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionClass {
    /// Motion-heavy talking/action shot -> routed to Image-to-Video anchored on Stage-3 keyframe.
    ARoll,
    /// UI, product stills, scenery -> routed to free deterministic external `ffmpeg` Ken Burns.
    BRoll,
}

/// Structured character DNA frozen in Stage 2 alongside the 3-view turnaround sheet.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharacterDna {
    pub age_and_build: String,
    pub hair_and_face: String,
    pub wardrobe: String,
    pub lighting_notes: String,
    pub voice_ref_wav: Option<PathBuf>,
}

/// Stage-2 frozen character identity (3-view turnaround: front / three-quarter / back).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharacterLock {
    pub character_id: String,
    pub name: String,
    pub dna: CharacterDna,
    pub turnaround_sheet_path: Option<PathBuf>,
    pub locked: bool,
}

/// Stage-2 frozen location plate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenePlate {
    pub location_id: String,
    pub description: String,
    pub plate_path: Option<PathBuf>,
    pub locked: bool,
}

/// Stage-2 Visual Bible & Character Lock bundle.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VisualBible {
    pub style_prompt: String,
    pub color_palette: Vec<String>,
    pub style_bible_frame: Option<PathBuf>,
    pub characters: Vec<CharacterLock>,
    pub scene_plates: Vec<ScenePlate>,
}

impl VisualBible {
    /// Returns true only when the Style Bible Frame, every character turnaround sheet,
    /// and every scene plate are generated and frozen.
    pub fn is_locked(&self) -> bool {
        self.style_bible_frame.is_some()
            && self
                .characters
                .iter()
                .all(|c| c.locked && c.turnaround_sheet_path.is_some())
            && self
                .scene_plates
                .iter()
                .all(|p| p.locked && p.plate_path.is_some())
    }
}

/// Stage-1 locked shot entry inside `storyboard.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockedShot {
    pub shot_id: String,
    pub duration_secs: f32,
    pub camera_move: String,
    pub character_ids: Vec<String>,
    pub location_id: String,
    pub dialogue_tts: Option<String>,
    pub motion_class: MotionClass,
    pub prompt: String,
    pub keyframe_path: Option<PathBuf>,
    pub vision_audit_score: Option<u8>,
    pub vision_audit_notes: Option<String>,
    pub regeneration_count: u8,
    pub clip_path: Option<PathBuf>,
    pub approved: bool,
}

/// Stage-5 assembly configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssemblySpec {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub audio_track_path: Option<PathBuf>,
    pub subtitles_srt_path: Option<PathBuf>,
    pub output_mp4_path: PathBuf,
    pub remotion_skill_dir: Option<PathBuf>,
}

/// Root state-driven `storyboard.json` manifest for the 5-stage `/dev-studio` pipeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoryboardManifest {
    pub version: u32,
    pub project_id: String,
    pub title: String,
    pub stage: PipelineStage,
    pub visual_bible: VisualBible,
    pub shots: Vec<LockedShot>,
    pub assembly: AssemblySpec,
}

impl StoryboardManifest {
    pub fn save_json(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let data = serde_json::to_string_pretty(self)?;
        std::fs::write(path, data)
            .with_context(|| format!("failed writing storyboard manifest to {}", path.display()))
    }

    pub fn load_json(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed reading storyboard manifest at {}", path.display()))?;
        let manifest: Self = serde_json::from_str(&raw)?;
        Ok(manifest)
    }

    /// Stage 3: Build reference-locked conditioning `[Style Bible + Character Sheet(s) + Scene Plate]`
    /// for a given shot. Fails closed if Stage-2 Visual Bible is not locked yet.
    pub fn build_keyframe_conditioning(&self, shot_id: &str) -> Result<KeyframeConditioning> {
        if !self.visual_bible.is_locked() {
            anyhow::bail!(
                "Stage 2 Visual Bible is not locked: freeze Style Bible Frame, 3-view character turnaround sheets, and scene plates before generating shot keyframes"
            );
        }
        let shot = self
            .shots
            .iter()
            .find(|s| s.shot_id == shot_id)
            .with_context(|| format!("shot `{shot_id}` not found in storyboard"))?;

        let style_frame = self
            .visual_bible
            .style_bible_frame
            .clone()
            .context("missing style bible frame")?;

        let mut character_sheets = Vec::new();
        let mut character_dna_snippets = Vec::new();
        for cid in &shot.character_ids {
            let ch = self
                .visual_bible
                .characters
                .iter()
                .find(|c| &c.character_id == cid)
                .with_context(|| format!("character `{cid}` missing from Visual Bible"))?;
            if let Some(sheet) = &ch.turnaround_sheet_path {
                character_sheets.push(sheet.clone());
            }
            character_dna_snippets.push(format!(
                "{} ({}): {}; {}; {}",
                ch.name,
                ch.character_id,
                ch.dna.age_and_build,
                ch.dna.hair_and_face,
                ch.dna.wardrobe
            ));
        }

        let scene_plate = self
            .visual_bible
            .scene_plates
            .iter()
            .find(|p| p.location_id == shot.location_id)
            .and_then(|p| p.plate_path.clone())
            .with_context(|| {
                format!(
                    "scene plate `{}` missing from Visual Bible",
                    shot.location_id
                )
            })?;

        let mut reference_images = vec![style_frame];
        reference_images.extend(character_sheets);
        reference_images.push(scene_plate);

        Ok(KeyframeConditioning {
            shot_id: shot.shot_id.clone(),
            reference_images,
            compiled_prompt: format!(
                "{}. Characters: {}. Camera: {}. Shot: {}",
                self.visual_bible.style_prompt,
                character_dna_snippets.join(" | "),
                shot.camera_move,
                shot.prompt
            ),
        })
    }

    /// Stage 3 Vision-LLM Audit Gate: scores a generated keyframe (0..=100).
    /// Any shot scoring `< 70/100` is automatically flagged for regeneration.
    pub fn apply_vision_audit(
        &mut self,
        shot_id: &str,
        score: u8,
        notes: impl Into<String>,
    ) -> Result<VisionAuditVerdict> {
        let shot = self
            .shots
            .iter_mut()
            .find(|s| s.shot_id == shot_id)
            .with_context(|| format!("shot `{shot_id}` not found"))?;
        let clamped = score.min(100);
        shot.vision_audit_score = Some(clamped);
        shot.vision_audit_notes = Some(notes.into());

        if clamped >= VISION_AUDIT_PASS_THRESHOLD {
            shot.approved = true;
            if self.shots.iter().all(|s| s.approved) {
                self.stage = PipelineStage::KeyframesAudited;
            }
            Ok(VisionAuditVerdict::Approved { score: clamped })
        } else {
            shot.approved = false;
            shot.regeneration_count = shot.regeneration_count.saturating_add(1);
            Ok(VisionAuditVerdict::Regenerate {
                score: clamped,
                attempt: shot.regeneration_count,
            })
        }
    }

    /// Stage 4: Route an approved shot to either A-roll Image-to-Video (anchored on exact
    /// Stage-3 keyframe as frame 1) or free deterministic external `ffmpeg` Ken Burns B-roll.
    pub fn route_shot_motion(&self, shot_id: &str, clips_dir: &Path) -> Result<ShotRenderRoute> {
        let shot = self
            .shots
            .iter()
            .find(|s| s.shot_id == shot_id)
            .with_context(|| format!("shot `{shot_id}` not found"))?;
        if !shot.approved {
            anyhow::bail!(
                "shot `{shot_id}` has not passed the Stage-3 Vision Audit Gate (>= {VISION_AUDIT_PASS_THRESHOLD}/100)"
            );
        }
        let keyframe = shot
            .keyframe_path
            .clone()
            .with_context(|| format!("shot `{shot_id}` missing approved Stage-3 keyframe path"))?;
        let clip_out = clips_dir.join(format!("{}.mp4", shot.shot_id));

        match shot.motion_class {
            MotionClass::ARoll => Ok(ShotRenderRoute::ImageToVideo {
                anchor_frame_1: keyframe,
                output_clip: clip_out,
                duration_secs: shot.duration_secs,
                camera_move: shot.camera_move.clone(),
                prompt: shot.prompt.clone(),
            }),
            MotionClass::BRoll => {
                let ffmpeg_args = build_ken_burns_ffmpeg_args(
                    &keyframe,
                    &clip_out,
                    shot.duration_secs,
                    self.assembly.fps,
                    self.assembly.width,
                    self.assembly.height,
                    &shot.camera_move,
                );
                Ok(ShotRenderRoute::FfmpegKenBurns {
                    keyframe_path: keyframe,
                    output_clip: clip_out,
                    ffmpeg_args,
                })
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct KeyframeConditioning {
    pub shot_id: String,
    pub reference_images: Vec<PathBuf>,
    pub compiled_prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VisionAuditVerdict {
    Approved { score: u8 },
    Regenerate { score: u8, attempt: u8 },
}

#[derive(Debug, Clone)]
pub enum ShotRenderRoute {
    /// Motion-heavy A-roll: I2V anchored on the exact approved Stage-3 keyframe as frame 1.
    ImageToVideo {
        anchor_frame_1: PathBuf,
        output_clip: PathBuf,
        duration_secs: f32,
        camera_move: String,
        prompt: String,
    },
    /// Free deterministic B-roll: external `ffmpeg` Ken Burns pan/zoom.
    FfmpegKenBurns {
        keyframe_path: PathBuf,
        output_clip: PathBuf,
        ffmpeg_args: Vec<String>,
    },
}

/// Stage 4 helper: Build deterministic external `ffmpeg` Ken Burns pan/zoom arguments for B-roll.
pub fn build_ken_burns_ffmpeg_args(
    image: &Path,
    output: &Path,
    duration_secs: f32,
    fps: u32,
    width: u32,
    height: u32,
    camera_move: &str,
) -> Vec<String> {
    let total_frames = ((duration_secs.max(0.5)) * (fps.max(1) as f32)).round() as u32;
    let move_lower = camera_move.to_lowercase();
    let zoom_expr = if move_lower.contains("zoom out") || move_lower.contains("pull back") {
        format!("if(eq(on,1),1.15,max(1.0,zoom-0.15/{total_frames}))")
    } else {
        format!("min(1.15,zoom+0.15/{total_frames})")
    };
    let x_expr = if move_lower.contains("pan right") {
        format!("(iw-iw/zoom)*on/{total_frames}")
    } else if move_lower.contains("pan left") {
        format!("(iw-iw/zoom)*(1-on/{total_frames})")
    } else {
        "iw/2-(iw/zoom/2)".to_string()
    };

    let vf = format!(
        "scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},zoompan=z='{zoom_expr}':x='{x_expr}':y='ih/2-(ih/zoom/2)':d={total_frames}:s={w}x{h}:fps={fps},format=yuv420p",
        w = width,
        h = height,
    );

    vec![
        "-y".into(),
        "-loop".into(),
        "1".into(),
        "-i".into(),
        image.to_string_lossy().into_owned(),
        "-vf".into(),
        vf,
        "-t".into(),
        format!("{:.2}", duration_secs.max(0.5)),
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-movflags".into(),
        "+faststart".into(),
        output.to_string_lossy().into_owned(),
    ]
}

/// Stage 5 helper: Assemble clips, optional audio track, and optional SRT captions into a
/// web-ready MP4 (`-movflags +faststart`) via external `ffmpeg` subprocess.
pub fn build_final_assembly_ffmpeg_args(
    concat_list_file: &Path,
    audio_track: Option<&Path>,
    subtitles_srt: Option<&Path>,
    output_mp4: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-y".into(),
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
        concat_list_file.to_string_lossy().into_owned(),
    ];

    if let Some(audio) = audio_track {
        args.extend(["-i".into(), audio.to_string_lossy().into_owned()]);
    }

    if let Some(srt) = subtitles_srt {
        args.extend(["-vf".into(), format!("subtitles={}", srt.to_string_lossy())]);
    }

    args.extend([
        "-c:v".into(),
        "libx264".into(),
        "-profile:v".into(),
        "high".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "128k".into(),
        "-ar".into(),
        "48000".into(),
        "-movflags".into(),
        "+faststart".into(),
        output_mp4.to_string_lossy().into_owned(),
    ]);
    args
}

/// Detect an optional user-installed Remotion skill (Quel never bundles Remotion).
pub fn detect_optional_remotion_skill(workspace_root: &Path) -> Option<PathBuf> {
    let candidates = [
        workspace_root.join(".agents/skills/remotion"),
        workspace_root.join("skills/remotion"),
    ];
    candidates
        .into_iter()
        .find(|p| p.join("SKILL.md").is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest() -> StoryboardManifest {
        StoryboardManifest {
            version: 1,
            project_id: "quel-launch-01".into(),
            title: "Quel Launch Teaser".into(),
            stage: PipelineStage::DirectorLocked,
            visual_bible: VisualBible {
                style_prompt: "Graphite dark studio, warm amber rim lighting, 35mm anamorphic"
                    .into(),
                color_palette: vec!["#141518".into(), "#FFBD4E".into(), "#E6E8EC".into()],
                style_bible_frame: Some(PathBuf::from("bible/style_frame.png")),
                characters: vec![CharacterLock {
                    character_id: "char_founder".into(),
                    name: "Bilal".into(),
                    dna: CharacterDna {
                        age_and_build: "Late 20s engineer".into(),
                        hair_and_face: "Short dark hair, trimmed beard".into(),
                        wardrobe: "Matte black hoodie".into(),
                        lighting_notes: "Soft key + amber rim".into(),
                        voice_ref_wav: Some(PathBuf::from("bible/voice_ref.wav")),
                    },
                    turnaround_sheet_path: Some(PathBuf::from("bible/char_founder_3view.png")),
                    locked: true,
                }],
                scene_plates: vec![ScenePlate {
                    location_id: "loc_desk".into(),
                    description: "Minimalist Linux desk with ultrawide terminal".into(),
                    plate_path: Some(PathBuf::from("bible/loc_desk_plate.png")),
                    locked: true,
                }],
            },
            shots: vec![
                LockedShot {
                    shot_id: "shot_01".into(),
                    duration_secs: 4.0,
                    camera_move: "slow dolly in".into(),
                    character_ids: vec!["char_founder".into()],
                    location_id: "loc_desk".into(),
                    dialogue_tts: Some("Zero idle CPU. Twenty AI agents.".into()),
                    motion_class: MotionClass::ARoll,
                    prompt: "Founder explains Quel TUI at desk".into(),
                    keyframe_path: Some(PathBuf::from("keyframes/shot_01.png")),
                    vision_audit_score: None,
                    vision_audit_notes: None,
                    regeneration_count: 0,
                    clip_path: None,
                    approved: false,
                },
                LockedShot {
                    shot_id: "shot_02".into(),
                    duration_secs: 3.0,
                    camera_move: "pan right".into(),
                    character_ids: vec![],
                    location_id: "loc_desk".into(),
                    dialogue_tts: None,
                    motion_class: MotionClass::BRoll,
                    prompt: "Crisp close-up of Quel terminal benchmark chart".into(),
                    keyframe_path: Some(PathBuf::from("keyframes/shot_02.png")),
                    vision_audit_score: None,
                    vision_audit_notes: None,
                    regeneration_count: 0,
                    clip_path: None,
                    approved: false,
                },
            ],
            assembly: AssemblySpec {
                width: 1920,
                height: 1080,
                fps: 30,
                audio_track_path: Some(PathBuf::from("audio/narration.wav")),
                subtitles_srt_path: Some(PathBuf::from("audio/captions.srt")),
                output_mp4_path: PathBuf::from("out/final_reel.mp4"),
                remotion_skill_dir: None,
            },
        }
    }

    #[test]
    fn enforces_visual_bible_lock_vision_audit_gate_and_ab_roll_routing() {
        let mut m = sample_manifest();
        // Stage 2 -> Stage 3 conditioning includes Style Bible + Character Sheet + Scene Plate
        let cond = m
            .build_keyframe_conditioning("shot_01")
            .expect("locked bible");
        assert_eq!(cond.reference_images.len(), 3);

        // Stage 3 audit gate: < 70 triggers regeneration
        let v1 = m.apply_vision_audit("shot_01", 62, "face drifted").unwrap();
        assert_eq!(
            v1,
            VisionAuditVerdict::Regenerate {
                score: 62,
                attempt: 1
            }
        );
        assert!(m.route_shot_motion("shot_01", Path::new("clips")).is_err());

        // >= 70 approves shot
        let v2 = m
            .apply_vision_audit("shot_01", 88, "consistent identity")
            .unwrap();
        assert_eq!(v2, VisionAuditVerdict::Approved { score: 88 });
        let _ = m.apply_vision_audit("shot_02", 91, "sharp UI").unwrap();
        assert_eq!(m.stage, PipelineStage::KeyframesAudited);

        // Stage 4 routing: A-roll -> I2V anchored on exact keyframe; B-roll -> ffmpeg Ken Burns
        let r1 = m.route_shot_motion("shot_01", Path::new("clips")).unwrap();
        assert!(matches!(
            r1,
            ShotRenderRoute::ImageToVideo { anchor_frame_1, .. }
                if anchor_frame_1 == Path::new("keyframes/shot_01.png")
        ));
        let r2 = m.route_shot_motion("shot_02", Path::new("clips")).unwrap();
        match r2 {
            ShotRenderRoute::FfmpegKenBurns { ffmpeg_args, .. } => {
                assert!(ffmpeg_args.iter().any(|a| a.contains("zoompan=")));
                assert!(ffmpeg_args.contains(&"+faststart".to_string()));
            }
            _ => panic!("B-roll must route to free ffmpeg Ken Burns"),
        }

        // Stage 5 assembly enforces +faststart
        let asm = build_final_assembly_ffmpeg_args(
            Path::new("clips/concat.txt"),
            Some(Path::new("audio/narration.wav")),
            Some(Path::new("audio/captions.srt")),
            Path::new("out/final_reel.mp4"),
        );
        assert!(asm.contains(&"+faststart".to_string()));
        assert!(asm.iter().any(|a| a.contains("subtitles=")));
    }
}
