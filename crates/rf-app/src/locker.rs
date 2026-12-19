//! Locking with a password, the interface side (the owner, 2026-12-19: "every file and folder can be locked, directly, without a
//! zip; and drives; and the password can be removed"). The encryption is `rf_core::lock`; the jobs run in the Status Center
//! (`status_center::lock_items`, `unlock_items`).
//!
//! OPENING A LOCKED FILE. A double click asks the password and writes the plain file into a folder of its own under the temp
//! folder, then opens it with its program. After `Settings::lock_relock_minutes` (and only once no program holds it any more) the
//! copy is locked back into the locked file if it was changed, then overwritten and deleted; copies left by a crash are wiped at the
//! next start. The key stays in memory only while a copy is open.
//!
//! DRIVES. Encrypting a whole drive is BitLocker's work, Windows' own (a mistake there would cost the whole drive): the drive's menu
//! offers Windows' own BitLocker commands, which ask for administrator rights themselves. Windows Home has no BitLocker: then the
//! menu says so instead.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::assets::IconName as L;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use parking_lot::Mutex;

use crate::fluent_menu::{Item, MenuIcon};
use crate::settings_view::{button, card, section};
use crate::t;
use crate::theme::Palette;

/// A plain copy of a locked file, open in a program.
struct Opened {
    temp: PathBuf,
    locked: PathBuf,
    /// What locks it back the way it was (same password and recovery code), without asking again.
    sealer: rf_core::lock::Sealer,
    at: Instant,
    stamp: Option<(u64, SystemTime)>,
}

static OPENED: Mutex<Vec<Opened>> = Mutex::new(Vec::new());
static TICKING: AtomicBool = AtomicBool::new(false);

/// The folder the plain copies are written into.
fn temp_root() -> PathBuf {
    std::env::temp_dir().join("dsexplorer-unlocked")
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// At start: plain copies a crash left behind are wiped.
pub fn init(_cx: &mut App) {
    std::thread::spawn(|| {
        let root = temp_root();
        if root.exists() {
            let left: Vec<PathBuf> = std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path()).collect();
            let _ = rf_core::shred::shred(&left, &AtomicBool::new(false), &mut |_, _, _| {});
        }
    });
}

/// Asks a new password twice, then gives it to `then`.
fn ask_new_password(heading: &'static str, what: String, then: Rc<dyn Fn(String, &mut App)>, first: Option<String>, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Kind};
    let again = first.is_some();
    let title = if again { t!("Parolayı tekrar girin") } else { heading };
    let msg = format!(
        "{what} — {}",
        t!("Dosyalar oldukları yerde şifrelenir. Parolayı unutursanız yalnızca kurtarma anahtarı açabilir.")
    );
    let label = if again { t!("Kilitle") } else { t!("Devam") };
    crate::prompt::show_secret(
        title,
        Some(msg),
        t!("Parola").to_string(),
        vec![
            Button::new(label, Kind::Primary, move |text, window, cx| {
                let pw = text.unwrap_or_default();
                if pw.is_empty() {
                    return Err(t!("Parola boş olamaz").into());
                }
                match &first {
                    None => {
                        let (w, f) = (what.clone(), then.clone());
                        window.defer(cx, move |window, cx| ask_new_password(heading, w, f, Some(pw), window, cx));
                    }
                    Some(p) if *p == pw => then(pw, cx),
                    Some(_) => return Err(t!("Parolalar eşleşmiyor").into()),
                }
                Ok(())
            }),
            Button::cancel(),
        ],
        window,
        cx,
    );
}

/// Asks the password of something locked, then gives it to `then`.
fn ask_password(title: &'static str, what: String, then: Rc<dyn Fn(String, &mut App)>, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Kind};
    crate::prompt::show_secret(
        title,
        Some(what),
        t!("Parola ya da kurtarma anahtarı").to_string(),
        vec![
            Button::new(t!("Tamam"), Kind::Primary, move |text, _, cx| {
                let pw = text.unwrap_or_default();
                if pw.is_empty() {
                    return Err(t!("Parola boş olamaz").into());
                }
                then(pw, cx);
                Ok(())
            }),
            Button::cancel(),
        ],
        window,
        cx,
    );
}

fn names(items: &[PathBuf]) -> String {
    match items {
        [one] => rf_core::history::display_name(one),
        _ => crate::i18n::items(items.len()),
    }
}

/// "Lock with a password…" on `items`.
pub fn lock(items: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    if crate::license::blocked(cx) || items.is_empty() {
        return;
    }
    let what = names(&items);
    let then: Rc<dyn Fn(String, &mut App)> = Rc::new(move |pw: String, cx: &mut App| {
        let items = items.clone();
        // (called from the dialog's button, inside its window's update: the next dialog is asked once that is over)
        cx.defer(move |cx| {
            if let Some(w) = cx.active_window().or_else(|| crate::workspace::main_windows(cx).into_iter().next()) {
                let _ = w.update(cx, move |_, window, cx| ask_recovery(items, pw, window, cx));
            }
        });
    });
    ask_new_password(t!("Parolayla kilitle"), what, then, None, window, cx);
}

/// After the password: a recovery key, which opens the files when the password is forgotten (the owner, 2026-12-19). It is saved
/// to a text file the user picks, or copied, or left out.
fn ask_recovery(items: Vec<PathBuf>, password: String, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Kind};
    let code = match rf_core::lock::new_recovery_code() {
        Ok(c) => c,
        Err(e) => {
            log::warn!("recovery code: {e:#}");
            crate::status_center::lock_items(cx, items, password, None);
            return;
        }
    };
    let msg = t!("Parolayı unutursanız bu anahtar dosyaları açar. Onu kilitli dosyaların yanında değil, güvenli bir yerde saklayın (başka bir sürücüde ya da kâğıtta). Anahtarı olmayan ve parolası unutulan dosyalar açılamaz.").to_string();
    let save = {
        let (items, password, code) = (items.clone(), password.clone(), code.clone());
        Button::new(t!("Dosyaya kaydet ve kilitle"), Kind::Primary, move |_, _, cx| {
            let (items, password, code) = (items.clone(), password.clone(), code.clone());
            let dir = rf_win::KnownFolder::Documents.path().unwrap_or_else(std::env::temp_dir);
            let rx = cx.prompt_for_new_path(&dir, Some(&format!("{}.txt", t!("DS Explorer kurtarma anahtarı"))));
            let text = format!(
                "{}\r\n\r\n{}: {}\r\n{}: {}\r\n\r\n{}\r\n",
                t!("DS Explorer kurtarma anahtarı"),
                t!("Kilitlenenler"),
                names(&items),
                t!("Anahtar"),
                code,
                t!("Parolayı unutursanız: kilitli dosyaya çift tıklayın ya da Güvenlik › Parolayı kaldır'ı seçin ve parola yerine bu anahtarı yazın.")
            );
            cx.spawn(async move |cx| {
                let Ok(Ok(Some(target))) = rx.await else { return };
                let written = cx.background_spawn(async move { std::fs::write(&target, text) }).await;
                let _ = cx.update(|cx| match written {
                    Ok(()) => crate::status_center::lock_items(cx, items, password, Some(code)),
                    Err(e) => crate::status_center::done_notice(cx, format!("{} {e}", t!("Kurtarma anahtarı kaydedilemedi; hiçbir şey kilitlenmedi."))),
                });
            })
            .detach();
            Ok(())
        })
    };
    let copy = {
        let (items, password, code) = (items.clone(), password.clone(), code.clone());
        Button::new(t!("Kopyala ve kilitle"), Kind::Normal, move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
            crate::status_center::lock_items(cx, items.clone(), password.clone(), Some(code.clone()));
            Ok(())
        })
    };
    let without = Button::new(t!("Anahtarsız kilitle"), Kind::Normal, move |_, _, cx| {
        crate::status_center::lock_items(cx, items.clone(), password.clone(), None);
        Ok(())
    });
    crate::prompt::show(t!("Kurtarma anahtarı"), Some(msg), Some((code, String::new())), vec![save, copy, without, Button::cancel()], window, cx);
}

/// "Change password…" on `items`: the current password (or the recovery key), then the new one twice. Only each file's password
/// slot is rewritten; the recovery key, when there is one, keeps working.
pub fn change_password(items: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    if items.is_empty() || crate::license::blocked(cx) {
        return;
    }
    let what = names(&items);
    let what2 = what.clone();
    ask_password(
        t!("Şu anki parola"),
        what,
        Rc::new(move |old: String, cx: &mut App| {
            let (items, what) = (items.clone(), what2.clone());
            let then: Rc<dyn Fn(String, &mut App)> = Rc::new(move |new: String, cx: &mut App| crate::status_center::rekey_items(cx, items.clone(), old.clone(), new));
            cx.defer(move |cx| {
                if let Some(w) = cx.active_window().or_else(|| crate::workspace::main_windows(cx).into_iter().next()) {
                    let _ = w.update(cx, move |_, window, cx| ask_new_password(t!("Yeni parola"), what, then, None, window, cx));
                }
            });
        }),
        window,
        cx,
    );
}

/// "Remove password…" on `items` (locked files, or folders with locked files in them).
pub fn remove_password(items: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    if items.is_empty() {
        return;
    }
    let what = names(&items);
    ask_password(t!("Parolayı kaldır"), what, Rc::new(move |pw: String, cx: &mut App| crate::status_center::unlock_items(cx, items.clone(), pw)), window, cx);
}

/// Whether a menu should offer "Remove password" for `items`: a locked file, or a folder kept in the list of locked items.
pub fn any_locked(items: &[PathBuf], cx: &App) -> bool {
    let listed = &cx.global::<crate::settings::Settings>().locked_items;
    items.iter().any(|p| rf_core::lock::is_locked(p) || listed.contains(p))
}

/// A double click on a locked file: the password, then a plain copy opened with its program.
pub fn open_locked(path: PathBuf, window: &mut Window, cx: &mut App) {
    let what = rf_core::history::display_name(&path);
    ask_password(
        t!("Kilitli dosyayı aç"),
        what,
        Rc::new(move |pw: String, cx: &mut App| {
            let locked = path.clone();
            let (tx, rx) = futures::channel::oneshot::channel::<Result<(), String>>();
            std::thread::spawn(move || {
                let _ = tx.send(open_copy(&locked, &pw).map_err(|e| crate::status_center::lock_error_text(&e)));
            });
            cx.spawn(async move |cx| {
                match rx.await {
                    Ok(Ok(())) => {
                        let _ = cx.update(|cx| start_ticking(cx));
                    }
                    Ok(Err(why)) => {
                        let _ = cx.update(|cx| crate::status_center::done_notice(cx, format!("{} {why}", t!("Kilitli dosya açılamadı:"))));
                    }
                    Err(_) => {}
                }
            })
            .detach();
        }),
        window,
        cx,
    );
}

/// [`open_locked`] from where no window is at hand (a double click in a list): asked over the active window.
pub fn open_locked_anywhere(path: PathBuf, cx: &mut App) {
    let Some(w) = cx.active_window().or_else(|| crate::workspace::main_windows(cx).into_iter().next()) else { return };
    let _ = w.update(cx, |_, window, cx| open_locked(path, window, cx));
}

/// Writes the plain copy of `locked` and opens it (on a worker thread).
fn open_copy(locked: &Path, password: &str) -> anyhow::Result<()> {
    let mut keys = rf_core::lock::Keys::new(password);
    let sealer = rf_core::lock::Sealer::of(locked, &mut keys)?;
    let plain_name = rf_core::lock::plain_path(locked).and_then(|p| p.file_name().map(|n| n.to_owned())).ok_or(rf_core::lock::LockError::NotLocked)?;
    // a folder of its own for each copy: two locked files of the same name can be open at once
    let dir = temp_root().join(format!("{:x}", SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos())));
    std::fs::create_dir_all(&dir)?;
    let temp = dir.join(plain_name);
    rf_core::lock::decrypt_file(locked, &temp, &mut keys, &AtomicBool::new(false)).inspect_err(|_| {
        let _ = std::fs::remove_dir(&dir);
    })?;
    let opened = Opened { stamp: stamp(&temp), temp: temp.clone(), locked: locked.to_path_buf(), sealer, at: Instant::now() };
    OPENED.lock().push(opened);
    rf_win::shell::open(&temp)?;
    Ok(())
}

/// Whether a program still holds `path` (it cannot be opened for writing with nobody else let in).
fn in_use(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(path).is_err()
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// Locks back and wipes the copies whose time is up (`minutes`; 0: only `all`), or every copy (`all`, when DS Explorer closes).
fn relock_due(minutes: u32, all: bool) {
    let due: Vec<Opened> = {
        let mut list = OPENED.lock();
        let (due, keep): (Vec<Opened>, Vec<Opened>) = std::mem::take(&mut *list).into_iter().partition(|o| {
            all || (minutes > 0 && o.at.elapsed() >= Duration::from_secs(minutes as u64 * 60) && !in_use(&o.temp))
        });
        *list = keep;
        due
    };
    for o in due {
        if o.temp.exists() && stamp(&o.temp) != o.stamp
            && let Err(e) = rf_core::lock::relock_into(&o.temp, &o.locked, &o.sealer, &AtomicBool::new(false))
        {
            // the changes could not go back: the copy stays (and is listed again), rather than losing the user's work
            log::warn!("relock {}: {e:#}", o.locked.display());
            OPENED.lock().push(Opened { at: Instant::now(), ..o });
            continue;
        }
        let _ = rf_core::shred::shred(std::slice::from_ref(&o.temp), &AtomicBool::new(false), &mut |_, _, _| {});
        if let Some(dir) = o.temp.parent() {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

fn start_ticking(cx: &mut App) {
    if TICKING.swap(true, Ordering::SeqCst) {
        return;
    }
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(30)).await;
            let minutes = cx.update(|cx| cx.global::<crate::settings::Settings>().lock_relock_minutes);
            cx.background_spawn(async move { relock_due(minutes, false) }).await;
        }
    })
    .detach();
}

/// When DS Explorer closes: every open copy locked back and wiped.
pub fn on_quit() {
    relock_due(0, true);
}

/// The drive menu's BitLocker rows for the drive root `drive` ("E:\").
pub fn bitlocker_items(drive: &Path) -> Vec<Item> {
    let has = rf_win::fileactions::has_verb(drive, "encrypt-bde-elev") || rf_win::fileactions::has_verb(drive, "encrypt-bde");
    let mut v = Vec::new();
    if !has && !rf_win::fileactions::has_verb(drive, "manage-bde") && !rf_win::fileactions::has_verb(drive, "unlock-bde") {
        v.push(Item::action(t!("BitLocker bu Windows sürümünde yok (Windows Home)"), MenuIcon::None, |_, _| {}).enabled(false));
        return v;
    }
    let verb_row = |label: &'static str, ic: L, verb: &'static str, drive: &Path| {
        let d = drive.to_path_buf();
        Item::action(label, MenuIcon::Lucide(ic), move |_, cx| {
            let d = d.clone();
            let (tx, rx) = futures::channel::oneshot::channel::<bool>();
            rf_win::sta::run(move |owner| {
                let r = rf_win::ctxmenu::invoke_verb(owner, &rf_win::ctxmenu::ShellTarget::One(d), verb, (0, 0));
                if let Err(e) = &r {
                    log::warn!("bitlocker {verb}: {e:#}");
                }
                let _ = tx.send(r.is_ok());
            });
            cx.spawn(async move |cx| {
                if let Ok(false) = rx.await {
                    let _ = cx.update(|cx| crate::status_center::done_notice(cx, t!("Windows BitLocker'ı açamadı.").to_string()));
                }
            })
            .detach();
        })
    };
    if rf_win::fileactions::has_verb(drive, "unlock-bde") {
        v.push(verb_row(t!("Sürücünün kilidini aç…"), L::LockOpen, "unlock-bde", drive));
    }
    if has {
        let verb = if rf_win::fileactions::has_verb(drive, "encrypt-bde-elev") { "encrypt-bde-elev" } else { "encrypt-bde" };
        v.push(verb_row(t!("Sürücüyü BitLocker ile kilitle…"), L::Lock, verb, drive));
    }
    if rf_win::fileactions::has_verb(drive, "manage-bde") {
        // (BitLocker's own window: change the password, or turn BitLocker off, which takes the password off the drive)
        v.push(verb_row(t!("BitLocker'ı yönet (parolayı değiştir veya kaldır)…"), L::ShieldCheck, "manage-bde", drive));
    }
    v
}

/// The rows of the item menu's "Security" submenu for `items` (`single_dir`: one folder, which can also be backed up).
pub fn menu_items(items: &[PathBuf], single_dir: bool, cx: &App) -> Vec<Item> {
    let mut v = Vec::new();
    let locked = any_locked(items, cx);
    let all_locked_files = items.iter().all(|p| rf_core::lock::is_locked(p));
    if !all_locked_files {
        let l = items.to_vec();
        v.push(Item::action(t!("Parolayla kilitle…"), MenuIcon::Lucide(L::Lock), move |w, cx| lock(l.clone(), w, cx)));
    }
    if locked {
        if let [one] = items
            && rf_core::lock::is_locked(one)
        {
            let p = one.clone();
            v.push(Item::action(t!("Kilitli dosyayı aç…"), MenuIcon::Lucide(L::LockOpen), move |w, cx| open_locked(p.clone(), w, cx)));
        }
        let l = items.to_vec();
        v.push(Item::action(t!("Parolayı değiştir…"), MenuIcon::Lucide(L::KeyRound), move |w, cx| change_password(l.clone(), w, cx)));
        let l = items.to_vec();
        v.push(Item::action(t!("Parolayı kaldır…"), MenuIcon::Lucide(L::LockOpen), move |w, cx| remove_password(l.clone(), w, cx)));
    }
    // DS Explorer's secure delete (`secure_delete`: written over, then deleted), here beside the lock
    v.push(Item::Separator);
    let s = items.to_vec();
    v.push(Item::action(t!("Güvenli sil…"), MenuIcon::Lucide(L::ShieldAlert), move |w, cx| crate::secure_delete::ask(s.clone(), w, cx)));
    if single_dir && let [dir] = items {
        let d = dir.clone();
        v.push(Item::Separator);
        v.push(Item::action(t!("Yedekle…"), MenuIcon::Lucide(L::FolderSync), move |_, cx| crate::backup::ask_and_run(d.clone(), cx)));
    }
    v
}

/// Settings › Tools › Privacy: what is locked, and how long an opened locked file stays open.
pub fn page(p: &Palette, cx: &mut App) -> Vec<AnyElement> {
    let s = cx.global::<crate::settings::Settings>();
    let items = s.locked_items.clone();
    let minutes = s.lock_relock_minutes;
    let mut v: Vec<AnyElement> = Vec::new();
    v.push(card(
        p,
        L::Lock,
        t!("Parolayla kilitleme"),
        Some(t!("Bir dosyaya ya da klasöre sağ tıklayıp Güvenlik › Parolayla kilitle'yi seçin. Dosyalar oldukları yerde AES-256 ile şifrelenir (zip gerekmez); adlarının sonuna .dslock eklenir. Açmak için çift tıklayın, parolayı kaldırmak için Güvenlik › Parolayı kaldır.")),
        div().into_any_element(),
    ));
    v.push(card(
        p,
        L::Timer,
        t!("Açılan kilitli dosya yeniden kilitlensin"),
        Some(t!("Açtığınız kilitli dosyanın geçici kopyası bu süreden sonra, onu tutan program kapandığında silinir; yaptığınız değişiklikler kilitli dosyaya geri yazılır.")),
        crate::settings_view::dropdown(
            "lock-relock",
            p,
            minutes,
            vec![
                (5, t!("5 dakika sonra").into()),
                (10, t!("10 dakika sonra").into()),
                (30, t!("30 dakika sonra").into()),
                (60, t!("1 saat sonra").into()),
                (0, t!("DS Explorer kapanınca").into()),
            ],
            |s, v| s.lock_relock_minutes = v,
        ),
    ));
    v.push(card(
        p,
        L::HardDrive,
        t!("Sürücüleri kilitleme"),
        Some(t!("Bütün bir sürücü (USB bellek dahil) Windows'un kendi BitLocker'ı ile kilitlenir: sürücüye sağ tıklayıp Güvenlik'i seçin. Windows Home'da BitLocker yoktur.")),
        div().into_any_element(),
    ));
    if items.is_empty() {
        return v;
    }
    v.push(section(p, t!("Kilitli öğeler")));
    for (i, item) in items.into_iter().enumerate() {
        let title = rf_core::history::display_name(&item);
        let gone = !item.exists();
        let desc = if gone { format!("{} · {}", item.display(), t!("artık burada değil")) } else { item.display().to_string() };
        let (open, unlock, forget) = (item.clone(), item.clone(), item.clone());
        let controls = gpui_kit::component::h_flex()
            .gap_2()
            .when(!gone, |d| {
                d.child(button(("locked-show", i), p, t!("Konumu aç"), move |w, cx| crate::workspace::show_in_folder_from(w.window_handle(), &open, cx)))
                    .child(button(("locked-unlock", i), p, t!("Parolayı kaldır…"), move |w, cx| remove_password(vec![unlock.clone()], w, cx)))
            })
            .when(gone, |d| {
                d.child(button(("locked-forget", i), p, t!("Listeden kaldır"), move |_, cx| {
                    crate::settings::update(cx, |s| s.locked_items.retain(|x| *x != forget));
                }))
            })
            .into_any_element();
        v.push(card(p, if item.is_dir() { L::Folder } else { L::FileLock }, &title, Some(&desc), controls));
    }
    v
}
