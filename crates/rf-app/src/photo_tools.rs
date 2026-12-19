//! Photo tools (the owner, 2026-12-19), on many photos at once, from the date the camera or phone wrote in each:
//!
//! * Rename by date taken: `IMG_4521.jpg` → `2026-12-19 14-32-05.jpg`, so that the photos of several phones sort by time.
//! * Remove the location: the place the photo was taken at blanked in its EXIF note (JPEG; the picture is not encoded again), into a
//!   copy beside it or in the file itself.
//! * Sort into year and month folders: `2026\12 December\…`, in the folder the photos are in.
//!
//! A photo without a date taken (screenshots, many pictures sent through chat apps) uses its file's last-change date. Renames and
//! moves never replace a file (`name (2).jpg`), and one Ctrl+Z puts every one back (the organizer's undo record).

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName as L;
use gpui_kit::*;

use crate::fluent_menu::{Item, MenuIcon};
use crate::t;

/// (year, month, day, hour, minute, second)
pub(crate) type Taken = (i32, u32, u32, u32, u32, u32);

/// The photos among `items`: the selected photo files, and the photos directly in a selected folder.
pub(crate) fn photos_of(items: &[PathBuf]) -> Vec<PathBuf> {
    let photo = |p: &Path| p.is_file() && p.extension().is_some_and(|e| rf_core::similar::is_photo(&e.to_string_lossy()));
    let mut out = Vec::new();
    for item in items {
        if item.is_dir() {
            let mut inside: Vec<PathBuf> = std::fs::read_dir(item).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| photo(p)).collect();
            inside.sort();
            out.extend(inside);
        } else if photo(item) {
            out.push(item.clone());
        }
    }
    out
}

/// Whether the "Photo tools" rows belong in the menu of `items` (cheap: names only, no disk).
pub fn offered(items: &[PathBuf], single_dir: bool) -> bool {
    single_dir || items.iter().any(|p| p.extension().is_some_and(|e| rf_core::similar::is_photo(&e.to_string_lossy())))
}

/// When `photo` was taken, else when it was last changed. Blocking.
pub(crate) fn taken_of(photo: &Path) -> Taken {
    if let Some(d) = rf_convert::read_exif(photo).and_then(|raw| rf_convert::picture_more::date_taken(&raw)) {
        return d;
    }
    use chrono::{Datelike, Timelike};
    let at: chrono::DateTime<chrono::Local> = std::fs::metadata(photo).and_then(|m| m.modified()).map(Into::into).unwrap_or_else(|_| chrono::Local::now());
    (at.year(), at.month(), at.day(), at.hour(), at.minute(), at.second())
}

/// `2026-12-19 14-32-05.jpg` (the extension as it was, in small letters).
pub(crate) fn dated_name(d: Taken, ext: &str) -> String {
    let (y, mo, da, h, mi, s) = d;
    let ext = ext.to_lowercase();
    if ext.is_empty() { format!("{y:04}-{mo:02}-{da:02} {h:02}-{mi:02}-{s:02}") } else { format!("{y:04}-{mo:02}-{da:02} {h:02}-{mi:02}-{s:02}.{ext}") }
}

/// The folder of a month: `2026\12 December` (the month's name in the language of the interface).
pub(crate) fn month_folder(year: i32, month: u32) -> PathBuf {
    const NAMES: [&str; 12] = ["Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim", "Kasım", "Aralık"];
    let name = NAMES.get(month.saturating_sub(1) as usize).map_or(String::new(), |n| crate::i18n::t(*n).to_string());
    PathBuf::from(format!("{year:04}")).join(format!("{month:02} {name}").trim_end())
}

/// `dir\name`, or `dir\stem (2).ext`, … the first that is free (and is not `except`, the file itself).
pub(crate) fn free_in(dir: &Path, name: &str, except: &Path) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() || first == except {
        return first;
    }
    let (stem, ext) = match name.rfind('.').filter(|&i| i > 0) {
        Some(i) => (&name[..i], &name[i..]),
        None => (name, ""),
    };
    (2..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists() || p == except).expect("some name is free")
}

/// The rows of "Photo tools ▸" for `items`.
pub fn menu_items(items: &[PathBuf]) -> Vec<Item> {
    let mut v = Vec::new();
    let l = items.to_vec();
    v.push(Item::action(t!("Çekim tarihine göre yeniden adlandır"), MenuIcon::Lucide(L::CalendarDays), move |_, cx| rename_by_date(l.clone(), cx)));
    let l = items.to_vec();
    v.push(Item::action(t!("Yıl ve ay klasörlerine ayır"), MenuIcon::Lucide(L::FolderTree), move |_, cx| sort_by_month(l.clone(), cx)));
    v.push(Item::Separator);
    let l = items.to_vec();
    v.push(Item::action(t!("Konumu kaldırılmış kopya oluştur"), MenuIcon::Lucide(L::MapPinOff), move |_, cx| remove_location(l.clone(), false, cx)));
    let l = items.to_vec();
    v.push(Item::action(t!("Konumu dosyanın kendisinden kaldır…"), MenuIcon::Lucide(L::MapPinOff), move |w, cx| {
        let l = l.clone();
        let rx = crate::prompt::ask(
            t!("Konum dosyanın kendisinden kaldırılsın mı?"),
            t!("Fotoğrafların çekildiği yer EXIF notundan silinir; resmin kendisi değişmez. Bu geri alınamaz. Yalnızca JPEG fotoğraflar.").to_string(),
            w,
            cx,
        );
        cx.spawn(async move |cx| {
            if rx.await.unwrap_or(false) {
                let _ = cx.update(|cx| remove_location(l, true, cx));
            }
        })
        .detach();
    }));
    v
}

/// One undoable record for the moves of a run.
fn record(moves: Vec<(PathBuf, PathBuf)>, created_dirs: Vec<PathBuf>) -> Option<rf_win::organize::Record> {
    (!moves.is_empty()).then(|| rf_win::organize::Record { token: rf_win::organize::new_token(), moves, recycled: Vec::new(), created_dirs })
}

fn finish(failed: &[(String, String)], count_text: &str) -> anyhow::Result<bool> {
    match failed.first() {
        Some((name, why)) => anyhow::bail!("{}", count_text.replace("{n}", &failed.len().to_string()).replace("{name}", name).replace("{why}", why)),
        None => Ok(true),
    }
}

fn rename_by_date(items: Vec<PathBuf>, cx: &mut App) {
    let title = t!("Fotoğraflar çekim tarihine göre adlandırılıyor").to_string();
    crate::status_center::start_with(cx, title, move |t| {
        let photos = photos_of(&items);
        let total = photos.len() as u32;
        let mut moves = Vec::new();
        let mut failed = Vec::new();
        for (i, p) in photos.iter().enumerate() {
            if t.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            (t.on_progress)(total, i as u32, Some(rf_core::history::display_name(p)));
            let ext = p.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
            let name = dated_name(taken_of(p), &ext);
            let Some(dir) = p.parent() else { continue };
            // (already so named: left)
            if p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&name)) {
                continue;
            }
            let to = free_in(dir, &name, p);
            match rf_win::organize::move_no_replace(p, &to) {
                Ok(()) => moves.push((p.clone(), to)),
                Err(e) => failed.push((rf_core::history::display_name(p), e.to_string())),
            }
        }
        if let Some(rec) = record(moves, Vec::new()) {
            crate::undo::push(crate::undo::UndoOp::Organized { rec });
        }
        finish(&failed, t!("{n} fotoğraf adlandırılamadı. İlki: {name}: {why}"))
    }, None);
}

fn sort_by_month(items: Vec<PathBuf>, cx: &mut App) {
    let title = t!("Fotoğraflar yıl ve ay klasörlerine ayrılıyor").to_string();
    crate::status_center::start_with(cx, title, move |t| {
        let photos = photos_of(&items);
        let total = photos.len() as u32;
        let mut moves = Vec::new();
        let mut created = Vec::new();
        let mut failed = Vec::new();
        for (i, p) in photos.iter().enumerate() {
            if t.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            (t.on_progress)(total, i as u32, Some(rf_core::history::display_name(p)));
            let (Some(dir), Some(name)) = (p.parent(), p.file_name().map(|n| n.to_string_lossy().into_owned())) else { continue };
            let (y, m, ..) = taken_of(p);
            let folder = dir.join(month_folder(y, m));
            // the folders made, outermost first, so that an undo can take them away again when they are empty
            for d in [folder.parent().map(Path::to_path_buf), Some(folder.clone())].into_iter().flatten() {
                if !d.exists() {
                    if let Err(e) = std::fs::create_dir(&d) {
                        failed.push((rf_core::history::display_name(p), e.to_string()));
                        break;
                    }
                    created.push(d);
                }
            }
            if !folder.is_dir() {
                continue;
            }
            let to = free_in(&folder, &name, p);
            match rf_win::organize::move_no_replace(p, &to) {
                Ok(()) => moves.push((p.clone(), to)),
                Err(e) => failed.push((rf_core::history::display_name(p), e.to_string())),
            }
        }
        if let Some(rec) = record(moves, created) {
            crate::undo::push(crate::undo::UndoOp::Organized { rec });
        }
        finish(&failed, t!("{n} fotoğraf taşınamadı. İlki: {name}: {why}"))
    }, None);
}

/// The location taken out of the photos' notes: into a copy `name (no location).jpg` beside each, or into the file itself
/// (`in_place`, asked first). The file keeps its last-change time.
fn remove_location(items: Vec<PathBuf>, in_place: bool, cx: &mut App) {
    let title = t!("Fotoğraflardan konum kaldırılıyor").to_string();
    crate::status_center::start_with(cx, title, move |t| {
        let photos = photos_of(&items);
        let total = photos.len() as u32;
        let (mut cleaned, mut none) = (0usize, 0usize);
        let mut failed = Vec::new();
        for (i, p) in photos.iter().enumerate() {
            if t.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            (t.on_progress)(total, i as u32, Some(rf_core::history::display_name(p)));
            let done = (|| -> anyhow::Result<bool> {
                let data = std::fs::read(p)?;
                let Some(clean) = rf_convert::picture_more::jpeg_without_location(&data) else { return Ok(false) };
                let modified = std::fs::metadata(p).and_then(|m| m.modified()).ok();
                let dest = if in_place {
                    p.clone()
                } else {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let label = t!("konumsuz");
                    let new = match name.rfind('.').filter(|&i| i > 0) {
                        Some(i) => format!("{} ({label}){}", &name[..i], &name[i..]),
                        None => format!("{name} ({label})"),
                    };
                    free_in(p.parent().unwrap_or(Path::new("")), &new, Path::new(""))
                };
                // written whole under a temporary name, then put in place in one step
                let part = dest.with_file_name(format!("{}.dsx-part", dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
                std::fs::write(&part, &clean)?;
                if let Some(m) = modified {
                    let _ = std::fs::File::options().write(true).open(&part).and_then(|f| f.set_modified(m));
                }
                if let Err(e) = std::fs::rename(&part, &dest) {
                    let _ = std::fs::remove_file(&part);
                    return Err(e.into());
                }
                Ok(true)
            })();
            match done {
                Ok(true) => cleaned += 1,
                Ok(false) => none += 1,
                Err(e) => failed.push((rf_core::history::display_name(p), e.to_string())),
            }
        }
        log::info!("photo tools: location removed from {cleaned}, none in {none}, failed {}", failed.len());
        if cleaned == 0 && failed.is_empty() {
            anyhow::bail!("{}", t!("Bu fotoğraflarda kaldırılacak konum yok (ya da JPEG değiller)."));
        }
        finish(&failed, t!("{n} fotoğraftan konum kaldırılamadı. İlki: {name}: {why}"))
    }, None);
}

#[cfg(test)]
mod tests {
    // (named, not `super::*`: that brings gpui's own `test` macro, and `#[test]` then expands into itself without end)
    use super::{dated_name, free_in, month_folder};
    use std::path::Path;

    #[test]
    fn names_and_month_folders() {
        assert_eq!(dated_name((2026, 12, 19, 14, 32, 5), "JPG"), "2026-12-19 14-32-05.jpg");
        assert_eq!(dated_name((2026, 1, 2, 3, 4, 5), ""), "2026-01-02 03-04-05");
        let m = month_folder(2026, 3);
        assert_eq!(m.components().count(), 2);
        assert!(m.starts_with("2026"));
        assert!(m.to_string_lossy().contains("03 "));
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let d = std::env::temp_dir().join(format!("rf-photo-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.jpg"), b"x").unwrap();
        assert_eq!(free_in(&d, "b.jpg", Path::new("")), d.join("b.jpg"));
        assert_eq!(free_in(&d, "a.jpg", Path::new("")), d.join("a (2).jpg"));
        assert_eq!(free_in(&d, "a.jpg", &d.join("a.jpg")), d.join("a.jpg"), "the file itself is not in its own way");
        let _ = std::fs::remove_dir_all(&d);
    }
}
