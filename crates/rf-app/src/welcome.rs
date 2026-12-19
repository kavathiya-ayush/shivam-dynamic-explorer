//! The welcome tour and "What's new" (the owner, 2026-12-19): most people never find DirectLook, Ferry or sending to a phone by
//! themselves, and those who find them during the trial are the ones who buy.
//!
//! * A new install: a few short cards at the first start, Next / Skip, the last one opening the space cleaner.
//! * An update: one card with what changed in this version ([`NOTES`]), once per version, only for versions that have notes.
//!
//! Both are the app's own dialog (`prompt::pick_rich`), a little after the window is up, and are noted in the settings so they do not
//! come again; the command palette's "Welcome tour" shows the tour any time.

use gpui_kit::assets::IconName as L;
use gpui_kit::*;

use crate::prompt::{Kind, Rich};
use crate::t;

/// What changed, by version: shown once after updating to it. A version with no entry shows nothing.
const NOTES: &[(&str, &[&str])] = &[(
    "1.3.11",
    &[
        "Yer temizleyici: geçici dosyalar, Prefetch ve Geri Dönüşüm Kutusu tek tıkla, ardından neyin silindiğinin listesi (Ayarlar › Dosyalar).",
        "Geri alma geçmişi: geri alınabilecek işlemlerin listesi (komut paleti, Ctrl+Shift+P).",
        "İndirilenleri düzenle: tek tıkla PDF'ler Belgeler'e, resimler Resimler'e (Ayarlar › Dosya düzenleyici).",
        "Resim sıkıştırıcı: sağ tık › Dönüştür › Sıkıştır; 500 KB altı, 1 MB altı ya da telefon için, asılları değişmeden.",
        "PDF araçları: birleştir, sayfalara ayır, döndür, sıkıştır (bir PDF'e sağ tık › Dönüştür).",
        "Klasör yedekleri ve parolayla kilitleme: bir klasöre sağ tık › Yedekle… ya da Parolayla kilitle….",
        "Daha hızlı: işaretçinin durduğu klasör tıklamadan önce okunur, klasör geçişleri akıcı bir animasyonla.",
        "Lisansı uzatma: aynı anahtar, eklenen süre; ödemeden sonra DS Explorer kendiliğinden etkinleşir.",
    ],
)];

/// After the window is up: the tour at a first start, else the notes of a version not seen yet.
pub fn start(cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
        let _ = cx.update(|cx| {
            let Some(handle) = cx.windows().into_iter().next() else { return };
            let s = cx.global::<crate::settings::Settings>().clone();
            let version = env!("CARGO_PKG_VERSION");
            if !s.welcome_done {
                // (someone who used DS Explorer before this version gets what is new, not the tour of what they know)
                let new_install = s.starts <= 1;
                crate::settings::update(cx, |s| {
                    s.welcome_done = true;
                    s.whats_new_seen = Some(version.to_string());
                });
                if new_install {
                    tour(handle, cx);
                } else {
                    whats_new(handle, version, cx);
                }
            } else if s.whats_new_seen.as_deref() != Some(version) {
                crate::settings::update(cx, |s| s.whats_new_seen = Some(version.to_string()));
                whats_new(handle, version, cx);
            }
        });
    })
    .detach();
}

/// One card of the tour: the symbol, the headline, the line under it, and what it says.
struct Step {
    icon: L,
    title: &'static str,
    line: &'static str,
    text: &'static str,
}

fn steps() -> [Step; 5] {
    [
        Step {
            icon: L::Sparkles,
            title: t!("DS Explorer'a hoş geldiniz"),
            line: t!("6 ay ücretsiz deneme: her özellik açık"),
            text: t!("Bir dakikada en kullanışlı özellikler. İstediğiniz an Geç'e basabilirsiniz; tur komut paletinde (Ctrl+Shift+P) her zaman var."),
        },
        Step {
            icon: L::Eye,
            title: t!("Açmadan bakın: DirectLook"),
            line: t!("Bir dosya seçin, Boşluk tuşuna basın"),
            text: t!("Resimler, videolar, PDF'ler ve belgeler anında önizlenir. Yeniden Boşluk'a basınca kapanır."),
        },
        Step {
            icon: L::Send,
            title: t!("Kablo olmadan gönderin"),
            line: t!("Ferry ve telefona gönder"),
            text: t!("Ferry, aynı ağdaki başka bir bilgisayara dosyayı doğrudan gönderir. Telefona gönder, bir QR kodla dosyayı telefonunuza aktarır. İkisi de sağ tık menüsünde."),
        },
        Step {
            icon: L::Search,
            title: t!("Anında bulun: HyperSearch"),
            line: t!("Yazmaya başlayın, sonuçlar gelir"),
            text: t!("Sürücülerinizdeki dosyaları adlarıyla anında bulur. Zip, 7z ve tar arşivlerini klasör gibi açar."),
        },
        Step {
            icon: L::Sparkles,
            title: t!("Yer açın: Yer temizleyici"),
            line: t!("Geçici dosyalar ve Geri Dönüşüm Kutusu tek tıkla"),
            text: t!("Neyin silindiğini tek tek gösterir. Büyük ve yinelenen dosyaları da bulur."),
        },
    ]
}

/// The tour, card by card (Next / Skip; the last card can open the space cleaner).
pub fn tour(handle: AnyWindowHandle, cx: &mut App) {
    cx.spawn(async move |cx| {
        let all = steps();
        let n = all.len();
        for (i, step) in all.into_iter().enumerate() {
            let last = i + 1 == n;
            let rich = Rich { symbol: step.icon, item: (step.icon, SharedString::from(step.line), Some(SharedString::from(format!("{} / {n}", i + 1)))), list: None };
            let labels = if last {
                vec![(SharedString::from(t!("Temizleyiciyi aç")), Kind::Primary), (SharedString::from(t!("Bitti")), Kind::Normal)]
            } else {
                vec![(SharedString::from(t!("İleri")), Kind::Primary), (SharedString::from(t!("Geç")), Kind::Normal)]
            };
            let Ok(rx) = handle.update(cx, |_, window, cx| crate::prompt::pick_rich(step.title, step.text.to_string(), Some(rich), labels, window, cx)) else { return };
            let pick = rx.await;
            if last {
                if pick == Ok(0) {
                    let _ = handle.update(cx, |_, window, cx| window.dispatch_action(Box::new(crate::actions::OpenCleaner), cx));
                }
                return;
            }
            if pick != Ok(0) {
                return;
            }
        }
    })
    .detach();
}

/// The notes of `version`, if it has any.
fn whats_new(handle: AnyWindowHandle, version: &str, cx: &mut App) {
    let Some((_, notes)) = NOTES.iter().find(|(v, _)| *v == version) else { return };
    let rows: Vec<(L, SharedString, SharedString)> = notes.iter().map(|n| (L::Sparkles, SharedString::from(crate::i18n::t(*n)), SharedString::default())).collect();
    let rich = Rich {
        symbol: L::Sparkles,
        item: (L::Info, SharedString::from(format!("DS Explorer {version}")), None),
        list: Some((SharedString::from(t!("Bu sürümde")), rows)),
    };
    let _ = handle.update(cx, |_, window, cx| {
        let _ = crate::prompt::pick_rich(t!("Yenilikler"), t!("DS Explorer güncellendi. Neler değişti:").to_string(), Some(rich), vec![(SharedString::from(t!("Tamam")), Kind::Primary)], window, cx);
    });
}

#[cfg(test)]
mod tests {
    use super::NOTES;

    #[test]
    fn every_version_has_its_notes_once_and_each_note_says_something() {
        let mut seen = std::collections::HashSet::new();
        for (v, notes) in NOTES {
            assert!(seen.insert(*v), "{v} twice");
            assert!(!notes.is_empty() && notes.iter().all(|n| n.len() > 10));
        }
    }
}
