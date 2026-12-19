//! "Split…" and "Join" (the owner, 2026-12-19): a big file cut into pieces beside it (`rf_core::split`), for a FAT32 pen drive or an
//! e-mail, and the pieces joined back. Both run in the Status Center; the file and the pieces are never changed.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use gpui_kit::assets::IconName as L;
use gpui_kit::*;

use crate::fluent_menu::{Item, MenuIcon};
use crate::t;

/// The rows of "Split ▸" for the file `file` of `len` bytes: the sizes people need, and one of their own.
pub fn menu_items(file: PathBuf, len: u64) -> Vec<Item> {
    let mut v = Vec::new();
    let sizes: [(&'static str, u64); 4] = [
        (t!("FAT32 USB bellek için (4 GB)"), rf_core::split::FAT32),
        (t!("DVD için (4,3 GB)"), 4_480 * 1024 * 1024),
        (t!("E-posta için (25 MB)"), 25 * 1024 * 1024),
        (t!("100 MB parçalar"), 100 * 1024 * 1024),
    ];
    for (label, size) in sizes {
        let parts = rf_core::split::count_parts(len, size);
        let f = file.clone();
        let row = Item::action(format!("{label} · {parts} {}", t!("parça")), MenuIcon::Lucide(L::Scissors), move |_, cx| split(f.clone(), size, cx));
        // (a file no bigger than one piece is not split)
        v.push(if parts < 2 { row.enabled(false) } else { row });
    }
    v.push(Item::Separator);
    let f = file.clone();
    v.push(Item::action(t!("Özel boyut…"), MenuIcon::Lucide(L::Ruler), move |w, cx| ask_size(f.clone(), w, cx)));
    v
}

fn ask_size(file: PathBuf, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Kind};
    crate::prompt::show(
        t!("Dosyayı böl"),
        Some(t!("Her parça en çok ne kadar olsun? Örnek: 700 MB, 2 GB. Parçalar dosyanın yanına .001, .002 … adıyla yazılır; dosyanın kendisi değişmez.").to_string()),
        Some((String::new(), "700 MB".into())),
        vec![
            Button::new(t!("Böl"), Kind::Primary, move |text, _, cx| {
                let size = rf_core::split::parse_part_size(text.as_deref().unwrap_or("")).ok_or_else(|| t!("Boyut okunamadı. Örnek: 700 MB ya da 2 GB").to_string())?;
                split(file.clone(), size, cx);
                Ok(())
            }),
            Button::cancel(),
        ],
        window,
        cx,
    );
}

fn progress_of(t: &rf_win::fileops::Tracker) -> impl FnMut(u64, u64) + '_ {
    let mut last = u32::MAX;
    move |done, all| {
        // (in thousandths: the Status Center counts in u32, and a file may be bigger than 4 GB)
        let k = if all == 0 { 1000 } else { (done.saturating_mul(1000) / all) as u32 };
        if k != last {
            last = k;
            (t.on_progress)(1000, k, None);
        }
    }
}

/// Splits `file` into pieces of at most `size` bytes beside it.
pub fn split(file: PathBuf, size: u64, cx: &mut App) {
    let title = format!("{} {}", t!("Bölünüyor:"), rf_core::history::display_name(&file));
    crate::status_center::start_with(cx, title, move |t| {
        let mut step = progress_of(&t);
        match rf_core::split::split(&file, size, &t.cancel, &mut step) {
            Ok(_) => Ok(true),
            Err(_) if t.cancel.load(Ordering::Relaxed) => Ok(false),
            Err(e) => Err(e),
        }
    }, None);
}

/// Joins the pieces of `first` (`name.ext.001`) into `name.ext` beside them.
pub fn join(first: PathBuf, cx: &mut App) {
    let title = format!("{} {}", t!("Birleştiriliyor:"), rf_core::history::display_name(&first));
    crate::status_center::start_with(cx, title, move |t| {
        let mut step = progress_of(&t);
        match rf_core::split::join(&first, &t.cancel, &mut step) {
            Ok(_) => Ok(true),
            Err(_) if t.cancel.load(Ordering::Relaxed) => Ok(false),
            Err(e) => Err(e),
        }
    }, None);
}
