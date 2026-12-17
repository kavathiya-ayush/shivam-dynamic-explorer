//! The picture tools in the right-click menu (Filee's resize, crop, rotate, compress and merge, for the converter of our own,
//! 2026-12-17): Picture tools › Size (built-in sizes for sites and the user's own), Turn and flip, Crop to a ratio, Make the file
//! smaller, Join into one picture. Each makes NEW files (`rf_win::convert::picture_edited`), never changes the original, and the
//! result goes where Settings put converted files (`convert_output::place_only`). The user's own sizes are also slices of the convert
//! ring.

use std::path::{Path, PathBuf};

use gpui_kit::{App, SharedString, Window};
use gpui_kit::assets::IconName as L;
use rf_convert::PictureFormat;
use rf_convert::picture_edit::{Edit, Join};

use crate::fluent_menu::{Item, MenuIcon};
use crate::settings::PicturePreset;
use crate::t;

/// One picture tool, ready to run on a selection.
#[derive(Clone, Debug)]
pub struct Tool {
    /// What the Status Center calls it.
    pub label: String,
    pub edit: Edit,
    /// `None`: the source's own format (JPEG for one the converter cannot write).
    pub format: Option<PictureFormat>,
    pub quality: u8,
    /// Write it in at most this many bytes.
    pub max_bytes: Option<u64>,
    /// What the new file's name gets after the source's ("photo-1080x1080.jpg").
    pub tag: String,
}

impl Tool {
    /// The format a result of `source` is written in.
    pub fn format_for(&self, source: &Path) -> PictureFormat {
        let own = PictureFormat::of_ext(&rf_convert::ext_of(source));
        let format = self.format.or(own).unwrap_or(PictureFormat::Jpeg);
        // (a number of bytes is reached by the quality: a lossless source is written as a JPEG)
        if self.max_bytes.is_some() && !format.lossy() { PictureFormat::Jpeg } else { format }
    }
}

/// A preset as a tool.
pub fn preset_tool(label: String, p: &PicturePreset) -> Tool {
    Tool {
        label,
        edit: Edit { size: Some((p.width, p.height)), ..Default::default() },
        format: PictureFormat::of_ext(&p.format.to_ascii_lowercase()),
        quality: if p.quality == 0 { 90 } else { p.quality.clamp(1, 100) },
        max_bytes: None,
        tag: if p.height == 0 { format!("{}px", p.width) } else { format!("{}x{}", p.width, p.height) },
    }
}

/// The built-in sizes: posts for the usual sites, a picture for a web page, a small preview.
pub fn builtin_presets() -> Vec<(String, PicturePreset)> {
    let p = |width, height, format: &str, quality| PicturePreset { width, height, format: format.to_string(), quality };
    vec![
        (t!("Instagram gönderisi (1080×1080)").to_string(), p(1080, 1080, "jpg", 90)),
        (t!("Instagram hikâyesi (1080×1920)").to_string(), p(1080, 1920, "jpg", 90)),
        (t!("YouTube küçük resmi (1280×720)").to_string(), p(1280, 720, "jpg", 90)),
        (t!("LinkedIn gönderisi (1200×627)").to_string(), p(1200, 627, "jpg", 90)),
        (t!("Web sitesi için WebP (en çok 1920)").to_string(), p(1920, 0, "webp", 80)),
        (t!("Küçük önizleme (en çok 640)").to_string(), p(640, 0, "jpg", 80)),
    ]
}

/// What an own preset is called in the menu and the ring: its size and format ("1080×1350 JPEG", "800 px WebP").
pub fn preset_label(p: &PicturePreset) -> String {
    let size = if p.height == 0 { format!("{} px", p.width) } else { format!("{}×{}", p.width, p.height) };
    match PictureFormat::of_ext(&p.format.to_ascii_lowercase()) {
        Some(f) => format!("{size} {}", f.label()),
        None => size,
    }
}

/// "1080x1350", "1080×1350", "1080 x 1350" or "800" (the longest side) as a width and a height (0: the picture's own ratio).
pub fn parse_size(text: &str) -> Option<(u32, u32)> {
    let t = text.trim().to_ascii_lowercase().replace('×', "x").replace('*', "x");
    let t = t.trim_end_matches("px").trim();
    let ok = |v: u32| (1..=16_384).contains(&v);
    match t.split_once('x') {
        Some((w, h)) => {
            let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
            (ok(w) && ok(h)).then_some((w, h))
        }
        None => t.parse().ok().filter(|&w| ok(w)).map(|w| (w, 0)),
    }
}

/// Whether the tools take `items`: pictures only, none of them a HEIF (Windows' HEIF codec works in a helper process only, which
/// the converter's own conversion uses and these tools do not).
fn takes(items: &[PathBuf]) -> bool {
    !items.is_empty()
        && items.iter().all(|p| {
            let ext = rf_convert::ext_of(p);
            rf_convert::is_picture(&ext) && ext != "heic" && ext != "heif"
        })
}

fn icon(l: L) -> MenuIcon {
    MenuIcon::Lucide(l)
}

fn run_row(label: String, items: &[PathBuf], tool: Tool) -> Item {
    let items = items.to_vec();
    Item::action(label, MenuIcon::None, move |_, cx| crate::status_center::edit_pictures(cx, items.clone(), tool.clone()))
}

/// The user's own sizes as menu rows (also the ring's slices for them).
pub fn own_preset_rows(items: &[PathBuf], presets: &[PicturePreset]) -> Vec<Item> {
    if !takes(items) {
        return Vec::new();
    }
    presets.iter().map(|p| run_row(preset_label(p), items, preset_tool(preset_label(p), p))).collect()
}

/// The right-click menu's Picture tools submenu for `items`; `None` when they are not all pictures the tools take.
pub fn menu(items: &[PathBuf], presets: &[PicturePreset]) -> Option<Item> {
    if !takes(items) {
        return None;
    }
    let mut size: Vec<Item> = builtin_presets().into_iter().map(|(label, p)| run_row(label.clone(), items, preset_tool(label, &p))).collect();
    let own = own_preset_rows(items, presets);
    if !own.is_empty() {
        size.push(Item::Separator);
        size.extend(own);
    }
    size.push(Item::Separator);
    size.push(Item::action(t!("Kendi boyutunu ekle…"), icon(L::Plus), |window, cx| add_preset_dialog(window, cx)));

    let turn = |label: String, edit: Edit, tag: &str| {
        run_row(label.clone(), items, Tool { label, edit, format: None, quality: 95, max_bytes: None, tag: tag.to_string() })
    };
    let turns = vec![
        turn(t!("Sağa döndür (90°)").to_string(), Edit { turn: 90, ..Default::default() }, "90"),
        turn(t!("Sola döndür (90°)").to_string(), Edit { turn: 270, ..Default::default() }, "270"),
        turn(t!("Ters çevir (180°)").to_string(), Edit { turn: 180, ..Default::default() }, "180"),
        turn(t!("Yatay aynala").to_string(), Edit { flip_h: true, ..Default::default() }, "mirror"),
        turn(t!("Dikey aynala").to_string(), Edit { flip_v: true, ..Default::default() }, "flip"),
    ];
    let crops: Vec<Item> = [(1, 1), (4, 5), (4, 3), (3, 2), (16, 9), (9, 16)]
        .into_iter()
        .map(|(w, h)| turn(format!("{w}:{h}"), Edit { ratio: Some((w, h)), ..Default::default() }, &format!("{w}x{h}")))
        .collect();
    let smaller: Vec<Item> = [(100u64, "100 KB"), (200, "200 KB"), (500, "500 KB"), (1024, "1 MB"), (2048, "2 MB")]
        .into_iter()
        .map(|(kb, label)| {
            let tool = Tool { label: label.to_string(), edit: Edit::default(), format: None, quality: 90, max_bytes: Some(kb * 1024), tag: label.replace(' ', "") };
            run_row(format!("{} {label}", t!("En çok")), items, tool)
        })
        .collect();

    let mut rows = vec![
        Item::sub(t!("Boyut"), icon(L::Maximize2), size),
        Item::sub(t!("Döndür ve aynala"), icon(L::RotateCw), turns),
        Item::sub(t!("Oranına göre kırp"), icon(L::Crop), crops),
        Item::sub(t!("Dosyayı küçült"), icon(L::Minimize2), smaller),
    ];
    // (a few dozen at most: each is decoded whole before they are joined)
    if (2..=30).contains(&items.len()) {
        let join = |label: String, how: Join| {
            let items = items.to_vec();
            Item::action(label, MenuIcon::None, move |_, cx| {
                // (PNG keeps every picture as it was; a joined picture of photographs is far smaller as a JPEG)
                let all_photos = items.iter().all(|p| PictureFormat::of_ext(&rf_convert::ext_of(p)) == Some(PictureFormat::Jpeg));
                let format = if all_photos { PictureFormat::Jpeg } else { PictureFormat::Png };
                crate::status_center::join_pictures(cx, items.clone(), how, format)
            })
        };
        rows.push(Item::sub(
            t!("Tek resimde birleştir"),
            icon(L::Images),
            vec![join(t!("Yan yana").to_string(), Join::Across), join(t!("Alt alta").to_string(), Join::Down)],
        ));
    }
    Some(Item::sub(t!("Resim araçları"), icon(L::FileImage), rows))
}

/// The formats an own preset can be written in, and "the source's own" first.
const PRESET_FORMATS: [&str; 5] = ["", "jpg", "png", "webp", "avif"];
const PRESET_QUALITIES: [u8; 6] = [60, 75, 80, 85, 90, 95];

/// The dialog that makes an own size: the size typed ("1080x1350", or "800" for the longest side), the format and the quality.
pub fn add_preset_dialog(window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Choice, Kind};
    use std::cell::Cell;
    use std::rc::Rc;
    let format = Rc::new(Cell::new(0usize));
    let quality = Rc::new(Cell::new(4usize));
    let choices = vec![
        Choice {
            label: t!("Biçim").into(),
            options: PRESET_FORMATS
                .iter()
                .map(|f| SharedString::from(PictureFormat::of_ext(f).map_or_else(|| t!("Aynı biçim").to_string(), |f| f.label().to_string())))
                .collect(),
            selected: format.clone(),
        },
        Choice { label: t!("Kalite").into(), options: PRESET_QUALITIES.iter().map(|q| SharedString::from(q.to_string())).collect(), selected: quality.clone() },
    ];
    let add = Button::new(t!("Ekle"), Kind::Primary, move |text, _, cx| {
        let Some((width, height)) = text.as_deref().and_then(parse_size) else {
            return Err(t!("Boyutu 1080x1350 gibi ya da en uzun kenar için 800 gibi yazın.").to_string());
        };
        let preset = PicturePreset {
            width,
            height,
            format: PRESET_FORMATS.get(format.get()).copied().unwrap_or("").to_string(),
            quality: PRESET_QUALITIES.get(quality.get()).copied().unwrap_or(90),
        };
        crate::settings::update(cx, |s| {
            if !s.picture_presets.contains(&preset) {
                s.picture_presets.push(preset);
            }
        });
        Ok(())
    });
    crate::prompt::show_with(
        t!("Kendi resim boyutun"),
        Some(t!("Genişlik ve yükseklik verilirse resim ortasından o orana kırpılır. Tek sayı en uzun kenardır.").to_string()),
        Some((String::new(), t!("örneğin 1080x1350").to_string())),
        choices,
        vec![add, Button::cancel()],
        window,
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_size_is_read_in_its_usual_spellings() {
        assert_eq!(parse_size("1080x1350"), Some((1080, 1350)));
        assert_eq!(parse_size(" 1080 × 1350 "), Some((1080, 1350)));
        assert_eq!(parse_size("1080X1350"), Some((1080, 1350)));
        assert_eq!(parse_size("800"), Some((800, 0)));
        assert_eq!(parse_size("800px"), Some((800, 0)));
        assert_eq!(parse_size("0x100"), None);
        assert_eq!(parse_size("99999"), None);
        assert_eq!(parse_size("wide"), None);
        assert_eq!(parse_size(""), None);
    }

    #[test]
    fn a_tool_writes_the_sources_format_and_a_byte_target_a_lossy_one() {
        let tool = Tool { label: String::new(), edit: Edit::default(), format: None, quality: 90, max_bytes: None, tag: String::new() };
        assert_eq!(tool.format_for(Path::new("a.png")), PictureFormat::Png);
        assert_eq!(tool.format_for(Path::new("a.cr2")), PictureFormat::Jpeg, "one the converter cannot write");
        let small = Tool { max_bytes: Some(100_000), ..tool.clone() };
        assert_eq!(small.format_for(Path::new("a.png")), PictureFormat::Jpeg);
        assert_eq!(small.format_for(Path::new("a.webp")), PictureFormat::Webp);
        let webp = Tool { format: Some(PictureFormat::Webp), ..tool };
        assert_eq!(webp.format_for(Path::new("a.png")), PictureFormat::Webp);
    }

    #[test]
    fn own_presets_are_named_by_size_and_format() {
        let p = PicturePreset { width: 1080, height: 1350, format: "jpg".into(), quality: 90 };
        assert_eq!(preset_label(&p), "1080×1350 JPEG");
        assert_eq!(preset_tool(String::new(), &p).tag, "1080x1350");
        let long = PicturePreset { width: 800, height: 0, format: String::new(), quality: 0 };
        assert_eq!(preset_label(&long), "800 px");
        assert_eq!(preset_tool(String::new(), &long).quality, 90);
    }
}
