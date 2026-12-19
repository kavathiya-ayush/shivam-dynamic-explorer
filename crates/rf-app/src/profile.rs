//! The profile flyout of the title bar's avatar, in the manner of an account card in Microsoft's apps (not a copy of one): a banner in
//! the accent colour with the user's photo (or initials) over its edge, the name and PC, the license with how much of the trial is
//! left, the machine ID and the version in tiles, and the license's actions. The owner asked for it on 2026-12-18, with a photo the
//! user picks.
//!
//! The photo is kept as a 256 px square PNG beside the settings (`profile-photo.png`): picked, it is decoded, cropped and scaled
//! on a background thread (a 20 MB camera picture would otherwise stop the window), and the window keeps the decoded picture in
//! memory, so drawing it costs nothing.

use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_kit::assets::IconName as L;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::license;
use crate::t;
use crate::theme::{self, Palette};

const WIDTH: f32 = 400.;
/// The stored photo's side: four times the flyout's 64 px avatar is sharp at 200 % and still a small file.
const SIDE: u32 = 256;

/// The photo as the window draws it (`None`: initials); loaded once at start, replaced when the user picks another.
static PHOTO: Mutex<Option<Arc<RenderImage>>> = Mutex::new(None);
/// The banner's colour, taken from the photo (`None`: no photo, the accent colour).
static TINT: Mutex<Option<Hsla>> = Mutex::new(None);
/// A word for the user when the picked file could not be used.
static PROBLEM: Mutex<Option<String>> = Mutex::new(None);

fn photo_path() -> Option<std::path::PathBuf> {
    crate::settings::local_data_dir().map(|d| d.join("profile-photo.png"))
}

pub fn photo() -> Option<Arc<RenderImage>> {
    PHOTO.lock().ok().and_then(|p| p.clone())
}

/// The picture cropped to a square from its middle and scaled to [`SIDE`], as PNG bytes and as the window's picture. Pure.
fn square(bytes: &[u8]) -> Option<(Vec<u8>, Arc<RenderImage>)> {
    let img = image::load_from_memory(bytes).ok()?;
    let sq = img.resize_to_fill(SIDE, SIDE, image::imageops::FilterType::Lanczos3);
    let mut png = Vec::new();
    sq.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some((png, to_render(sq)))
}

/// The photo's colour for the banner behind it (the owner, 2026-12-18: the banner was blue whatever the photo): the average of its
/// pixels, each counted by how colourful it is, so a portrait on a grey wall is not grey; then brought to a lightness and a strength
/// that white text and the avatar's ring stand out on. Pure: hue, saturation, lightness, each 0..1.
fn tint_of(img: &image::DynamicImage) -> (f32, f32, f32) {
    let small = img.thumbnail(32, 32).to_rgb8();
    let (mut r, mut g, mut b, mut w) = (0f32, 0f32, 0f32, 0f32);
    for px in small.pixels() {
        let [pr, pg, pb] = px.0.map(|c| c as f32 / 255.);
        let (hi, lo) = (pr.max(pg).max(pb), pr.min(pg).min(pb));
        // colourful pixels count most, grey ones a little (an all-grey picture still gets its own grey-blue)
        let weight = 0.05 + (hi - lo);
        r += pr * weight;
        g += pg * weight;
        b += pb * weight;
        w += weight;
    }
    let (r, g, b) = if w > 0. { (r / w, g / w, b / w) } else { (0.3, 0.4, 0.6) };
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let l = (hi + lo) / 2.;
    let d = hi - lo;
    let s = if d == 0. { 0. } else { d / (1. - (2. * l - 1.).abs()) };
    let h = if d == 0. {
        0.6
    } else if hi == r {
        (((g - b) / d).rem_euclid(6.)) / 6.
    } else if hi == g {
        ((b - r) / d + 2.) / 6.
    } else {
        ((r - g) / d + 4.) / 6.
    };
    (h, s.clamp(0.35, 0.75), l.clamp(0.36, 0.52))
}

fn to_render(img: image::DynamicImage) -> Arc<RenderImage> {
    let (h, s, l) = tint_of(&img);
    if let Ok(mut t) = TINT.lock() {
        *t = Some(hsla(h, s, l, 1.));
    }
    let mut buf = img.to_rgba8();
    crate::icon_theme::to_bgra(buf.as_mut());
    Arc::new(RenderImage::new(vec![image::Frame::new(buf)]))
}

/// Reads the stored photo in the background (at start).
pub fn start(cx: &mut App) {
    cx.spawn(async move |cx| {
        let loaded = cx
            .background_executor()
            .spawn(async move { photo_path().and_then(|p| std::fs::read(p).ok()).and_then(|b| image::load_from_memory(&b).ok()).map(to_render) })
            .await;
        if loaded.is_some() {
            if let Ok(mut p) = PHOTO.lock() {
                *p = loaded;
            }
            let _ = cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();
}

/// The Windows file dialog for a picture; the chosen one is squared and stored in the background.
fn pick_photo(cx: &mut App) {
    let (tx, rx) = futures::channel::oneshot::channel::<Option<std::path::PathBuf>>();
    let title = t!("Profil fotoğrafı seçin").to_string();
    let kinds = t!("Resimler").to_string();
    rf_win::sta::run(move |owner| {
        let r = rf_win::dialogs::pick(owner, &title, rf_win::dialogs::Pick::File { filters: &[(kinds.as_str(), "*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif")] });
        let _ = tx.send(r);
    });
    cx.spawn(async move |cx| {
        let Ok(Some(path)) = rx.await else { return };
        let done = cx
            .background_executor()
            .spawn(async move {
                let bytes = std::fs::read(&path).ok()?;
                let (png, picture) = square(&bytes)?;
                let to = photo_path()?;
                if let Some(dir) = to.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                std::fs::write(&to, png).ok()?;
                Some(picture)
            })
            .await;
        if let Ok(mut problem) = PROBLEM.lock() {
            *problem = done.is_none().then(|| t!("Bu resim kullanılamadı. PNG, JPG, WebP, BMP ya da GIF seçin.").to_string());
        }
        if let Some(picture) = done {
            if let Ok(mut p) = PHOTO.lock() {
                *p = Some(picture);
            }
        }
        let _ = cx.update(|cx| cx.refresh_windows());
    })
    .detach();
}

fn remove_photo(cx: &mut App) {
    if let Ok(mut p) = PHOTO.lock() {
        *p = None;
    }
    if let Ok(mut t) = TINT.lock() {
        *t = None;
    }
    std::thread::spawn(|| {
        if let Some(p) = photo_path() {
            let _ = std::fs::remove_file(p);
        }
    });
    cx.refresh_windows();
}

fn user_name() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

/// Up to two letters of the user's name for the avatar without a photo ("ayush" → "A", "Ayush Kavathiya" → "AK"). Pure.
fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split(|c: char| c.is_whitespace() || c == '.' || c == '_' || c == '-').filter(|w| !w.is_empty()).collect();
    let first = |w: &str| w.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    match words.as_slice() {
        [] => "?".into(),
        [one] => first(one),
        [a, .., b] => format!("{}{}", first(a), first(b)),
    }
}

/// The round avatar: the photo, or the initials on the accent colour.
pub fn avatar(p: &Palette, size: f32) -> AnyElement {
    match photo() {
        Some(picture) => img(picture).size(px(size)).flex_shrink_0().rounded_full().into_any_element(),
        None => div()
            .size(px(size))
            .flex_shrink_0()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.accent)
            .text_color(p.accent_text)
            .text_size(px((size * 0.42).max(9.)))
            .font_weight(FontWeight::SEMIBOLD)
            .child(initials(&user_name()))
            .into_any_element(),
    }
}

/// `ws`: the window the card was opened from, where License settings opens Settings (as a tab, not a window of its own).
pub fn toggle(pos: Point<Pixels>, ws: WeakEntity<crate::workspace::Workspace>, window: &mut Window, cx: &mut App) {
    let owner = window.window_handle();
    let body: crate::flyout::Body = Rc::new(move |p, _window, cx| render(p, ws.clone(), owner, cx));
    let explorer_style = cx.global::<crate::settings::Settings>().windows_file_explorer_theme;
    crate::flyout::toggle("profile", pos, WIDTH, body, explorer_style, window, cx);
}

fn small_button(id: &'static str, p: &Palette, icon: L, label: &str, primary: bool, run: impl Fn(&mut App) + 'static) -> AnyElement {
    button_of(id, p, icon, label, primary, false, run)
}

/// The license buttons: as wide as their row, the words centred, so the rows line up.
fn wide_button(id: &'static str, p: &Palette, icon: L, label: &str, primary: bool, run: impl Fn(&mut App) + 'static) -> AnyElement {
    button_of(id, p, icon, label, primary, true, run)
}

fn button_of(id: &'static str, p: &Palette, icon: L, label: &str, primary: bool, wide: bool, run: impl Fn(&mut App) + 'static) -> AnyElement {
    h_flex()
        .id(id)
        .h(px(30.))
        .when(wide, |d| d.flex_1().min_w_0().h(px(34.)).justify_center())
        .px_3()
        .gap_1p5()
        .items_center()
        .rounded(theme::RADIUS_SM)
        .text_sm()
        .cursor_pointer()
        .when(primary, |d| d.bg(p.accent).text_color(p.accent_text).hover(|s| s.opacity(0.9)))
        .when(!primary, |d| d.bg(p.hover).border_1().border_color(p.border).text_color(p.text).hover(|s| s.bg(p.pressed)))
        .active(|s| s.opacity(0.8))
        .child(Icon::new(icon).size(px(14.)))
        .child(label.to_string())
        .on_click(move |_, _, cx| run(cx))
        .into_any_element()
}

/// A small tile with a label over a value (the machine ID copies itself when clicked).
fn tile(id: &'static str, p: &Palette, icon: L, label: &str, value: String, copy: bool) -> AnyElement {
    let shown = value.clone();
    v_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .p_2p5()
        .gap_0p5()
        .rounded(theme::RADIUS_SM)
        .bg(p.hover)
        .border_1()
        .border_color(p.border)
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .text_xs()
                .text_color(p.text_secondary)
                .child(Icon::new(icon).size(px(12.)))
                .child(label.to_string())
                .when(copy, |d| d.child(div().flex_1()).child(Icon::new(L::Copy).size(px(12.)))),
        )
        .child(div().text_sm().text_color(p.text).truncate().child(shown))
        .when(copy, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(p.pressed))
                .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Kopyala")).build(w, cx))
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(value.clone())))
        })
        .into_any_element()
}

/// The license's state as the flyout shows it: a pill, a line, and how much of the trial is left (0..1).
fn license_state(p: &Palette) -> (String, Hsla, String, Option<f32>) {
    if !license::LIVE {
        return (t!("Ücretsiz").into(), p.accent, t!("DS Explorer şimdilik ücretsiz: her özellik herkese açık.").into(), None);
    }
    let (title, desc) = license::describe();
    match license::current() {
        license::Status::Trial { days_left } => {
            // the bar is the days left (the owner, 2026-12-19): full on the first day, shorter each day after
            let left = (days_left as f32 / license::TRIAL_DAYS as f32).clamp(0., 1.);
            (t!("Deneme").into(), p.accent, title, Some(left))
        }
        license::Status::Active { .. } => (t!("Lisanslı").into(), hsla(0.38, 0.6, 0.42, 1.), title, None),
        _ => (t!("Lisans gerekli").into(), p.danger, format!("{title}. {desc}"), None),
    }
}

fn render(p: &Palette, ws: WeakEntity<crate::workspace::Workspace>, owner: AnyWindowHandle, _cx: &mut App) -> AnyElement {
    let name = user_name();
    let pc = std::env::var("COMPUTERNAME").unwrap_or_default();
    let (pill, pill_color, line, progress) = license_state(p);
    let has_photo = photo().is_some();
    let problem = PROBLEM.lock().ok().and_then(|p| p.clone());

    // the banner, the avatar over its lower edge
    // the photo's own colour, or the accent without a photo
    let tint = TINT.lock().ok().and_then(|t| *t).filter(|_| has_photo).unwrap_or(p.accent);
    let banner = div()
        .h(px(84.))
        .w_full()
        .bg(linear_gradient(135., linear_color_stop(tint, 0.), linear_color_stop(tint.opacity(0.25), 1.)));
    let head = v_flex()
        .px_4()
        .mt(px(-40.))
        .gap_2()
        .child(
            h_flex()
                .items_end()
                .justify_between()
                .child(
                    div()
                        .id("profile-photo")
                        .rounded_full()
                        .border_4()
                        .border_color(p.card_bg)
                        .cursor_pointer()
                        .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Fotoğrafı değiştir")).build(w, cx))
                        .on_click(|_, _, cx| pick_photo(cx))
                        .child(avatar(p, 76.)),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .pb_1()
                        .child(small_button("profile-change", p, L::Image, t!("Fotoğraf"), false, pick_photo))
                        .when(has_photo, |d| d.child(small_button("profile-remove", p, L::Trash, t!("Kaldır"), false, remove_photo))),
                ),
        )
        .child(
            v_flex()
                .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).text_color(p.text).truncate().child(name.clone()))
                .child(div().text_sm().text_color(p.text_secondary).truncate().child(format!("{pc} · DS Explorer {}", env!("CARGO_PKG_VERSION")))),
        )
        .when_some(problem, |d, msg| d.child(div().text_xs().text_color(p.danger).child(msg)));

    // the license card
    let mut lic = v_flex()
        .mx_4()
        .p_3()
        .gap_2()
        .rounded(theme::RADIUS)
        .bg(p.hover)
        .border_1()
        .border_color(p.border)
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(Icon::new(L::BadgeCheck).size(px(16.)).text_color(pill_color))
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(t!("Lisans")))
                .child(div().flex_1())
                .child(div().px_2().py_0p5().rounded_full().bg(pill_color.opacity(0.16)).text_xs().font_weight(FontWeight::SEMIBOLD).text_color(pill_color).child(pill)),
        )
        .child(div().text_sm().text_color(p.text_secondary).child(line));
    if let Some(left) = progress {
        lic = lic.child(
            div()
                .h(px(6.))
                .w_full()
                .rounded_full()
                .bg(p.border)
                .child(div().h_full().rounded_full().bg(p.accent).w(relative(left.max(0.02)))),
        );
    }
    if license::LIVE {
        if let Some(key) = license::key() {
            let shown = format!("DSX-•••••-•••••-•••••-•••••-{}", key.rsplit('-').next().unwrap_or(""));
            lic = lic.child(div().text_xs().text_color(p.text_tertiary).child(shown));
        }
        // what Paste key or the server said: shown here too, where the button was pressed (it only showed in Settings, so a click
        // with no key copied seemed to do nothing: the owner, 2026-12-19)
        if license::busy() {
            lic = lic.child(div().text_xs().text_color(p.text_secondary).child(t!("Lisans sunucusuyla konuşuluyor…")));
        } else if let Some(msg) = license::message() {
            lic = lic.child(div().text_xs().text_color(p.danger).child(msg));
        }
    }

    let tiles = v_flex()
        .mx_4()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .child(tile("profile-id", p, L::Hash, t!("Bilgisayar kimliği"), license::machine_id(), true))
                .child(tile("profile-pc", p, L::Monitor, t!("Bilgisayar"), pc, false)),
        )
        .child(
            h_flex()
                .gap_2()
                .child(tile("profile-user", p, L::User, t!("Windows kullanıcısı"), name, false))
                .child(tile("profile-ver", p, L::Info, t!("Sürüm"), env!("CARGO_PKG_VERSION").to_string(), false)),
        );

    // Two even rows (the three buttons wrapped into a ragged second row: the owner, 2026-12-19): the purchase first, half and half,
    // and License settings across the whole width under it.
    let first_row = if !license::LIVE {
        None
    } else if license::key().is_none() {
        Some(
            h_flex()
                .gap_2()
                .child(wide_button("profile-buy", p, L::ExternalLink, t!("Lisans al"), true, |cx| license::open_shop(cx)))
                .child(wide_button("profile-paste", p, L::ClipboardPaste, t!("Anahtarı yapıştır"), false, |cx| {
                    license::activate_from_clipboard(cx);
                    cx.refresh_windows();
                })),
        )
    } else {
        Some(h_flex().child(wide_button("profile-extend", p, L::CalendarPlus, t!("Lisansı uzat"), true, |cx| license::open_shop(cx))))
    };
    let mut actions = v_flex().mx_4().gap_2();
    if let Some(row) = first_row {
        actions = actions.child(row);
    }
    // (no "My account": the website's account page is not made yet, the link showed a 404 page)
    actions = actions.child(h_flex().child(wide_button("profile-settings", p, L::Settings, t!("Lisans ayarları"), false, move |cx| {
        // The card is closed after this click is handled, never inside it: a window removed while it handles its own event stayed
        // on the screen, frozen and over every other program, as the flyouts are popups (the owner, 2026-12-18). Settings then opens
        // in the window the card came from, as a tab, not as a window of its own.
        let ws = ws.clone();
        cx.defer(move |cx| {
            crate::flyout::close(cx);
            crate::settings_view::open_page(crate::settings_view::Page::About, cx);
            let shown = ws.upgrade().is_some_and(|ws| {
                owner
                    .update(cx, |_, window, cx| {
                        ws.update(cx, |w, cx| w.navigate(rf_core::Location::Settings, window, cx));
                        window.activate_window();
                    })
                    .is_ok()
            });
            if !shown {
                crate::workspace::show_settings(cx);
            }
        });
    })));

    v_flex()
        .w_full()
        .pb_4()
        .gap_3()
        .overflow_hidden()
        .child(banner)
        .child(head)
        .child(lic)
        .child(tiles)
        .child(actions)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{initials, square, tint_of};

    #[test]
    fn the_banner_takes_the_photos_colour() {
        let solid = |r: u8, g: u8, b: u8| image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(40, 40, image::Rgb([r, g, b])));
        let (h, s, l) = tint_of(&solid(200, 40, 40));
        assert!(h < 0.03 || h > 0.97, "red stays red: {h}");
        assert!((0.35..=0.75).contains(&s) && (0.36..=0.52).contains(&l));
        let (h, _, _) = tint_of(&solid(40, 160, 60));
        assert!((0.3..0.4).contains(&h), "green stays green: {h}");
        // a grey picture with one colourful corner takes the corner's colour
        let mut mixed = image::RgbImage::from_pixel(40, 40, image::Rgb([128, 128, 128]));
        for x in 0..10 {
            for y in 0..10 {
                mixed.put_pixel(x, y, image::Rgb([30, 60, 220]));
            }
        }
        let (h, _, _) = tint_of(&image::DynamicImage::ImageRgb8(mixed));
        assert!((0.6..0.7).contains(&h), "blue wins over grey: {h}");
    }

    #[test]
    fn initials_take_the_first_and_last_word() {
        assert_eq!(initials("ayush"), "A");
        assert_eq!(initials("Ayush Kavathiya"), "AK");
        assert_eq!(initials("first.middle.last"), "FL");
        assert_eq!(initials(""), "?");
    }

    #[test]
    fn a_wide_picture_becomes_a_square_from_its_middle() {
        let wide = image::RgbaImage::from_pixel(600, 200, image::Rgba([200, 30, 30, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(wide).write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        let (png, _) = square(&bytes).expect("a PNG is read");
        let back = image::load_from_memory(&png).unwrap();
        assert_eq!((back.width(), back.height()), (super::SIDE, super::SIDE));
        assert!(square(b"not a picture").is_none());
    }
}
