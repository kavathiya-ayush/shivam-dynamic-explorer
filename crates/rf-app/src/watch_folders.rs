//! Watch folders (the owner, 2026-12-19): a folder whose new pictures are compressed by themselves, a copy of each going into a
//! subfolder (`Compressed\`); the originals are not touched. Windows tells DS Explorer when the folder changes (`rf_win::watch`),
//! so nothing runs while it is quiet. A picture is taken only once its size has stopped changing and no program holds it (a camera
//! or a download still writing it is waited for). Only the folder's own files are looked at, not its subfolders.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::assets::IconName as L;
use gpui_kit::*;
use parking_lot::Mutex;

use crate::settings::{WatchFolder, WatchPreset};
use crate::settings_view::{button, card, section, switch};
use crate::t;
use crate::theme::Palette;

/// The marker in the name of a compressed copy before it moves into the subfolder (it is not taken for a new picture).
const SUFFIX: &str = " (dsx-compressing)";

/// The watches that are on, kept alive by being here; and what the worker is to do.
static WATCHES: Mutex<Vec<rf_win::watch::DirWatch>> = Mutex::new(Vec::new());
static FOLDERS: Mutex<Vec<WatchFolder>> = Mutex::new(Vec::new());
static WORKER: Mutex<Option<mpsc::Sender<PathBuf>>> = Mutex::new(None);

pub(crate) fn options_of(preset: WatchPreset) -> rf_convert::compress::CompressOptions {
    use rf_convert::compress::{CompressOptions, Level};
    match preset {
        WatchPreset::Balanced => CompressOptions::default(),
        WatchPreset::Smallest => CompressOptions { level: Level::Smallest, max_side: Some(2560), ..Default::default() },
        WatchPreset::Phone => CompressOptions { format: Some(rf_convert::PictureFormat::Jpeg), max_side: Some(1920), ..Default::default() },
        WatchPreset::Under500Kb => CompressOptions { target_bytes: Some(500 * 1024), ..Default::default() },
        WatchPreset::Under1Mb => CompressOptions { target_bytes: Some(1024 * 1024), ..Default::default() },
    }
}

fn preset_name(preset: WatchPreset) -> &'static str {
    match preset {
        WatchPreset::Balanced => t!("Dengeli"),
        WatchPreset::Smallest => t!("En küçük"),
        WatchPreset::Phone => t!("Telefon ve WhatsApp için (1920 px JPEG)"),
        WatchPreset::Under500Kb => t!("500 KB altına"),
        WatchPreset::Under1Mb => t!("1 MB altına"),
    }
}

fn next_preset(preset: WatchPreset) -> WatchPreset {
    match preset {
        WatchPreset::Balanced => WatchPreset::Smallest,
        WatchPreset::Smallest => WatchPreset::Phone,
        WatchPreset::Phone => WatchPreset::Under500Kb,
        WatchPreset::Under500Kb => WatchPreset::Under1Mb,
        WatchPreset::Under1Mb => WatchPreset::Balanced,
    }
}

/// At start, and after the list changed: the watches made to match the settings.
pub fn refresh(cx: &mut App) {
    let folders: Vec<WatchFolder> = cx.global::<crate::settings::Settings>().watch_folders.iter().filter(|w| w.on).cloned().collect();
    *FOLDERS.lock() = folders.clone();
    WATCHES.lock().clear();
    if folders.is_empty() {
        return;
    }
    let tx = {
        let mut w = WORKER.lock();
        match &*w {
            Some(tx) => tx.clone(),
            None => {
                let (tx, rx) = mpsc::channel::<PathBuf>();
                let _ = std::thread::Builder::new().name("rf-watch-folders".into()).spawn(move || work(rx));
                *w = Some(tx.clone());
                tx
            }
        }
    };
    let mut watches = Vec::new();
    for f in folders {
        let (dir, t2) = (f.dir.clone(), tx.clone());
        match rf_win::watch::watch_dir(&f.dir, Duration::from_secs(2), move || {
            let _ = t2.send(dir.clone());
        }) {
            Ok(w) => watches.push(w),
            Err(e) => log::warn!("watch folder {}: {e:#}", f.dir.display()),
        }
        // (what is already there and not yet compressed is looked at once now)
        let _ = tx.send(f.dir.clone());
    }
    *WATCHES.lock() = watches;
}

/// A picture seen but not yet taken: its size and time when seen, and since when they have stayed so.
struct Seen {
    len: u64,
    modified: Option<SystemTime>,
    since: Instant,
}

/// The worker: a folder to look at arrives; pictures still being written are looked at again a few seconds later.
fn work(rx: mpsc::Receiver<PathBuf>) {
    let mut seen: HashMap<PathBuf, Seen> = HashMap::new();
    let mut done: HashSet<PathBuf> = HashSet::new();
    let mut waiting: HashSet<PathBuf> = HashSet::new();
    loop {
        let dir = match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(d) => Some(d),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let dirs: Vec<PathBuf> = match dir {
            Some(d) => vec![d],
            None => std::mem::take(&mut waiting).into_iter().collect(),
        };
        for dir in dirs {
            let Some(folder) = FOLDERS.lock().iter().find(|f| f.dir == dir).cloned() else { continue };
            if look(&folder, &mut seen, &mut done) {
                waiting.insert(dir);
            }
        }
    }
}

fn is_picture(p: &Path) -> bool {
    p.extension().is_some_and(|e| rf_core::similar::is_photo(&e.to_string_lossy()))
}

fn stem_of(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Compresses the pictures of `folder` that are new and whole; `true` when some are still being written.
fn look(folder: &WatchFolder, seen: &mut HashMap<PathBuf, Seen>, done: &mut HashSet<PathBuf>) -> bool {
    let out_dir = folder.dir.join(&folder.out);
    // the pictures already compressed (by stem: a copy may have another extension)
    let made: HashSet<String> = std::fs::read_dir(&out_dir).into_iter().flatten().flatten().map(|e| stem_of(&e.path())).collect();
    let mut still = false;
    let entries: Vec<PathBuf> = std::fs::read_dir(&folder.dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    for p in entries {
        if !p.is_file() || !is_picture(&p) || done.contains(&p) {
            continue;
        }
        let stem = stem_of(&p);
        if stem.ends_with("(dsx-compressing)") || made.contains(&stem) {
            continue;
        }
        let meta = std::fs::metadata(&p).ok();
        let (len, modified) = (meta.as_ref().map_or(0, |m| m.len()), meta.and_then(|m| m.modified().ok()));
        let entry = seen.entry(p.clone()).or_insert(Seen { len, modified, since: Instant::now() });
        if entry.len != len || entry.modified != modified {
            *entry = Seen { len, modified, since: Instant::now() };
        }
        // (whole: unchanged for two seconds, not empty, and no program writing it)
        if len == 0 || entry.since.elapsed() < Duration::from_secs(2) || in_use(&p) {
            still = true;
            continue;
        }
        seen.remove(&p);
        done.insert(p.clone());
        if let Err(e) = compress_one(&p, folder, &out_dir) {
            log::info!("watch folder: {}: {e:#}", p.display());
        }
    }
    still
}

fn in_use(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // (FILE_SHARE_READ only: a program still writing it keeps it from opening)
        std::fs::OpenOptions::new().read(true).share_mode(1).open(path).is_err()
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

fn compress_one(source: &Path, folder: &WatchFolder, out_dir: &Path) -> anyhow::Result<()> {
    let options = options_of(folder.preset);
    let made = match rf_win::convert::compress_picture(source, &options, SUFFIX) {
        Ok(m) => m,
        // (already as small as it gets: nothing to keep)
        Err(e) if e.downcast_ref::<rf_convert::compress::AlreadySmall>().is_some() => return Ok(()),
        Err(e) => return Err(e),
    };
    std::fs::create_dir_all(out_dir)?;
    let name = format!(
        "{}{}",
        source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        made.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default()
    );
    let to = crate::photo_tools::free_in(out_dir, &name, Path::new(""));
    if let Err(e) = rf_win::organize::move_no_replace(&made, &to) {
        let _ = std::fs::remove_file(&made);
        return Err(e.into());
    }
    log::info!("watch folder: {} → {}", source.display(), to.display());
    Ok(())
}

/// The section of Settings › Tools › File organizer.
pub fn section_rows(p: &Palette, cx: &mut App) -> Vec<AnyElement> {
    let list = cx.global::<crate::settings::Settings>().watch_folders.clone();
    let mut v: Vec<AnyElement> = Vec::new();
    v.push(section(p, t!("Otomatik resim sıkıştırma")));
    v.push(card(
        p,
        L::ImagePlay,
        t!("İzlenen klasörler"),
        Some(t!("Bu klasörlere gelen her resmin sıkıştırılmış bir kopyası alt klasöre yazılır; resmin kendisine dokunulmaz. Yalnızca DS Explorer açıkken çalışır.")),
        button("watch-add", p, t!("Klasör ekle…"), |_, cx| {
            crate::backup::pick_folder(t!("İzlenecek klasörü seçin"), cx, |dir, cx| {
                crate::settings::update(cx, |s| {
                    if !s.watch_folders.iter().any(|w| w.dir == dir) {
                        s.watch_folders.push(WatchFolder { dir, preset: WatchPreset::Balanced, out: t!("Sıkıştırılmış").to_string(), on: true });
                    }
                });
                refresh(cx);
            });
        }),
    ));
    for (i, w) in list.into_iter().enumerate() {
        let title = rf_core::history::display_name(&w.dir);
        let desc = format!("{} → {}", w.dir.display(), w.dir.join(&w.out).display());
        let (d1, d2, d3) = (w.dir.clone(), w.dir.clone(), w.dir.clone());
        let controls = gpui_kit::component::h_flex()
            .gap_2()
            .child(button(("watch-preset", i), p, preset_name(w.preset), move |_, cx| {
                crate::settings::update(cx, |s| {
                    if let Some(x) = s.watch_folders.iter_mut().find(|x| x.dir == d1) {
                        x.preset = next_preset(x.preset);
                    }
                });
                refresh(cx);
            }))
            .child(switch(("watch-on", i), p, w.on, move |_, cx| {
                crate::settings::update(cx, |s| {
                    if let Some(x) = s.watch_folders.iter_mut().find(|x| x.dir == d2) {
                        x.on = !x.on;
                    }
                });
                refresh(cx);
            }))
            .child(button(("watch-remove", i), p, t!("Kaldır"), move |_, cx| {
                crate::settings::update(cx, |s| s.watch_folders.retain(|x| x.dir != d3));
                refresh(cx);
            }))
            .into_any_element();
        v.push(card(p, L::Folder, &title, Some(&desc), controls));
    }
    v
}
