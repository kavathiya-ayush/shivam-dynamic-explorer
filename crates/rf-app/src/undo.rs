//! Undo (Ctrl+Z) and redo (Ctrl+Y) for operations done in dsexplorer. The shell's own undo
//! stack is not scriptable, so we record what each operation did and run the inverse.

use crate::t;
use std::path::PathBuf;

use gpui_kit::*;
use parking_lot::Mutex;
use rf_win::fileops::Transfer;

#[derive(Debug, Clone)]
pub enum UndoOp {
    Renamed { from: PathBuf, to: PathBuf },
    Created { path: PathBuf },
    /// Several items made by one command (the shortcuts of "Paste shortcut" or "Create shortcut"): one Ctrl+Z takes them all away.
    CreatedAll { paths: Vec<PathBuf> },
    /// (source, result) pairs reported by the shell.
    Transferred { kind: Transfer, pairs: Vec<(PathBuf, PathBuf)> },
    /// (original path, path inside the Recycle Bin)
    Recycled { pairs: Vec<(PathBuf, PathBuf)> },
    /// "Flatten folder" on `dir`.
    Flattened { dir: PathBuf, rec: crate::ops::Flattened },
    /// One run of the folder organizer (all its moves, renames and recycled files).
    Organized { rec: crate::organizer::Record },
}

static STACK: Mutex<Vec<UndoOp>> = Mutex::new(Vec::new());
/// When each record of `STACK` was made, in the same order (for the history list's "2 min ago"; the owner, 2026-12-19).
static WHEN: Mutex<Vec<std::time::SystemTime>> = Mutex::new(Vec::new());
static REDO: Mutex<Vec<UndoOp>> = Mutex::new(Vec::new());
const MAX: usize = 50;

/// Records a new user operation (a new operation drops whatever could be redone).
pub fn push(op: UndoOp) {
    REDO.lock().clear();
    let mut s = STACK.lock();
    let mut w = WHEN.lock();
    s.push(op);
    w.push(std::time::SystemTime::now());
    if s.len() > MAX {
        s.remove(0);
    }
    // (kept as long as the stack: older records of an older shape fall off the front)
    while w.len() > s.len() {
        w.remove(0);
    }
}

/// A short name for what an operation did, for a menu entry that says what it would undo ("Geri al: Silme").
fn label(op: &UndoOp) -> &'static str {
    match op {
        UndoOp::Renamed { .. } => t!("Yeniden adlandırma"),
        UndoOp::Created { .. } | UndoOp::CreatedAll { .. } => t!("Oluşturma"),
        UndoOp::Transferred { kind: Transfer::Copy, .. } => t!("Kopyalama"),
        UndoOp::Transferred { kind: Transfer::Move, .. } => t!("Taşıma"),
        UndoOp::Recycled { .. } => t!("Silme"),
        UndoOp::Flattened { .. } => t!("Klasörü düzleştirme"),
        UndoOp::Organized { .. } => t!("Düzenleme"),
    }
}

/// What Ctrl+Z would undo now and what Ctrl+Y would redo (`None`: nothing).
pub fn next_labels() -> (Option<&'static str>, Option<&'static str>) {
    (STACK.lock().last().map(label), REDO.lock().last().map(label))
}

/// Reverses the most recent operation (in the background, through the Status Center).
pub fn undo(cx: &mut App) {
    let Some(op) = STACK.lock().pop() else { return };
    WHEN.lock().pop();
    undo_op(op, cx);
}

/// Whether the most recent operation is a copy, move or recycle that made `path` (a copy or
/// move's new item, or the item's place in the Recycle Bin). The cards that offer "Geri al" ask
/// this: the button undoes the top of the stack, so it must be their own operation's record.
pub fn last_made(path: &std::path::Path) -> bool {
    top_made(&STACK.lock(), path)
}

fn top_made(stack: &[UndoOp], path: &std::path::Path) -> bool {
    match stack.last() {
        Some(UndoOp::Transferred { pairs, .. } | UndoOp::Recycled { pairs }) => pairs.iter().any(|(_, made)| made == path),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    // (not `use super::*`: the toolkit's glob brings an attribute named `test` that shadows the real one)
    use super::{PathBuf, Transfer, UndoOp, top_made};

    #[test]
    fn the_undo_button_of_a_card_needs_its_own_record_on_top_of_the_stack() {
        let made = PathBuf::from(r"C:\rf-test-card\made.bin");
        let copy = UndoOp::Transferred { kind: Transfer::Copy, pairs: vec![(PathBuf::from(r"C:\rf-test-card\src.bin"), made.clone())] };
        let bin = UndoOp::Recycled { pairs: vec![(PathBuf::from(r"C:\rf-test-card\gone.bin"), PathBuf::from(r"C:\$Recycle.Bin\S-1\$R123.bin"))] };
        assert!(!top_made(&[], &made), "an empty stack");
        assert!(top_made(&[copy.clone()], &made));
        assert!(!top_made(&[copy.clone()], std::path::Path::new(r"C:\rf-test-card\src.bin")), "the source is not what the copy made");
        assert!(top_made(std::slice::from_ref(&bin), std::path::Path::new(r"C:\$Recycle.Bin\S-1\$R123.bin")));
        // a newer operation on top: the button would undo that one instead
        assert!(!top_made(&[copy.clone(), UndoOp::Created { path: PathBuf::from(r"C:\rf-test-card\other") }], &made));
        assert!(top_made(&[bin, copy], &made));
    }
}

/// Takes one folder organizer run off the undo stack (the "Geri al" button of its Status Center row
/// undoes it itself) and keeps it for Ctrl+Y. False when it is not on the stack: it ran by itself, or
/// 50 newer operations have pushed it off, or it was undone already.
pub fn forget_organized(token: u64) -> bool {
    // (one lock for the search and the removal: a push from another thread cannot slip in between)
    let op = {
        let mut s = STACK.lock();
        let at = s.iter().rposition(|op| matches!(op, UndoOp::Organized { rec } if rec.token == token));
        if let Some(i) = at {
            let mut w = WHEN.lock();
            if i < w.len() {
                w.remove(i);
            }
        }
        at.map(|i| s.remove(i))
    };
    match op {
        Some(op) => {
            REDO.lock().push(op);
            true
        }
        None => false,
    }
}

fn undo_op(op: UndoOp, cx: &mut App) {
    // creating an item can't be replayed (its contents may have changed), everything else can
    if !matches!(op, UndoOp::Created { .. } | UndoOp::CreatedAll { .. }) {
        REDO.lock().push(op.clone());
    }
    match op {
        UndoOp::Renamed { from, to } => {
            let name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            crate::status_center::start(cx, format!("{} {name}", t!("Geri alınıyor: yeniden adlandırma →")), move |_| {
                rf_win::fileops::rename(&to, &name)
            });
        }
        UndoOp::Created { path } => crate::status_center::delete_ex(cx, vec![path], false, false),
        UndoOp::CreatedAll { paths } => crate::status_center::delete_ex(cx, paths, false, false),
        UndoOp::Transferred { kind: Transfer::Copy, pairs } => {
            crate::status_center::delete_ex(cx, pairs.into_iter().map(|(_, dst)| dst).collect(), false, false)
        }
        UndoOp::Transferred { kind: Transfer::Move, pairs } => {
            // Move everything back, grouped by original folder.
            let mut groups: std::collections::BTreeMap<PathBuf, Vec<PathBuf>> = Default::default();
            for (src, dst) in pairs {
                if let Some(parent) = src.parent() {
                    groups.entry(parent.to_path_buf()).or_default().push(dst);
                }
            }
            for (dir, items) in groups {
                crate::status_center::transfer_ex(cx, Transfer::Move, items, dir, false);
            }
        }
        UndoOp::Recycled { pairs } => {
            let n = pairs.len();
            crate::status_center::start(cx, format!("{} {}", t!("Geri dönüşüm kutusundan geri yükleniyor:"), crate::i18n::items(n)), move |t| {
                // each item moved back by us, one at a time and cancellable (issue 571: the shell's verb could wait for ever)
                let cancel = t.cancel.clone();
                let r = rf_win::recycle::restore_moved(&pairs, &|| cancel.load(std::sync::atomic::Ordering::Relaxed));
                // an item whose old place is taken goes to the shell's restore, which asks what to do
                if !r.taken.is_empty() {
                    let wanted: Vec<String> = r.taken.iter().map(|(_, bin)| bin.to_string_lossy().into_owned()).collect();
                    // (the items are found from the paths themselves; listing the whole bin asked the file system for every item, issue 2113)
                    let items = rf_win::recycle::items_by_keys(&wanted)?;
                    anyhow::ensure!(items.len() == wanted.len(), t!("öğeler geri dönüşüm kutusunda bulunamadı"));
                    rf_win::recycle::restore(&items)?;
                }
                anyhow::ensure!(r.done > 0 || !r.taken.is_empty() || r.gone == 0, t!("öğeler geri dönüşüm kutusunda bulunamadı"));
                Ok(true)
            });
        }
        UndoOp::Flattened { dir, rec } => {
            let name = rf_core::history::display_name(&dir);
            crate::status_center::start(cx, format!("{} {name}", t!("Geri alınıyor: düzleştirme →")), move |_| crate::ops::unflatten(&rec));
        }
        UndoOp::Organized { rec } => crate::organizer::undo_run(rec, None, cx),
    }
}

/// Repeats the last undone operation.
pub fn redo(cx: &mut App) {
    let Some(op) = REDO.lock().pop() else { return };
    // it becomes undoable again
    STACK.lock().push(op.clone());
    WHEN.lock().push(std::time::SystemTime::now());
    match op {
        UndoOp::Renamed { from, to } => {
            let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            crate::status_center::start(cx, format!("{} {name}", t!("Yineleniyor: yeniden adlandırma →")), move |_| {
                rf_win::fileops::rename(&from, &name)
            });
        }
        UndoOp::Created { .. } | UndoOp::CreatedAll { .. } => {}
        UndoOp::Transferred { kind, pairs } => {
            let mut groups: std::collections::BTreeMap<PathBuf, Vec<PathBuf>> = Default::default();
            for (src, dst) in pairs {
                if let Some(parent) = dst.parent() {
                    groups.entry(parent.to_path_buf()).or_default().push(src);
                }
            }
            for (dir, items) in groups {
                crate::status_center::transfer_ex(cx, kind, items, dir, false);
            }
        }
        UndoOp::Recycled { pairs } => {
            crate::status_center::delete_ex(cx, pairs.into_iter().map(|(orig, _)| orig).collect(), false, false)
        }
        UndoOp::Flattened { dir, rec } => {
            let name = rf_core::history::display_name(&dir);
            crate::status_center::start(cx, format!("{} {name}", t!("Yineleniyor: düzleştirme →")), move |_| crate::ops::reflatten(&rec));
        }
        UndoOp::Organized { rec } => crate::organizer::redo_run(rec, cx),
    }
}

// ---------- the history list (the owner, 2026-12-19: "Moved 32 files to D:\\Photos, 2 min ago, Undo") ----------

/// What a record did, in a few words: the items and where.
fn detail(op: &UndoOp) -> String {
    let name = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
    let folder = |p: Option<&std::path::Path>| p.and_then(|p| p.parent()).map(|d| d.display().to_string()).unwrap_or_default();
    match op {
        UndoOp::Renamed { from, to } => format!("{} → {}", name(from), name(to)),
        UndoOp::Created { path } => format!("{} · {}", name(path), folder(Some(path))),
        UndoOp::CreatedAll { paths } => format!("{} · {}", crate::i18n::items(paths.len()), folder(paths.first().map(PathBuf::as_path))),
        UndoOp::Transferred { pairs, .. } => format!("{} → {}", crate::i18n::items(pairs.len()), folder(pairs.first().map(|(_, d)| d.as_path()))),
        UndoOp::Recycled { pairs } => format!("{} · {}", crate::i18n::items(pairs.len()), folder(pairs.first().map(|(o, _)| o.as_path()))),
        UndoOp::Flattened { dir, .. } => dir.display().to_string(),
        UndoOp::Organized { .. } => String::new(),
    }
}

/// "just now", "5 min ago", "2 h ago", or the date.
pub(crate) fn ago(at: std::time::SystemTime) -> String {
    let secs = at.elapsed().map(|d| d.as_secs()).unwrap_or(0);
    match secs {
        0..60 => t!("az önce").to_string(),
        60..3600 => format!("{} {}", secs / 60, t!("dk önce")),
        3600..86_400 => format!("{} {}", secs / 3600, t!("sa önce")),
        _ => chrono::DateTime::<chrono::Local>::from(at).format("%Y-%m-%d %H:%M").to_string(),
    }
}

/// The most rows the list shows.
const SHOWN: usize = 25;

/// The list of what Ctrl+Z can undo, newest first, with a button that undoes the newest (the command palette's "Undo history").
pub fn show_history(window: &mut Window, cx: &mut App) {
    let rows: Vec<(gpui_kit::assets::IconName, SharedString, SharedString)> = {
        let s = STACK.lock();
        let w = WHEN.lock();
        // (WHEN may be shorter than STACK only if a record came in before it existed: such a row has no time)
        let off = s.len().saturating_sub(w.len());
        s.iter()
            .enumerate()
            .rev()
            .take(SHOWN)
            .map(|(i, op)| {
                let when = i.checked_sub(off).and_then(|j| w.get(j)).map(|t| ago(*t)).unwrap_or_default();
                let text = match detail(op) {
                    d if d.is_empty() => label(op).to_string(),
                    d => format!("{}: {d}", label(op)),
                };
                (gpui_kit::assets::IconName::Undo2, SharedString::from(text), SharedString::from(when))
            })
            .collect()
    };
    if rows.is_empty() {
        crate::prompt::notice(t!("Geri alma geçmişi"), t!("Henüz geri alınacak bir işlem yok. Kopyalama, taşıma, silme ve yeniden adlandırma burada listelenir.").to_string(), window, cx);
        return;
    }
    let count = format!("{} {}", rows.len(), t!("işlem geri alınabilir"));
    let rich = crate::prompt::Rich {
        symbol: gpui_kit::assets::IconName::Undo2,
        item: (gpui_kit::assets::IconName::Undo2, SharedString::from(count), None),
        list: Some((SharedString::from(t!("En yeni en üstte")), rows)),
    };
    let rx = crate::prompt::pick_rich(
        t!("Geri alma geçmişi"),
        t!("Geri al en son işlemi geri alır. Daha eskilerine inmek için yeniden basın (ya da Ctrl+Z).").to_string(),
        Some(rich),
        vec![(SharedString::from(t!("En sonuncuyu geri al")), crate::prompt::Kind::Primary), (SharedString::from(t!("Kapat")), crate::prompt::Kind::Normal)],
        window,
        cx,
    );
    cx.spawn(async move |cx| {
        if rx.await == Ok(0) {
            let _ = cx.update(|cx| undo(cx));
        }
    })
    .detach();
}
