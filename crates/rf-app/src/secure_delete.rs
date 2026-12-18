//! "Güvenli sil" (Secure delete), in the extended context menu next to "Delete permanently": the files are written over before
//! they are deleted, so no recovery program brings them back (`rf_core::shred`). Asked first, with what it cannot promise on an SSD
//! or a USB stick, said plainly (docs/design/compression.md, plan D).

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use gpui_kit::gpui::{App, Window};

use crate::t;

/// What kind of drive the items are on, for what the question says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Media {
    /// A hard disk: writing over reaches the old bytes.
    Spinning,
    /// An SSD, a USB stick or a memory card: the drive may keep the old bytes elsewhere.
    Flash,
    /// A network drive, or one that cannot tell.
    Unknown,
}

fn media_of(path: &std::path::Path) -> Media {
    if rf_win::localized::is_network(path) {
        return Media::Unknown;
    }
    if rf_win::drives::is_removable(path) {
        return Media::Flash;
    }
    // (no seek penalty: an SSD, inside the PC or on USB)
    match rf_win::drives::seek_penalty(path) {
        Some(true) => Media::Spinning,
        Some(false) => Media::Flash,
        None => Media::Unknown,
    }
}

/// Asks, then deletes `items` securely in the Status Center. What is under them is measured off the interface thread first.
pub fn ask(items: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    if items.is_empty() {
        return;
    }
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let probe = items.clone();
        let (totals, media) = cx
            .background_executor()
            .spawn(async move {
                let media = probe.first().map(|p| media_of(p)).unwrap_or(Media::Unknown);
                (rf_core::shred::measure(&probe), media)
            })
            .await;
        let _ = handle.update(cx, |_, window, cx| confirm(items, totals, media, window, cx));
    })
    .detach();
}

fn confirm(items: Vec<PathBuf>, totals: rf_core::shred::Totals, media: Media, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Kind};
    let what = match items.as_slice() {
        [one] => rf_core::history::display_name(one),
        many => format!("{} {}", many.len(), t!("öğe")),
    };
    let mut message = format!(
        "{}\n\n{}",
        t!("{what} · {n} dosya · {size} kalıcı olarak silinecek. Önce üzerlerine rastgele veri yazılır: kurtarma programları onları geri getiremez. Bu geri alınamaz.")
            .replace("{what}", &what)
            .replace("{n}", &totals.files.to_string())
            .replace("{size}", &rf_core::format::size(totals.bytes)),
        t!("Gölge kopyalardaki, yedeklerdeki ve buluttaki eski kopyalara ulaşılamaz.")
    );
    match media {
        Media::Flash => {
            message.push_str("\n\n");
            message.push_str(t!("Bu bir SSD ya da USB bellek: sürücü verinin eski kopyalarını kendi içinde saklayabilir, bu yüzden üzerine yazmak tam güvence vermez. Tam güvence için sürücünün tamamını BitLocker ile şifreleyin."));
        }
        Media::Unknown => {
            message.push_str("\n\n");
            message.push_str(t!("Bu sürücünün türü anlaşılamadı: bir SSD ya da ağ sürücüsüyse eski veriler sürücüde kalabilir."));
        }
        Media::Spinning => {}
    }
    let go = Button::new(t!("Güvenli sil"), Kind::Danger, move |_, _, cx| {
        run(items.clone(), what.clone(), cx);
        Ok(())
    });
    crate::prompt::show(t!("Güvenli sil"), Some(message), None, vec![go, Button::cancel()], window, cx);
}

fn run(items: Vec<PathBuf>, what: String, cx: &mut App) {
    let title = format!("{} {what}", t!("Güvenli siliniyor:"));
    let outcome: Arc<Mutex<Option<rf_core::shred::Report>>> = Default::default();
    let id = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let (outcome_done, id_done) = (outcome.clone(), id.clone());
    let got = crate::status_center::start_with_id(
        cx,
        title,
        move |t| {
            let r = rf_core::shred::shred(&items, &t.cancel, &mut |done, total, item| {
                let name = item.file_name().map(|n| n.to_string_lossy().into_owned());
                let permille = (u128::from(done) * 1000 / u128::from(total.max(1))) as u32;
                (t.on_progress)(1000, permille.min(1000), name);
            });
            let stopped = r.stopped || t.cancel.load(Ordering::Relaxed);
            *outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            Ok(!stopped)
        },
        Some(Box::new(move |_, cx: &mut App| {
            let Some(r) = outcome_done.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
            let mut words = t!("{n} dosya güvenle silindi · {size}").replace("{n}", &r.files.to_string()).replace("{size}", &rf_core::format::size(r.bytes));
            if let Some((first, why)) = r.failed.first() {
                words.push_str(" · ");
                words.push_str(
                    &t!("{n} öğe silinemedi. İlki: {name}: {why}")
                        .replace("{n}", &r.failed.len().to_string())
                        .replace("{name}", &rf_core::history::display_name(first))
                        .replace("{why}", why),
                );
            }
            crate::status_center::set_result(cx, id_done.get(), Some(words), None);
        })),
    );
    id.set(got);
}
