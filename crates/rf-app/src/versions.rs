//! "Previous versions…" of a file (the owner, 2026-12-19): the copies DS Explorer's folder backups hold of it (the backed-up copy
//! and, when the backup keeps them, its older versions: `rf_core::backup::run_keeping`), to open or to put back; and Windows' own
//! (restore points, File History) through Windows' "Previous Versions" page.
//!
//! Putting a version back never loses the file as it is now: it is renamed beside itself first, `name (before restore …).ext`.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use gpui_kit::*;

use crate::t;

/// A copy of the file in a backup.
struct Found {
    path: PathBuf,
    bytes: u64,
    modified: Option<SystemTime>,
    /// The backed-up copy (the newest), not an older version.
    current: bool,
}

fn when_text(t: Option<SystemTime>) -> String {
    match t {
        Some(t) => {
            let at: chrono::DateTime<chrono::Local> = t.into();
            at.format("%Y-%m-%d %H:%M").to_string()
        }
        None => "?".into(),
    }
}

/// The copies of `file` in every backup whose folder holds it. Blocking.
fn find(file: &Path, pairs: &[(PathBuf, PathBuf)]) -> Vec<Found> {
    let mut out = Vec::new();
    for (source, dest) in pairs {
        if !file.starts_with(source) {
            continue;
        }
        for (i, path) in rf_core::backup::versions(file, source, dest).into_iter().enumerate() {
            let meta = std::fs::metadata(&path).ok();
            out.push(Found {
                bytes: meta.as_ref().map_or(0, |m| m.len()),
                modified: meta.and_then(|m| m.modified().ok()),
                current: i == 0 && !path.starts_with(rf_core::backup::versions_root(source, dest)),
                path,
            });
        }
    }
    out
}

/// "Previous versions…" on `file`.
pub fn ask(file: PathBuf, _window: &mut Window, cx: &mut App) {
    let pairs: Vec<(PathBuf, PathBuf)> = cx.global::<crate::settings::Settings>().backups.iter().map(|b| (b.source.clone(), b.dest.clone())).collect();
    cx.spawn(async move |cx| {
        let f = file.clone();
        let found = cx.background_spawn(async move { find(&f, &pairs) }).await;
        let _ = cx.update(move |cx| {
            let Some(w) = cx.active_window().or_else(|| crate::workspace::main_windows(cx).into_iter().next()) else { return };
            let _ = w.update(cx, move |_, window, cx| show(file, found, window, cx));
        });
    })
    .detach();
}

fn windows_button(file: &Path) -> crate::prompt::Button {
    let f = file.to_path_buf();
    crate::prompt::Button::new(t!("Windows'un önceki sürümleri…"), crate::prompt::Kind::Normal, move |_, _, _| {
        let f = f.clone();
        std::thread::spawn(move || {
            if let Err(e) = rf_win::shell::previous_versions(&f) {
                log::warn!("previous versions {}: {e:#}", f.display());
            }
        });
        Ok(())
    })
}

fn show(file: PathBuf, found: Vec<Found>, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Check, Kind};
    let name = rf_core::history::display_name(&file);
    if found.is_empty() {
        let msg = t!("DS Explorer'ın yedeklerinde bu dosyanın kopyası yok. Bir klasör yedeğinde \"Eski sürümler\" açıksa, değişen dosyaların eski hâlleri orada tutulur (Ayarlar › Araçlar › Klasör yedekleri). Windows'un kendi kopyaları için aşağıdaki düğmeyi kullanın.").to_string();
        crate::prompt::show(t!("Önceki sürümler"), Some(format!("{name}\n\n{msg}")), None, vec![windows_button(&file), Button::new(t!("Kapat"), Kind::Normal, |_, _, _| Ok(()))], window, cx);
        return;
    }
    let ticks: Vec<Rc<std::cell::Cell<bool>>> = found.iter().enumerate().map(|(i, _)| Rc::new(std::cell::Cell::new(i == 0))).collect();
    let checks: Vec<Check> = found
        .iter()
        .zip(&ticks)
        .map(|(f, on)| Check {
            label: when_text(f.modified).into(),
            note: format!("{}{}", rf_core::organize::summary::size_text(f.bytes), if f.current { format!(" · {}", t!("yedekteki kopya")) } else { String::new() }).into(),
            on: on.clone(),
        })
        .collect();
    let paths: Vec<PathBuf> = found.iter().map(|f| f.path.clone()).collect();
    let picked = {
        let (paths, ticks) = (paths.clone(), ticks.clone());
        move || -> Vec<PathBuf> { paths.iter().zip(&ticks).filter(|(_, t)| t.get()).map(|(p, _)| p.clone()).collect() }
    };
    let restore = {
        let (picked, file) = (picked.clone(), file.clone());
        Button::new(t!("Geri yükle"), Kind::Primary, move |_, _, cx| {
            let chosen = picked();
            let [one] = chosen.as_slice() else { return Err(t!("Geri yüklemek için tek bir sürüm işaretleyin.").to_string()) };
            restore_version(one.clone(), file.clone(), cx);
            Ok(())
        })
    };
    let open = Button::new(t!("Aç"), Kind::Normal, move |_, _, _| {
        let chosen = picked();
        if chosen.is_empty() {
            return Err(t!("Açmak için bir sürüm işaretleyin.").to_string());
        }
        std::thread::spawn(move || {
            for p in chosen {
                if let Err(e) = open_copy(&p) {
                    log::warn!("open version {}: {e:#}", p.display());
                }
            }
        });
        Ok(())
    });
    let msg = format!("{name}\n\n{}", t!("İşaretli sürümü açabilir ya da dosyanın yerine geri koyabilirsiniz. Dosyanın şimdiki hâli silinmez: adının sonuna \"geri yüklemeden önce\" eklenerek yanında kalır."));
    crate::prompt::show_with_checks(t!("Önceki sürümler"), Some(msg), Vec::new(), checks, vec![restore, open, windows_button(&file), Button::cancel()], None, window, cx);
}

/// Opens a copy of the version (from a temporary folder: an edit must not change the backup).
fn open_copy(version: &Path) -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join("dsexplorer-versions").join(format!("{:x}", SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos())));
    std::fs::create_dir_all(&dir)?;
    let copy = dir.join(version.file_name().unwrap_or_default());
    std::fs::copy(version, &copy)?;
    rf_win::shell::open(&copy)
}

/// The name the file as it is now takes when a version is put back in its place.
pub(crate) fn before_restore_name(file: &Path, now: SystemTime) -> PathBuf {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let at: chrono::DateTime<chrono::Local> = now.into();
    let label = format!("{} {}", t!("geri yüklemeden önce"), at.format("%Y-%m-%d %H-%M-%S"));
    let renamed = match name.rfind('.').filter(|&i| i > 0) {
        Some(i) => format!("{} ({label}){}", &name[..i], &name[i..]),
        None => format!("{name} ({label})"),
    };
    file.with_file_name(renamed)
}

/// Puts `version` back as `file` (in the Status Center: a big file takes a while).
fn restore_version(version: PathBuf, file: PathBuf, cx: &mut App) {
    let title = format!("{} {}", t!("Geri yükleniyor:"), rf_core::history::display_name(&file));
    crate::status_center::start_with(cx, title, move |_t| {
        let part = file.with_file_name(format!("{}.dsx-part", file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        let _ = std::fs::remove_file(&part);
        // the version written whole beside the file first; only then does the file step aside and the version take its name
        std::fs::copy(&version, &part).inspect_err(|_| {
            let _ = std::fs::remove_file(&part);
        })?;
        if file.exists() {
            let aside = before_restore_name(&file, SystemTime::now());
            if let Err(e) = std::fs::rename(&file, &aside) {
                let _ = std::fs::remove_file(&part);
                anyhow::bail!("{}: {e}", file.display());
            }
        }
        std::fs::rename(&part, &file)?;
        Ok(true)
    }, None);
}
