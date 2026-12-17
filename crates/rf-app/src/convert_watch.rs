//! Watched folders (Settings › Context menu › Converter; Filee's watch folders, for the converter of our own, 2026-12-17): a picture
//! that appears in one of these folders is converted to the folder's format by itself, put where Settings put converted files, and
//! listed in the recent conversions. Off until the user adds a folder; only the main process watches.
//!
//! What is converted: a picture new to the folder since the watch began (never the ones already there), not of the target format
//! already (so a result written beside it does not start another), once its size has stopped changing (a download or a copy still
//! being written is waited for). Pictures only: the light family, done in this process, while video and audio take minutes in a
//! helper each.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rf_convert::{PictureFormat, PictureOptions};

use crate::convert_output::Rule;
use crate::settings::{Settings, WatchFolder};

struct Watching {
    folder: PathBuf,
    format: PictureFormat,
    _watch: rf_win::watch::DirWatch,
}

/// The folders watched now.
static WATCHES: Mutex<Vec<Watching>> = Mutex::new(Vec::new());

/// The folders and formats `list` asks for that can be watched (a folder that is there, a format the converter writes), each folder
/// once.
pub fn wanted(list: &[WatchFolder]) -> Vec<(PathBuf, PictureFormat)> {
    let mut out: Vec<(PathBuf, PictureFormat)> = Vec::new();
    for w in list {
        let folder = PathBuf::from(w.folder.trim());
        let Some(format) = PictureFormat::of_ext(&w.format.to_ascii_lowercase()) else { continue };
        if folder.as_os_str().is_empty() || out.iter().any(|(f, _)| f.as_os_str().eq_ignore_ascii_case(folder.as_os_str())) {
            continue;
        }
        out.push((folder, format));
    }
    out
}

/// Whether a new file `name` in a folder watched for `format` is converted: a picture, not of `format` already, not a hidden
/// partial file.
pub fn takes(name: &str, format: PictureFormat) -> bool {
    let ext = rf_convert::ext_of(Path::new(name));
    !name.starts_with('.') && !name.starts_with("~$") && rf_convert::is_picture(&ext) && PictureFormat::of_ext(&ext) != Some(format)
}

/// Watches the folders `s` asks for and stops the others. Called at start (`activate_main_services`) and when the list changes in
/// Settings. Listing a folder and starting its watch touch the disk: on a background thread.
pub fn sync(s: &Settings) {
    let wanted = wanted(&s.convert_watch);
    let rule = Rule::from_settings(s);
    std::thread::Builder::new()
        .name("convert-watch".into())
        .spawn(move || {
            let mut watches = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
            watches.retain(|w| wanted.iter().any(|(f, fmt)| *f == w.folder && *fmt == w.format));
            for (folder, format) in wanted {
                if watches.iter().any(|w| w.folder == folder) {
                    continue;
                }
                match start(&folder, format, rule.clone()) {
                    Ok(watch) => watches.push(Watching { folder, format, _watch: watch }),
                    Err(e) => log::warn!("convert watch: {} cannot be watched: {e:#}", folder.display()),
                }
            }
        })
        .ok();
}

fn names_in(folder: &Path) -> HashSet<String> {
    std::fs::read_dir(folder).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
}

fn start(folder: &Path, format: PictureFormat, rule: Rule) -> anyhow::Result<rf_win::watch::DirWatch> {
    anyhow::ensure!(folder.is_dir(), "not a folder");
    // what is there now is never converted: only what comes after
    let seen = Arc::new(Mutex::new(names_in(folder)));
    let dir = folder.to_path_buf();
    rf_win::watch::watch_dir_changes(folder, Duration::from_millis(800), move |changes| {
        let names: Vec<String> = if changes.rescan { names_in(&dir).into_iter().collect() } else { changes.names };
        let fresh: Vec<PathBuf> = {
            let mut seen = seen.lock().unwrap_or_else(|e| e.into_inner());
            names.into_iter().filter(|n| takes(n, format) && seen.insert(n.clone())).map(|n| dir.join(n)).filter(|p| p.is_file()).collect()
        };
        if fresh.is_empty() {
            return;
        }
        // (off the watcher's thread: a conversion takes a moment, and the next changes must still be heard)
        let rule = rule.clone();
        let seen = seen.clone();
        std::thread::spawn(move || {
            for source in fresh {
                if !settled(&source) {
                    // (gone, or still growing after a long wait: heard again when it changes)
                    if let Some(n) = source.file_name() {
                        seen.lock().unwrap_or_else(|e| e.into_inner()).remove(&n.to_string_lossy().into_owned());
                    }
                    continue;
                }
                let made = crate::convert_cli::menu_picture(&source, format, &PictureOptions::default());
                match crate::convert_output::finish_one(&source, made, &rule, true) {
                    Ok(Some(p)) => {
                        // (the result, if it stays in the watched folder, is not taken as new)
                        if let Some(n) = p.file_name() {
                            seen.lock().unwrap_or_else(|e| e.into_inner()).insert(n.to_string_lossy().into_owned());
                        }
                        log::info!("convert watch: {} → {}", source.display(), p.display());
                    }
                    Ok(None) => {}
                    Err(e) => log::warn!("convert watch: {}: {e:#}", source.display()),
                }
            }
        });
    })
}

/// Waits until `path`'s size has stayed the same for a moment (a file still being copied or downloaded grows), at most about half a
/// minute. False when it went away or never stopped growing.
fn settled(path: &Path) -> bool {
    let size = |p: &Path| std::fs::metadata(p).ok().map(|m| m.len());
    let Some(mut last) = size(path) else { return false };
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(1000));
        let Some(now) = size(path) else { return false };
        if now == last && now > 0 {
            return true;
        }
        last = now;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_picture_is_taken_unless_it_is_the_target_format_already() {
        assert!(takes("IMG_001.png", PictureFormat::Jpeg));
        assert!(takes("scan.TIFF", PictureFormat::Webp));
        assert!(!takes("photo.jpg", PictureFormat::Jpeg), "a result written beside it");
        assert!(!takes("photo.jpeg", PictureFormat::Jpeg));
        assert!(!takes("notes.txt", PictureFormat::Jpeg));
        assert!(!takes("~$draft.png", PictureFormat::Jpeg));
    }

    #[test]
    fn each_folder_is_watched_once_and_a_bad_entry_is_left_out() {
        let w = |folder: &str, format: &str| WatchFolder { folder: folder.into(), format: format.into() };
        let got = wanted(&[w(r"C:\In", "jpg"), w(r"c:\in", "png"), w("", "jpg"), w(r"C:\Other", "nope"), w(r"C:\Web", "webp")]);
        assert_eq!(got, vec![(PathBuf::from(r"C:\In"), PictureFormat::Jpeg), (PathBuf::from(r"C:\Web"), PictureFormat::Webp)]);
    }
}
