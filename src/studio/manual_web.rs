use crate::studio::NanoBananaResult;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// Imported media record from the local drop folder watcher.
#[derive(Debug, Clone)]
pub struct MediaInboxImport {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub is_clip: bool,
}

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "svg"];
const CLIP_EXTS: &[&str] = &["mp4", "mov", "webm", "mkv"];

fn ext_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

/// Build the exact text copied to the clipboard for the Manual Web Pack flow.
pub fn manual_web_pack_text(prompt: &str, reference_images: &[PathBuf], inbox_dir: &Path) -> String {
    let mut out = String::new();
    out.push_str("QUEL MANUAL SHOTS\n");
    out.push_str("====================\n\n");
    out.push_str("Final prompt:\n");
    out.push_str(prompt.trim());
    out.push_str("\n\nReference assets:\n");
    if reference_images.is_empty() {
        out.push_str("- (none)\n");
    } else {
        for path in reference_images {
            out.push_str(&format!("- {}\n", path.display()));
        }
    }
    out.push_str("\nDrop downloaded images or clips into:\n");
    out.push_str(&format!("- {}\n", inbox_dir.display()));
    out.push_str("\nQuel watches this folder and imports every image/clip into .quel/media/.\n");
    out
}

fn unique_destination(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("media");
    let ext = Path::new(name).extension().and_then(|e| e.to_str());
    for i in 1..10_000 {
        let next = match ext {
            Some(ext) => dir.join(format!("{stem}-{i}.{ext}")),
            None => dir.join(format!("{stem}-{i}")),
        };
        if !next.exists() {
            return next;
        }
    }
    candidate
}

/// Scan the local drop folders (`.quel/media_inbox/` and `shots/`) and import
/// any image or clip into the project media folders. Files in
/// `.quel/media_inbox/` move out of the inbox; files in `shots/` are copied so
/// video assembly can keep using the original drop folder.
pub fn import_media_inbox(project_dir: &Path) -> Vec<MediaInboxImport> {
    let mut imported = Vec::new();
    let images_dir = project_dir.join(".quel/media/images");
    let clips_dir = project_dir.join(".quel/media/clips");
    let inbox_dir = project_dir.join(".quel/media_inbox");
    let shots_dir = project_dir.join("shots");

    let _ = std::fs::create_dir_all(&images_dir);
    let _ = std::fs::create_dir_all(&clips_dir);

    let scan = |dir: &Path, move_out: bool, imported: &mut Vec<MediaInboxImport>| {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for src in files {
            let Some(ext) = ext_lower(&src) else {
                continue;
            };
            let is_clip = CLIP_EXTS.contains(&ext.as_str());
            let is_image = IMAGE_EXTS.contains(&ext.as_str());
            if !is_clip && !is_image {
                continue;
            }
            // Avoid re-copying files that already live inside the project media dir.
            if src.starts_with(&images_dir) || src.starts_with(&clips_dir) {
                continue;
            }
            let dest_dir = if is_clip { &clips_dir } else { &images_dir };
            let Some(name) = src.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            // Copy-only scans (shots/) stay idempotent: skip names already imported.
            if !move_out && dest_dir.join(name).exists() {
                continue;
            }
            let dest = unique_destination(dest_dir, name);
            let ok = if move_out {
                std::fs::rename(&src, &dest).or_else(|_| {
                    std::fs::copy(&src, &dest).map(|_| ()).and_then(|_| std::fs::remove_file(&src))
                })
            } else {
                std::fs::copy(&src, &dest).map(|_| ())
            };
            if ok.is_ok() {
                imported.push(MediaInboxImport {
                    source: src,
                    destination: dest,
                    is_clip,
                });
            }
        }
    };

    scan(&inbox_dir, true, &mut imported);
    scan(&shots_dir, false, &mut imported);
    imported
}

/// Manual Web Pack ($0) fallback: copies the finalized prompt + reference asset
/// paths to the clipboard, optionally opens the user's chosen web URL, writes a
/// pack note, and imports any media already dropped in `.quel/media_inbox/`.
/// No web scraping, no DOM auto-pasting, no silent fallback provider.
pub fn create_manual_web_pack(
    prompt: &str,
    reference_images: &[PathBuf],
    project_dir: &Path,
    out_dir: &Path,
    open_url: Option<&str>,
) -> Result<NanoBananaResult> {
    let inbox_dir = project_dir.join(".quel/media_inbox");
    std::fs::create_dir_all(&inbox_dir)
        .with_context(|| format!("failed creating inbox {}", inbox_dir.display()))?;
    std::fs::create_dir_all(out_dir)?;

    let pack_text = manual_web_pack_text(prompt, reference_images, &inbox_dir);
    let slug = prompt
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(24)
        .collect::<String>()
        .to_lowercase();
    let slug = if slug.is_empty() { "prompt".to_string() } else { slug };
    let id = uuid::Uuid::new_v4().simple().to_string();
    let pack_path = out_dir.join(format!("web-pack-{slug}-{}.txt", &id[..8]));
    std::fs::write(&pack_path, &pack_text)
        .with_context(|| format!("failed writing {}", pack_path.display()))?;

    let clipboard_copied = match arboard::Clipboard::new() {
        Ok(mut clipboard) => clipboard.set_text(&pack_text).is_ok(),
        Err(_) => false,
    };

    let mut url_note = String::new();
    if let Some(url) = open_url.map(str::trim).filter(|u| !u.is_empty()) {
        let browser_opened = webbrowser::open(url).is_ok();
        url_note = format!(" Opened {url}: {browser_opened}.");
    }

    let imported = import_media_inbox(project_dir);
    let imported_note = if imported.is_empty() {
        "No files in the inbox yet.".to_string()
    } else {
        format!(
            "Imported {} dropped file(s): {}",
            imported.len(),
            imported
                .iter()
                .map(|i| i.destination.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };

    let caption = format!(
        "Manual Shots ($0). Prompt + {} reference path(s) {}.{url_note}\nDrop downloaded images/clips into `{}`; Quel watches it and auto-imports them into `.quel/media/images` and `.quel/media/clips`. {imported_note}\nPack saved to `{}`.",
        reference_images.len(),
        if clipboard_copied {
            "copied to the clipboard"
        } else {
            "saved in the pack file (clipboard unavailable in this session)"
        },
        inbox_dir.display(),
        pack_path.display()
    );

    Ok(NanoBananaResult {
        path: pack_path,
        model: "manual/web-pack ($0)".into(),
        caption: Some(caption),
        bytes_written: pack_text.len(),
        review: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_text_lists_prompt_refs_and_inbox() {
        let refs = vec![PathBuf::from("/tmp/ref-a.png"), PathBuf::from("/tmp/ref-b.png")];
        let text = manual_web_pack_text("A calm studio hero", &refs, Path::new("/p/.quel/media_inbox"));
        assert!(text.contains("A calm studio hero"));
        assert!(text.contains("/tmp/ref-a.png"));
        assert!(text.contains("/tmp/ref-b.png"));
        assert!(text.contains("/p/.quel/media_inbox"));
    }

    #[test]
    fn import_moves_inbox_and_copies_shots() {
        let tmp = std::env::temp_dir().join(format!("quel-inbox-{}", uuid::Uuid::new_v4()));
        let inbox = tmp.join(".quel/media_inbox");
        let shots = tmp.join("shots");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&shots).unwrap();
        std::fs::write(inbox.join("a.png"), b"png").unwrap();
        std::fs::write(shots.join("b.mp4"), b"mp4").unwrap();
        std::fs::write(shots.join("readme.txt"), b"ignore").unwrap();

        let imported = import_media_inbox(&tmp);
        assert_eq!(imported.len(), 2);
        assert!(tmp.join(".quel/media/images/a.png").exists());
        assert!(tmp.join(".quel/media/clips/b.mp4").exists());
        assert!(!inbox.join("a.png").exists(), "inbox file moves");
        assert!(shots.join("b.mp4").exists(), "shot file stays for video assembly");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
