//! Settings › Files › Space cleaner (the owner, 2026-12-19): in one click, what people do by hand with Win+R `%temp%`, `temp` and
//! `prefetch` (select all, delete) and emptying the Recycle Bin, and then the list of what was deleted. The work is
//! [`rf_win::cleanup`]; this page holds the choices, the sizes found, the button and the report. Two more cards lead to the big
//! files and the duplicate files (the Disk usage page and its Duplicates tab, which delete to the Recycle Bin).
//!
//! Nothing starts by itself but the count of what each folder holds (reading only); cleaning asks first. In read-only mode (the trial
//! or license ended) the button says so instead (`license::blocked`).

use gpui_kit::assets::IconName as L;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use parking_lot::Mutex;
use rf_win::cleanup::{Elevated, Place, Report, Scan};

use crate::settings_view::{button, card, section, shell, switch};
use crate::t;
use crate::theme::Palette;

/// What the page knows.
#[derive(Default)]
struct State {
    /// The count of each folder, and of the Recycle Bin (items, bytes); `None` until counted.
    scans: Option<([Scan; 6], (u64, u64))>,
    /// Which of the places are on this PC (a browser that is not installed has no cache to show); known with `scans`.
    present: [bool; 6],
    counting: bool,
    /// Unticked choices (by default everything is ticked, as the owner does by hand).
    off: Vec<&'static str>,
    cleaning: bool,
    done: Option<Done>,
}

/// What a cleaning did.
struct Done {
    places: Vec<(Place, Report)>,
    /// The Recycle Bin: items and bytes it held, when it was emptied.
    bin: Option<(u64, u64)>,
    /// Windows' administrator prompt was answered no (the two Windows folders were left as they were).
    declined: bool,
    failed: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    // the browser caches and Windows Update's downloads are added later and start unticked (the owner, 2026-12-19: a new choice is
    // off until asked for; the three folders and the bin stay ticked as before)
    f(STATE.lock().get_or_insert_with(|| State { off: vec!["edge-cache", "chrome-cache", "windows-update"], ..State::default() }))
}

const BIN: &str = "bin";

fn on(key: &'static str) -> bool {
    with(|s| !s.off.contains(&key))
}

fn size(bytes: u64) -> String {
    rf_core::organize::summary::size_text(bytes)
}

/// Counts the folders and the bin, once per visit (again after cleaning).
fn count(cx: &mut App) {
    if with(|s| s.counting || s.scans.is_some()) {
        return;
    }
    with(|s| s.counting = true);
    cx.spawn(async move |cx| {
        let found = cx
            .background_executor()
            .spawn(async move {
                let scans = Place::ALL.map(|p| p.dir().map(|d| rf_win::cleanup::scan(&d)).unwrap_or_default());
                let present = Place::ALL.map(|p| p.dir().is_some_and(|d| d.is_dir()));
                let bin = rf_win::recycle::info().unwrap_or((0, 0));
                (scans, bin, present)
            })
            .await;
        with(|s| {
            s.scans = Some((found.0, found.1));
            s.present = found.2;
            s.counting = false;
        });
        let _ = cx.update(|cx| cx.refresh_windows());
    })
    .detach();
}

/// The button: asks, then cleans what is ticked.
fn clean(window: &mut Window, cx: &mut App) {
    if with(|s| s.cleaning) || crate::license::blocked(cx) {
        return;
    }
    let present = with(|s| if s.scans.is_some() { s.present } else { [true; 6] });
    let places: Vec<Place> = Place::ALL.into_iter().enumerate().filter(|(i, p)| on(p.key()) && present[*i]).map(|(_, p)| p).collect();
    let bin = on(BIN);
    if places.is_empty() && !bin {
        return;
    }
    let admin = places.iter().any(|p| p.needs_admin());
    let mut msg = t!("Seçilen klasörlerdeki geçici dosyalar kalıcı olarak silinir. Son bir saatte değişen dosyalar ve açık olanlar bırakılır.").to_string();
    if bin {
        msg.push_str("\n\n");
        msg.push_str(t!("Geri Dönüşüm Kutusu boşaltılır: içindekiler geri getirilemez."));
    }
    if admin {
        msg.push_str("\n\n");
        msg.push_str(t!("Windows klasörleri için Windows yönetici izni isteyecek."));
    }
    let rx = crate::prompt::ask(t!("Şimdi temizlensin mi?"), msg, window, cx);
    cx.spawn(async move |cx| {
        if !rx.await.unwrap_or(false) {
            return;
        }
        with(|s| {
            s.cleaning = true;
            s.done = None;
        });
        let _ = cx.update(|cx| cx.refresh_windows());
        let work_dir = crate::settings::path().and_then(|p| p.parent().map(std::path::Path::to_path_buf)).unwrap_or_else(std::env::temp_dir);
        let done = cx
            .background_executor()
            .spawn(async move {
                let mut out = Done { places: Vec::new(), bin: None, declined: false, failed: false };
                // the administrator's folders first, in one prompt
                let admin: Vec<Place> = places.iter().copied().filter(|p| p.needs_admin()).collect();
                if !admin.is_empty() {
                    match rf_win::cleanup::clean_elevated(&admin, &work_dir) {
                        Elevated::Done(r) => out.places.extend(r),
                        Elevated::Declined => out.declined = true,
                        Elevated::Failed => out.failed = true,
                    }
                }
                let keep_after = std::time::SystemTime::now() - rf_win::cleanup::KEEP_NEWER_THAN;
                for p in places.iter().copied().filter(|p| !p.needs_admin()) {
                    if let Some(dir) = p.dir() {
                        out.places.insert(0, (p, rf_win::cleanup::clean(&dir, keep_after)));
                    }
                }
                if bin {
                    let held = rf_win::recycle::info().unwrap_or((0, 0));
                    if held.0 == 0 || rf_win::recycle::empty(false).is_ok() {
                        out.bin = Some(held);
                    } else {
                        out.failed = true;
                    }
                }
                log::info!(
                    "cleaner: freed {} in {} files (bin: {:?}; declined {}, failed {})",
                    out.places.iter().map(|(_, r)| r.bytes()).sum::<u64>(),
                    out.places.iter().map(|(_, r)| r.files()).sum::<u64>(),
                    out.bin,
                    out.declined,
                    out.failed
                );
                out
            })
            .await;
        with(|s| {
            s.cleaning = false;
            s.done = Some(done);
            // counted again: what is left now
            s.scans = None;
        });
        let _ = cx.update(|cx| {
            count(cx);
            cx.refresh_windows();
        });
    })
    .detach();
}

fn place_name(p: Place) -> &'static str {
    match p {
        Place::UserTemp => t!("Geçici dosyalarınız (%temp%)"),
        Place::WindowsTemp => t!("Windows geçici dosyaları (temp)"),
        Place::Prefetch => t!("Prefetch"),
        Place::EdgeCache => t!("Microsoft Edge önbelleği"),
        Place::ChromeCache => t!("Google Chrome önbelleği"),
        Place::WindowsUpdate => t!("Windows Update artıkları"),
    }
}

fn place_desc(p: Place) -> &'static str {
    match p {
        Place::UserTemp => t!("Programların sizin için bıraktığı geçici dosyalar."),
        Place::WindowsTemp => t!("Windows'un ve kurulumların geçici dosyaları. Yönetici izni ister."),
        Place::Prefetch => t!("Windows'un programları hızlı açmak için tuttuğu notlar. Windows bunları yeniden yazar; programların ilk açılışı biraz yavaş olabilir. Yönetici izni ister."),
        Place::EdgeCache | Place::ChromeCache => t!("Ziyaret ettiğiniz sitelerin resimleri ve betikleri; gerektiğinde yeniden indirilir. Çerezler, parolalar ve geçmiş silinmez. Tarayıcı açıksa kullandığı dosyalar bırakılır."),
        Place::WindowsUpdate => t!("Kurulmuş güncellemelerin indirilen dosyaları. Kurulmakta olan bir güncellemenin dosyaları bırakılır. Yönetici izni ister."),
    }
}

fn found_text(s: &Scan) -> String {
    if !s.readable {
        return t!("Boyut temizledikten sonra görünür").to_string();
    }
    format!("{} · {} {}", size(s.bytes), s.files, t!("dosya"))
}

pub fn page(p: &Palette, cx: &mut App) -> Vec<AnyElement> {
    if !crate::settings_view::collecting() {
        count(cx);
    }
    let (scans, cleaning, has_done) = with(|s| (s.scans, s.cleaning, s.done.is_some()));
    let mut v = Vec::new();

    // the headline: what can be freed, and the one button
    let known: u64 = scans.map_or(0, |(sc, bin)| {
        Place::ALL.iter().zip(sc.iter()).filter(|(p, s)| on(p.key()) && s.readable).map(|(_, s)| s.bytes).sum::<u64>() + if on(BIN) { bin.1 } else { 0 }
    });
    let headline = match (scans, cleaning) {
        (_, true) => t!("Temizleniyor…").to_string(),
        (None, _) => t!("Bilgisayar taranıyor…").to_string(),
        (Some(_), _) => format!("{} {}", size(known), t!("boşaltılabilir")),
    };
    let action = if cleaning {
        div().text_sm().text_color(p.text_secondary).child(t!("Lütfen bekleyin")).into_any_element()
    } else {
        button("cleaner-go", p, t!("Şimdi temizle"), clean)
    };
    v.push(
        shell(p)
            .child(
                h_flex()
                    .p_4()
                    .gap_3()
                    .items_center()
                    .child(Icon::new(L::Sparkles).size(px(26.)).text_color(p.accent))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(headline))
                            .child(div().text_xs().text_color(p.text_secondary).child(t!("Geçici dosyalar, Prefetch ve Geri Dönüşüm Kutusu tek tıkla. Ardından neyin silindiğini görürsünüz."))),
                    )
                    .child(action),
            )
            .into_any_element(),
    );

    // what is cleaned
    v.push(section(p, t!("Temizlenecekler")));
    let present = with(|s| s.present);
    for (i, place) in Place::ALL.into_iter().enumerate() {
        // a place that is not on this PC (no Chrome, say) is not shown once counted
        if scans.is_some() && !present[i] {
            continue;
        }
        let key = place.key();
        let found = scans.map(|(sc, _)| found_text(&sc[i])).unwrap_or_else(|| t!("Sayılıyor…").to_string());
        let desc = format!("{}\n{found}", place_desc(place));
        let control = switch(("cleaner-pick", i), p, on(key), move |_, cx| {
            with(|s| {
                if !s.off.contains(&key) {
                    s.off.push(key);
                } else {
                    s.off.retain(|k| *k != key);
                }
            });
            cx.refresh_windows();
        });
        v.push(card(p, if place.needs_admin() { L::ShieldCheck } else { L::Folder }, place_name(place), Some(&desc), control));
    }
    let bin_found = scans.map(|(_, (n, b))| format!("{} · {n} {}", size(b), t!("öğe"))).unwrap_or_else(|| t!("Sayılıyor…").to_string());
    let bin_desc = format!("{}\n{bin_found}", t!("Silinip kutuda bekleyen dosyalar. Boşaltılınca geri getirilemez."));
    v.push(card(
        p,
        L::Trash,
        t!("Geri Dönüşüm Kutusu"),
        Some(&bin_desc),
        switch("cleaner-pick-bin", p, on(BIN), |_, cx| {
            with(|s| {
                if !s.off.contains(&BIN) {
                    s.off.push(BIN);
                } else {
                    s.off.retain(|k| *k != BIN);
                }
            });
            cx.refresh_windows();
        }),
    ));

    // what was deleted
    if has_done {
        v.push(section(p, t!("Silinenler")));
        v.extend(report(p));
    }

    // more space: the big files and the duplicates (the Disk usage page; both delete to the Recycle Bin)
    v.push(section(p, t!("Daha fazla yer açın")));
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let root = std::path::PathBuf::from(format!("{system}\\"));
    let big = root.clone();
    v.push(card(
        p,
        L::ChartPie,
        t!("Büyük dosyaları bul"),
        Some(t!("Diskte en çok yer tutan klasörler ve dosyalar, büyükten küçüğe.")),
        button("cleaner-big", p, t!("Aç"), move |_, cx| {
            crate::open_main_window(Some(rf_core::Location::DiskUsage(big.clone())), None, None, cx);
        }),
    ));
    v.push(card(
        p,
        L::Copy,
        t!("Yinelenen dosyaları bul"),
        Some(t!("Aynı içerikteki dosyalar: Disk kullanımı sayfasında Yinelenenler sekmesini açın. Fazlalar Geri Dönüşüm Kutusu'na gider.")),
        button("cleaner-dupes", p, t!("Aç"), move |_, cx| {
            crate::open_main_window(Some(rf_core::Location::DiskUsage(root.clone())), None, None, cx);
        }),
    ));
    v
}

/// The most items listed; the rest are counted.
const LISTED: usize = 200;

fn report(p: &Palette) -> Vec<AnyElement> {
    with(|s| {
        let Some(done) = &s.done else { return Vec::new() };
        let mut v = Vec::new();
        let freed: u64 = done.places.iter().map(|(_, r)| r.bytes()).sum::<u64>() + done.bin.map_or(0, |b| b.1);
        let files: u64 = done.places.iter().map(|(_, r)| r.files()).sum::<u64>() + done.bin.map_or(0, |b| b.0);
        let mut lines = v_flex().p_4().gap_1().child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{} {} · {files} {}", size(freed), t!("boşaltıldı"), t!("öğe"))));
        for (place, r) in &done.places {
            let mut line = format!("{}: {} · {} {}", place_name(*place), size(r.bytes()), r.files(), t!("dosya"));
            if r.left > 0 {
                line.push_str(&format!(" · {} {}", r.left, t!("dosya kullanımda ya da yeni, bırakıldı")));
            }
            lines = lines.child(div().text_sm().text_color(p.text_secondary).child(line));
        }
        if let Some((n, b)) = done.bin {
            lines = lines.child(div().text_sm().text_color(p.text_secondary).child(format!("{}: {} · {n} {}", t!("Geri Dönüşüm Kutusu"), size(b), t!("öğe"))));
        }
        if done.declined {
            lines = lines.child(div().text_sm().text_color(p.danger).child(t!("Yönetici izni verilmedi: Windows klasörleri olduğu gibi bırakıldı.")));
        }
        if done.failed {
            lines = lines.child(div().text_sm().text_color(p.danger).child(t!("Bir kısmı temizlenemedi. Ayrıntılar günlük dosyasında.")));
        }
        v.push(shell(p).child(lines).into_any_element());

        // the items, biggest first across the folders
        let mut items: Vec<(&std::path::Path, u64, bool)> = done.places.iter().flat_map(|(_, r)| r.removed.iter().map(|i| (i.path.as_path(), i.bytes, i.is_dir))).collect();
        items.sort_by(|a, b| b.1.cmp(&a.1));
        if !items.is_empty() {
            let mut list = v_flex().p_3().gap_0p5();
            for (path, bytes, is_dir) in items.iter().take(LISTED) {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.display().to_string());
                let parent = path.parent().map(|d| d.display().to_string()).unwrap_or_default();
                list = list.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(Icon::new(if *is_dir { L::Folder } else { L::File }).size(px(14.)).text_color(p.text_tertiary))
                        .child(div().flex_1().min_w_0().truncate().text_sm().child(name))
                        .child(div().max_w(px(260.)).truncate().text_xs().text_color(p.text_tertiary).child(parent))
                        .child(div().w(px(80.)).text_right().text_xs().text_color(p.text_secondary).child(size(*bytes))),
                );
            }
            if items.len() > LISTED {
                list = list.child(div().pt_1().text_xs().text_color(p.text_tertiary).child(format!("{} {}", items.len() - LISTED, t!("öğe daha"))));
            }
            v.push(shell(p).when(items.len() > 12, |d| d.max_h(px(420.))).child(div().id("cleaner-list").overflow_y_scroll().child(list)).into_any_element());
        }
        v
    })
}
