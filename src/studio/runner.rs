use crate::studio::project::{ExportArtifact, SafeZone, StudioProject, validate_studio_path};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Debug, Clone, PartialEq)]
pub struct CaptionBeat {
    pub start_secs: f32,
    pub end_secs: f32,
    pub text: String,
}

/// Format seconds into ASS timestamp `H:MM:SS.cc`.
pub fn format_ass_time(secs: f32) -> String {
    let total_cs = (secs.max(0.0) * 100.0).round() as u64;
    let cs = total_cs % 100;
    let total_s = total_cs / 100;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;
    format!("{h}:{m:02}:{s:02}.{cs:02}")
}

/// Compile `.ass` karaoke subtitles respecting 9:16 (420px bottom safe zone) and 16:9 margins.
pub fn compile_karaoke_ass(
    beats: &[CaptionBeat],
    is_portrait_9x16: bool,
    safe_zone: &SafeZone,
    font_name: &str,
) -> String {
    let (play_res_x, play_res_y, font_size) = if is_portrait_9x16 {
        (1080, 1920, 64)
    } else {
        (1920, 1080, 52)
    };
    let mut out = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {play_res_x}\nPlayResY: {play_res_y}\nWrapStyle: 2\n\n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Karaoke,{font_name},{font_size},&H004EBDFF,&H00ECE8E6,&H00181514,&H80141518,1,0,0,0,100,100,0,0,1,4,0,2,{ml},{mr},{mv},1\n\n\
         [Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        ml = safe_zone.left_px,
        mr = safe_zone.right_px,
        mv = safe_zone.bottom_px,
    );

    for beat in beats {
        let dur_cs = ((beat.end_secs - beat.start_secs).max(0.2) * 100.0).round() as u64;
        let words: Vec<&str> = beat.text.split_whitespace().collect();
        let per_word_cs = if words.is_empty() {
            dur_cs
        } else {
            (dur_cs / words.len() as u64).max(10)
        };
        let karaoke_line: String = words
            .iter()
            .map(|w| format!("{{\\k{per_word_cs}}}{w}"))
            .collect::<Vec<_>>()
            .join(" ");
        out.push_str(&format!(
            "Dialogue: 0,{},{},Karaoke,,0,0,0,,{}\n",
            format_ass_time(beat.start_secs),
            format_ass_time(beat.end_secs),
            karaoke_line
        ));
    }
    out
}

/// Parse simple WebVTT (`HH:MM:SS.mmm --> HH:MM:SS.mmm` or `MM:SS.mmm --> MM:SS.mmm`) into `CaptionBeat`s.
pub fn parse_vtt_to_beats(vtt: &str) -> Vec<CaptionBeat> {
    let mut beats = Vec::new();
    let lines: Vec<&str> = vtt.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        if let Some((start_s, end_s)) = line.split_once("-->")
            && let (Some(start), Some(end)) = (
                parse_vtt_timestamp(start_s.trim()),
                parse_vtt_timestamp(end_s.split_whitespace().next().unwrap_or("")),
            )
        {
            i += 1;
            let mut text_parts = Vec::new();
            while i < lines.len() && !lines[i].trim().is_empty() {
                text_parts.push(lines[i].trim());
                i += 1;
            }
            let text = text_parts.join(" ");
            if !text.is_empty() {
                beats.push(CaptionBeat {
                    start_secs: start,
                    end_secs: end,
                    text,
                });
            }
        }
        i += 1;
    }
    beats
}

fn parse_vtt_timestamp(raw: &str) -> Option<f32> {
    let parts: Vec<&str> = raw.split(':').collect();
    match parts.as_slice() {
        [m, s] => Some(m.parse::<f32>().ok()? * 60.0 + s.parse::<f32>().ok()?),
        [h, m, s] => Some(
            h.parse::<f32>().ok()? * 3600.0
                + m.parse::<f32>().ok()? * 60.0
                + s.parse::<f32>().ok()?,
        ),
        _ => None,
    }
}

/// Escape a file path for FFmpeg's `ass='<path>'` filtergraph syntax.
pub fn escape_ffmpeg_filter_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '\\' | ':' | '\'' | '[' | ']' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Build external `ffmpeg` CLI arguments for dual-aspect (16:9 or 9:16) MP4 export.
/// Enforces `-threads 2`, `-movflags +faststart`, `-g 60`, `yuv420p`, optional `h264_vaapi`.
pub fn build_dual_export_ffmpeg_args(
    input_video: &Path,
    audio_wav: Option<&Path>,
    captions_ass: Option<&Path>,
    output_mp4: &Path,
    is_portrait_9x16: bool,
    use_vaapi: bool,
) -> Vec<String> {
    let (w, h) = if is_portrait_9x16 {
        (1080, 1920)
    } else {
        (1920, 1080)
    };
    let mut args = vec!["-y".into(), "-threads".into(), "2".into()];
    if use_vaapi {
        args.extend(["-vaapi_device".into(), "/dev/dri/renderD128".into()]);
    }
    args.extend(["-i".into(), input_video.to_string_lossy().into_owned()]);
    if let Some(wav) = audio_wav {
        args.extend(["-i".into(), wav.to_string_lossy().into_owned()]);
    }

    let mut vf = format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}");
    if let Some(ass) = captions_ass {
        let escaped = escape_ffmpeg_filter_path(ass);
        vf.push_str(&format!(",ass='{escaped}'"));
    }
    if use_vaapi {
        vf.push_str(",format=nv12,hwupload");
        args.extend(["-vf".into(), vf, "-c:v".into(), "h264_vaapi".into()]);
    } else {
        args.extend([
            "-vf".into(),
            vf,
            "-c:v".into(),
            "libx264".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
        ]);
    }
    args.extend([
        "-g".into(),
        "60".into(),
        "-movflags".into(),
        "+faststart".into(),
        "-c:a".into(),
        "aac".into(),
        "-ar".into(),
        "48000".into(),
        "-b:a".into(),
        "128k".into(),
        output_mp4.to_string_lossy().into_owned(),
    ]);
    args
}

/// Build external `ffmpeg` CLI arguments to extract a single PNG keyframe (max 960x540 for TUI preview).
pub fn build_keyframe_ffmpeg_args(input_mp4: &Path, output_png: &Path) -> Vec<String> {
    vec![
        "-y".into(),
        "-threads".into(),
        "2".into(),
        "-i".into(),
        input_mp4.to_string_lossy().into_owned(),
        "-frames:v".into(),
        "1".into(),
        "-vf".into(),
        "scale='min(960,iw)':'min(540,ih)':force_original_aspect_ratio=decrease".into(),
        output_png.to_string_lossy().into_owned(),
    ]
}

/// Quel Host Studio Runner — executes external CLIs (`ffmpeg`, `kokoro`/`edge-tts`, `vhs`)
/// strictly after canonical path validation and `/approve` budget gating.
pub struct HostStudioRunner;

impl HostStudioRunner {
    /// Enforce `/approve` cost gating before any paid render job runs.
    pub fn assert_budget_approved(project: &StudioProject) -> Result<()> {
        let est = project.total_est_cost_usd();
        if est > 0.0 && est > project.approved_budget_usd {
            bail!(
                "Estimated studio cost (${est:.2}) exceeds approved budget (${:.2}); approve in `/approve` first",
                project.approved_budget_usd
            );
        }
        Ok(())
    }

    /// Synthesize per-beat TTS WAV + `.vtt` via external `kokoro-tts` or `edge-tts`.
    pub async fn synthesize_beat_tts(
        worktree: &Path,
        project: &StudioProject,
        text: &str,
        rel_wav: &Path,
        rel_vtt: &Path,
    ) -> Result<(PathBuf, PathBuf)> {
        let wav_path = validate_studio_path(worktree, &project.bot_handle, &project.slug, rel_wav)?;
        let vtt_path = validate_studio_path(worktree, &project.bot_handle, &project.slug, rel_vtt)?;
        if let Some(p) = wav_path.parent() {
            tokio::fs::create_dir_all(p).await?;
        }

        if let Some(kokoro) = crate::runtime::find_in_path("kokoro-tts") {
            let out = Command::new(kokoro)
                .args([
                    "--text",
                    text,
                    "--voice",
                    &project.bible.voice_profile.voice_id,
                    "--output",
                    &wav_path.to_string_lossy(),
                ])
                .output()
                .await
                .context("failed spawning kokoro-tts")?;
            if out.status.success() {
                let fallback_vtt = format!("WEBVTT\n\n00:00.000 --> 00:04.000\n{text}\n");
                tokio::fs::write(&vtt_path, fallback_vtt).await?;
                return Ok((wav_path, vtt_path));
            }
        }

        if let Some(edge) = crate::runtime::find_in_path("edge-tts") {
            let voice = if project.bible.voice_profile.voice_id.contains("Neural") {
                project.bible.voice_profile.voice_id.as_str()
            } else {
                "en-US-AndrewNeural"
            };
            let out = Command::new(edge)
                .args([
                    "--voice",
                    voice,
                    "--text",
                    text,
                    "--write-media",
                    &wav_path.to_string_lossy(),
                    "--write-subtitles",
                    &vtt_path.to_string_lossy(),
                ])
                .output()
                .await
                .context("failed spawning edge-tts")?;
            if out.status.success() {
                return Ok((wav_path, vtt_path));
            }
        }

        bail!("Neither `kokoro-tts` nor `edge-tts` is installed on PATH")
    }

    /// Build the least-privilege Warden policy for running `vhs` on a `.tape` file:
    /// read-only worktree, scoped studio write dir, and zero network egress (`allow_hosts: []`).
    pub fn build_vhs_warden_policy(
        vhs_bin: &Path,
        worktree: &Path,
        studio_dir: &Path,
        tape_path: &Path,
    ) -> crate::security::WardenPolicySpec {
        let real_vhs = std::fs::canonicalize(vhs_bin).unwrap_or_else(|_| vhs_bin.to_path_buf());
        let mut read_paths = vec![
            worktree.to_path_buf(),
            PathBuf::from("/bin"),
            PathBuf::from("/sbin"),
            PathBuf::from("/usr"),
            PathBuf::from("/etc/fonts"),
        ];
        if let Some(parent) = real_vhs.parent() {
            read_paths.push(parent.to_path_buf());
        }
        let mut spec = crate::security::WardenPolicySpec {
            command: vec![
                real_vhs.to_string_lossy().into_owned(),
                tape_path.to_string_lossy().into_owned(),
            ],
            read_paths,
            write_paths: vec![studio_dir.to_path_buf()],
            mask_secrets: true,
            mask_paths: Vec::new(),
            allow_hosts: Vec::new(),
            allow_env: vec!["PATH".into(), "HOME".into(), "TERM".into()],
            run_shell: false,
            memory_mb: 1024,
            timeout_s: 180,
        };
        spec.sanitize_mount_paths();
        spec
    }

    /// Execute a deterministic `vhs` `.tape` file strictly inside Warden (read-only worktree,
    /// scoped studio write dir, no network egress).
    pub async fn run_vhs_tape(
        worktree: &Path,
        project: &StudioProject,
        rel_tape: &Path,
    ) -> Result<PathBuf> {
        Self::assert_budget_approved(project)?;
        let tape_path =
            validate_studio_path(worktree, &project.bot_handle, &project.slug, rel_tape)?;
        let Some(vhs) = crate::runtime::find_in_path("vhs") else {
            bail!("`vhs` CLI not found in PATH");
        };
        let cwd = project.project_dir(worktree);
        tokio::fs::create_dir_all(&cwd).await?;
        let spec = Self::build_vhs_warden_policy(&vhs, worktree, &cwd, &tape_path);
        let run_id = format!("studio-vhs-{}", uuid::Uuid::new_v4());
        let res = crate::security::WardenRunner::default_runner()
            .run_sandboxed(&run_id, &spec)
            .await
            .map_err(|e| anyhow::anyhow!("vhs sandbox execution failed: {e}"))?;
        if res.exit_code != 0 {
            bail!(
                "vhs tape failed (exit {}): {}",
                res.exit_code,
                res.stderr.trim()
            );
        }
        Ok(tape_path.with_extension("mp4"))
    }

    /// Render BOTH 16:9 (YouTube/X) and 9:16 (Reels/Shorts) MP4s + 1-frame PNG keyframes.
    pub async fn render_dual_exports(
        worktree: &Path,
        project: &StudioProject,
        rel_input_video: &Path,
        rel_audio_wav: Option<&Path>,
        beats: &[CaptionBeat],
        use_vaapi: bool,
    ) -> Result<Vec<ExportArtifact>> {
        Self::assert_budget_approved(project)?;
        let input_video = validate_studio_path(
            worktree,
            &project.bot_handle,
            &project.slug,
            rel_input_video,
        )?;
        let audio_wav = match rel_audio_wav {
            Some(p) => Some(validate_studio_path(
                worktree,
                &project.bot_handle,
                &project.slug,
                p,
            )?),
            None => None,
        };
        let Some(ffmpeg) = crate::runtime::find_in_path("ffmpeg") else {
            bail!("external `ffmpeg` CLI not found in PATH");
        };

        let font = project
            .bible
            .fonts
            .first()
            .map(String::as_str)
            .unwrap_or("JetBrains Mono");
        let total_dur: f32 = project.shots.iter().map(|s| s.duration_secs).sum();
        let mut artifacts = Vec::new();

        for (aspect, is_portrait, safe_zone) in [
            ("16:9", false, &project.bible.safe_zone_16x9),
            ("9:16", true, &project.bible.safe_zone_9x16),
        ] {
            let tag = if is_portrait { "9x16" } else { "16x9" };
            let ass_path = validate_studio_path(
                worktree,
                &project.bot_handle,
                &project.slug,
                Path::new(&format!("exports/captions-{tag}.ass")),
            )?;
            let mp4_path = validate_studio_path(
                worktree,
                &project.bot_handle,
                &project.slug,
                Path::new(&format!("exports/{}-{tag}.mp4", project.slug)),
            )?;
            let png_path = validate_studio_path(
                worktree,
                &project.bot_handle,
                &project.slug,
                Path::new(&format!("exports/{}-{tag}-keyframe.png", project.slug)),
            )?;
            if let Some(p) = mp4_path.parent() {
                tokio::fs::create_dir_all(p).await?;
            }

            let ass_body = compile_karaoke_ass(beats, is_portrait, safe_zone, font);
            tokio::fs::write(&ass_path, ass_body).await?;

            let args = build_dual_export_ffmpeg_args(
                &input_video,
                audio_wav.as_deref(),
                Some(&ass_path),
                &mp4_path,
                is_portrait,
                use_vaapi,
            );
            let out = Command::new(&ffmpeg)
                .args(&args)
                .output()
                .await
                .context("failed spawning ffmpeg")?;
            if !out.status.success() {
                bail!(
                    "ffmpeg {aspect} export failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }

            let kf_args = build_keyframe_ffmpeg_args(&mp4_path, &png_path);
            let _ = Command::new(&ffmpeg).args(&kf_args).output().await;

            artifacts.push(ExportArtifact {
                aspect: aspect.into(),
                mp4_path,
                keyframe_png: png_path,
                captions_ass: ass_path,
                duration_secs: total_dur,
            });
        }

        Ok(artifacts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_karaoke_ass_with_9x16_420px_safe_zone_and_parses_vtt() {
        let vtt = "WEBVTT\n\n00:00.000 --> 00:02.500\nZero idle CPU\n\n00:02.500 --> 00:05.000\nShip faster with Quel\n";
        let beats = parse_vtt_to_beats(vtt);
        assert_eq!(beats.len(), 2);
        assert_eq!(beats[0].text, "Zero idle CPU");

        let ass_9x16 =
            compile_karaoke_ass(&beats, true, &SafeZone::portrait_9x16(), "JetBrains Mono");
        assert!(ass_9x16.contains("PlayResX: 1080"));
        assert!(ass_9x16.contains("PlayResY: 1920"));
        assert!(ass_9x16.contains(",420,1"));
        assert!(ass_9x16.contains("{\\k"));

        let args = build_dual_export_ffmpeg_args(
            Path::new("in.mp4"),
            Some(Path::new("vo.wav")),
            Some(Path::new("cap.ass")),
            Path::new("out-9x16.mp4"),
            true,
            false,
        );
        assert!(args.windows(2).any(|w| w == ["-threads", "2"]));
        assert!(args.windows(2).any(|w| w == ["-movflags", "+faststart"]));
        assert!(args.windows(2).any(|w| w == ["-g", "60"]));
        assert!(args.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
    }

    #[test]
    fn host_runner_enforces_budget_approval_gate() {
        let mut proj = StudioProject::new("@marketing", "paid-ad");
        proj.shots[0].est_cost_usd = 1.50;
        proj.approved_budget_usd = 0.0;
        assert!(HostStudioRunner::assert_budget_approved(&proj).is_err());

        proj.approved_budget_usd = 2.0;
        assert!(HostStudioRunner::assert_budget_approved(&proj).is_ok());
    }

    #[test]
    fn ffmpeg_filter_path_escapes_special_chars_and_vhs_policy_is_sandboxed() {
        let escaped = escape_ffmpeg_filter_path(Path::new("/tmp/a:b'c[1]\\d.ass"));
        assert_eq!(escaped, "/tmp/a\\:b\\'c\\[1\\]\\\\d.ass");

        let wt = std::env::temp_dir().join(format!("quel-vhs-wt-{}", uuid::Uuid::new_v4()));
        let studio_dir = wt.join("studio/demo");
        std::fs::create_dir_all(&studio_dir).unwrap();
        let policy = HostStudioRunner::build_vhs_warden_policy(
            Path::new("/usr/bin/env"),
            &wt,
            &studio_dir,
            &studio_dir.join("demo.tape"),
        );
        assert!(
            policy.allow_hosts.is_empty(),
            "vhs must have zero network egress"
        );
        assert!(!policy.run_shell);
        assert_eq!(policy.write_paths.len(), 1);
        let _ = std::fs::remove_dir_all(&wt);
    }
}
