//! Quick notes on files and folders (the owner, 2026-12-19): a few words of the user's own on any item ("the signed copy", "send
//! to the accountant by Friday"), written from the item menu and shown in the preview pane. Kept in the settings by path: a note
//! stays with the path, so an item renamed or moved leaves its note behind (searching notes and carrying them along are for later).

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName as L;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::*;

use crate::t;
use crate::theme::{self, Palette};

/// The note on `path`, when it has one.
pub fn note_of(path: &Path, cx: &App) -> Option<String> {
    cx.global::<crate::settings::Settings>().file_notes.iter().find(|(p, _)| p == path).map(|(_, n)| n.clone())
}

/// The note set on `path` (an empty text takes it off).
pub fn set(path: PathBuf, text: String, cx: &mut App) {
    let text = text.trim().to_string();
    crate::settings::update(cx, |s| {
        s.file_notes.retain(|(p, _)| *p != path);
        if !text.is_empty() {
            s.file_notes.push((path, text));
        }
    });
    cx.refresh_windows();
}

/// "Add a note…" / "Edit note…" on `path`.
pub fn edit(path: PathBuf, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Kind};
    let current = note_of(&path, cx).unwrap_or_default();
    let had = !current.is_empty();
    let name = rf_core::history::display_name(&path);
    let mut buttons = vec![{
        let path = path.clone();
        Button::new(t!("Kaydet"), Kind::Primary, move |text, _, cx| {
            set(path.clone(), text.unwrap_or_default(), cx);
            Ok(())
        })
    }];
    if had {
        let path = path.clone();
        buttons.push(Button::new(t!("Notu sil"), Kind::Danger, move |_, _, cx| {
            set(path.clone(), String::new(), cx);
            Ok(())
        }));
    }
    buttons.push(Button::cancel());
    crate::prompt::show(
        if had { t!("Notu düzenle") } else { t!("Not ekle") },
        Some(format!("{name}\n{}", t!("Not önizleme bölmesinde görünür. Dosyanın kendisi değişmez."))),
        Some((current, t!("Örnek: imzalı kopya, cuma gününe kadar gönder").to_string())),
        buttons,
        window,
        cx,
    );
}

/// The note in the preview pane: a soft yellow card; a click edits it.
pub fn preview_card(path: PathBuf, text: String, p: &Palette) -> AnyElement {
    let bg = if p.dark { gpui::rgba(0xF5C54226) } else { gpui::rgba(0xFFF3BFFF) };
    v_flex()
        .id("preview-note")
        .w_full()
        .p_2()
        .gap_1()
        .rounded(theme::RADIUS_SM)
        .bg(bg)
        .cursor_pointer()
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(Icon::new(L::StickyNote).size(px(14.)).text_color(p.text_secondary))
                .child(div().text_xs().text_color(p.text_secondary).child(t!("Not"))),
        )
        .child(div().text_sm().text_color(p.text).child(text))
        .on_click(move |_, window, cx| edit(path.clone(), window, cx))
        .into_any_element()
}
