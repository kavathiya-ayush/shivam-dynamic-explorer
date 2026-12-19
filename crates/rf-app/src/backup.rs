//! Folder backups (the owner, 2026-12-19): the right-click menu's "Back up…" on a folder, and the Settings page that lists the
//! backups with "Back up now". The copying is `rf_core::backup` (only what is new or changed, nothing deleted at the destination),
//! run in the Status Center (`status_center::run_backup`).

use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use gpui_kit::assets::IconName as L;
use gpui_kit::*;

use crate::settings::{BackupPair, BackupWhen};
use crate::settings_view::{button, card, section};
use crate::t;
use crate::theme::Palette;

/// Asks Windows' folder dialog for a folder, then gives it to `then` on the interface thread.
pub(crate) fn pick_folder(title: &'static str, cx: &mut App, then: impl FnOnce(PathBuf, &mut App) + 'static) {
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
    let pair = BackupPair { source: source.clone(), dest: dest.clone(), last_ms: 0, when: crate::settings::BackupWhen::Manual, keep: 0 };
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
    let keep = cx.global::<crate::settings::Settings>().backups.iter().find(|b| b.source == source && b.dest == dest).map_or(0, |b| b.keep);
    RUNNING.lock().push((source.clone(), dest.clone()));
    crate::status_center::run_backup(
        cx,
        source,
        dest,
        keep as usize,
        Some(Box::new(move |ok, cx: &mut App| {
            RUNNING.lock().retain(|(a, b)| !(*a == s && *b == d));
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

/// Backups running now, by (source, destination): the schedule does not start one twice.
static RUNNING: parking_lot::Mutex<Vec<(PathBuf, PathBuf)>> = parking_lot::Mutex::new(Vec::new());

/// Whether a backup's destination can be written to now: its drive is plugged in (the folder itself is made by the backup).
fn dest_there(dest: &std::path::Path) -> bool {
    dest.ancestors().last().is_some_and(|root| root.exists())
}

/// Which scheduled backups are due (`now_ms`; `was_there`: the destinations that were there at the last look).
fn due(pairs: &[BackupPair], now_ms: i64, there: &[bool], was_there: &[bool]) -> Vec<usize> {
    const DAY_MS: i64 = 24 * 60 * 60 * 1000;
    pairs
        .iter()
        .enumerate()
        .filter(|(i, b)| {
            let here = there.get(*i).copied().unwrap_or(false);
            match b.when {
                BackupWhen::Manual => false,
                BackupWhen::Daily => here && now_ms - b.last_ms >= DAY_MS,
                // (plugged in since the last look; the first look after start counts the drive as just plugged in only when the
                // backup is more than an hour old, so that each start does not copy again)
                BackupWhen::OnPlug => here && !was_there.get(*i).copied().unwrap_or(false) && now_ms - b.last_ms >= 60 * 60 * 1000,
            }
        })
        .map(|(i, _)| i)
        .collect()
}

/// The schedule: once a minute the backups set to run daily or when their drive is plugged in are looked at (the owner,
/// 2026-12-19). Nothing is looked at while no backup has a schedule.
pub fn start_schedule(cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut was_there: Vec<bool> = Vec::new();
        loop {
            cx.background_executor().timer(Duration::from_secs(60)).await;
            let pairs = cx.update(|cx| cx.global::<crate::settings::Settings>().backups.clone());
            if pairs.iter().all(|b| b.when == BackupWhen::Manual) {
                was_there.clear();
                continue;
            }
            let dests: Vec<PathBuf> = pairs.iter().map(|b| b.dest.clone()).collect();
            let there: Vec<bool> = cx.background_spawn(async move { dests.iter().map(|d| dest_there(d)).collect::<Vec<bool>>() }).await;
            let now = crate::organizer::now_ms();
            let run_now = due(&pairs, now, &there, &was_there);
            was_there = there;
            for i in run_now {
                let b = pairs[i].clone();
                if RUNNING.lock().iter().any(|(s, d)| *s == b.source && *d == b.dest) {
                    continue;
                }
                let _ = cx.update(|cx| run(b.source, b.dest, cx));
            }
        }
    })
    .detach();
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
        let (ws, wd) = (b.source.clone(), b.dest.clone());
        let (ks, kd) = (b.source.clone(), b.dest.clone());
        let keep_label = match b.keep {
            0 => t!("Eski sürümler: tutulmaz").to_string(),
            n => t!("Eski sürümler: son {n}").replace("{n}", &n.to_string()),
        };
        let schedule = match b.when {
            BackupWhen::Manual => t!("Zamanlama: elle"),
            BackupWhen::Daily => t!("Zamanlama: her gün"),
            BackupWhen::OnPlug => t!("Zamanlama: sürücü takılınca"),
        };
        let controls = gpui_kit::component::h_flex()
            .gap_2()
            // (a click goes to the next choice: by hand, every day, when the drive is plugged in)
            .child(button(("backup-when", i), p, schedule, move |_, cx| {
                crate::settings::update(cx, |st| {
                    if let Some(x) = st.backups.iter_mut().find(|x| x.source == ws && x.dest == wd) {
                        x.when = match x.when {
                            BackupWhen::Manual => BackupWhen::Daily,
                            BackupWhen::Daily => BackupWhen::OnPlug,
                            BackupWhen::OnPlug => BackupWhen::Manual,
                        };
                    }
                });
            }))
            // (older versions of changed files: none, the last 5, the last 20; a click goes to the next)
            .child(button(("backup-keep", i), p, keep_label, move |_, cx| {
                crate::settings::update(cx, |st| {
                    if let Some(x) = st.backups.iter_mut().find(|x| x.source == ks && x.dest == kd) {
                        x.keep = match x.keep {
                            0 => 5,
                            5 => 20,
                            _ => 0,
                        };
                    }
                });
            }))
            .child(button(("backup-run", i), p, t!("Şimdi yedekle"), move |_, cx| run(s.clone(), d.clone(), cx)))
            .child(button(("backup-remove", i), p, t!("Kaldır"), move |_, cx| {
                crate::settings::update(cx, |st| st.backups.retain(|x| !(x.source == rs && x.dest == rd)));
            }))
            .into_any_element();
        v.push(card(p, L::HardDrive, &title, Some(&desc), controls));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::{BackupPair, BackupWhen, due};

    fn pair(when: BackupWhen, last_ms: i64) -> BackupPair {
        BackupPair { source: "C:\\a".into(), dest: "E:\\b".into(), last_ms, when, keep: 0 }
    }

    #[test]
    fn a_schedule_runs_when_due_and_its_drive_is_there() {
        let day = 24 * 60 * 60 * 1000;
        let now = 10 * day;
        let pairs = [pair(BackupWhen::Manual, 0), pair(BackupWhen::Daily, now - day - 1), pair(BackupWhen::Daily, now - 1000), pair(BackupWhen::OnPlug, 0)];
        // every drive there, none there before: the old daily one and the plugged-in one
        assert_eq!(due(&pairs, now, &[true; 4], &[false; 4]), vec![1, 3]);
        // the drive was there at the last look already: not plugged in now
        assert_eq!(due(&pairs, now, &[true; 4], &[true; 4]), vec![1]);
        // no drive: nothing
        assert!(due(&pairs, now, &[false; 4], &[false; 4]).is_empty());
        // just backed up: not again on the next plug
        assert!(due(&[pair(BackupWhen::OnPlug, now - 1000)], now, &[true], &[false]).is_empty());
    }
}
