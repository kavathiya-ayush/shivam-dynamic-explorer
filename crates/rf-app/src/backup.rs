//! Folder backups (the owner, 2026-12-19): the right-click menu's "Back up…" on a folder, and the Settings page that lists the
//! backups with "Back up now". The copying is `rf_core::backup` (only what is new or changed, nothing deleted at the destination),
//! run in the Status Center (`status_center::run_backup`).

use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use gpui_kit::assets::IconName as L;
use gpui_kit::*;

use crate::settings::BackupPair;
use crate::settings_view::{button, card, section};
use crate::t;
use crate::theme::Palette;

/// Asks Windows' folder dialog for a folder, then gives it to `then` on the interface thread.
fn pick_folder(title: &'static str, cx: &mut App, then: impl FnOnce(PathBuf, &mut App) + 'static) {
    let (tx, rx) = futures::channel::oneshot::channel::<Option<PathBuf>>();
    rf_win::sta::run(move |owner| {
        let _ = tx.send(rf_win::dialogs::pick(owner, title, rf_win::dialogs::Pick::Folder));
    });
    cx.spawn(async move |cx| {
        if let Ok(Some(path)) = rx.await {
            let _ = cx.update(|cx| then(path, cx));
        }
    })
    .detach();
}

/// "Back up…" on `source`: where to, then the backup is kept in the list and run at once.
pub fn ask_and_run(source: PathBuf, cx: &mut App) {
    pick_folder(t!("Yedeğin konacağı yeri seçin"), cx, move |dest, cx| add_and_run(source, dest, cx));
}

fn add_and_run(source: PathBuf, dest: PathBuf, cx: &mut App) {
    if let Some(why) = rf_core::backup::refusal(&source, &dest) {
        log::info!("backup refused: {why}");
        crate::status_center::done_notice(cx, t!("Yedek klasörün kendi içine konamaz; başka bir yer seçin.").to_string());
        return;
    }
    let pair = BackupPair { source: source.clone(), dest: dest.clone(), last_ms: 0 };
    crate::settings::update(cx, |s| {
        if !s.backups.iter().any(|b| b.source == pair.source && b.dest == pair.dest) {
            s.backups.push(pair);
        }
    });
    run(source, dest, cx);
}

/// Runs one backup and notes when it ended whole.
pub fn run(source: PathBuf, dest: PathBuf, cx: &mut App) {
    if crate::license::blocked(cx) {
        return;
    }
    let (s, d) = (source.clone(), dest.clone());
    crate::status_center::run_backup(
        cx,
        source,
        dest,
        Some(Box::new(move |ok, cx: &mut App| {
            if ok {
                let now = crate::organizer::now_ms();
                crate::settings::update(cx, |st| {
                    if let Some(b) = st.backups.iter_mut().find(|b| b.source == s && b.dest == d) {
                        b.last_ms = now;
                    }
                });
            }
        })),
    );
}

fn when(last_ms: i64) -> String {
    if last_ms <= 0 {
        return t!("henüz yedeklenmedi").to_string();
    }
    format!("{} {}", t!("Son yedek:"), crate::undo::ago(UNIX_EPOCH + Duration::from_millis(last_ms as u64)))
}

/// Settings › Files › Backups.
pub fn page(p: &Palette, cx: &mut App) -> Vec<AnyElement> {
    let backups = cx.global::<crate::settings::Settings>().backups.clone();
    let mut v: Vec<AnyElement> = Vec::new();
    v.push(card(
        p,
        L::FolderSync,
        t!("Klasör yedekleri"),
        Some(t!("Bir klasör başka bir sürücüye ya da klasöre kopyalanır. Her yedeklemede yalnızca yeni ve değişen dosyalar kopyalanır; yedekten hiçbir şey silinmez, yanlışlıkla silinen bir dosya yedekte kalır.")),
        button("backup-add", p, t!("Yedek ekle…"), |_, cx| {
            pick_folder(t!("Yedeklenecek klasörü seçin"), cx, |source, cx| ask_and_run(source, cx));
        }),
    ));
    if backups.len() > 1 {
        let all = backups.clone();
        v.push(card(
            p,
            L::RefreshCw,
            t!("Hepsini şimdi yedekle"),
            None,
            button("backup-all", p, t!("Yedekle"), move |_, cx| {
                for b in &all {
                    run(b.source.clone(), b.dest.clone(), cx);
                }
            }),
        ));
    }
    if backups.is_empty() {
        return v;
    }
    v.push(section(p, t!("Yedekler")));
    for (i, b) in backups.into_iter().enumerate() {
        let title = rf_core::history::display_name(&b.source);
        let desc = format!("{} → {} · {}", b.source.display(), rf_core::backup::target_of(&b.source, &b.dest).display(), when(b.last_ms));
        let (s, d) = (b.source.clone(), b.dest.clone());
        let (rs, rd) = (b.source.clone(), b.dest.clone());
        let controls = gpui_kit::component::h_flex()
            .gap_2()
            .child(button(("backup-run", i), p, t!("Şimdi yedekle"), move |_, cx| run(s.clone(), d.clone(), cx)))
            .child(button(("backup-remove", i), p, t!("Kaldır"), move |_, cx| {
                crate::settings::update(cx, |st| st.backups.retain(|x| !(x.source == rs && x.dest == rd)));
            }))
            .into_any_element();
        v.push(card(p, L::HardDrive, &title, Some(&desc), controls));
    }
    v
}
