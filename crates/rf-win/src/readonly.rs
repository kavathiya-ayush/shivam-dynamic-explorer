//! Read-only mode: while it is on, nothing changes or opens a file. Folders can still be entered and looked at.
//! The app turns it on when its trial or license has ended (crates/rf-app/src/license.rs; the owner, 2026-12-19: "they see all
//! the files and can't do any single task, copying included: just go inside the folders and see, read only").
//!
//! The check sits here, in the functions every copy, move, delete, rename, new item, open, drag-out and shell verb ends in, so
//! every way of starting one (keyboard, menus, toolbar, drag and drop, the desktop) is stopped the same way.

use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

/// Turns read-only mode on or off for this process.
pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// Whether read-only mode is on.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The words of the refusal, for the user (the app shows its own notice with a Buy button; this is the error's text).
pub const MESSAGE: &str = "DS Explorer is read-only: the trial or license has ended";

/// `Err` while read-only mode is on: `readonly::check()?;` at the top of a function that changes or opens something.
pub fn check() -> anyhow::Result<()> {
    if on() { Err(anyhow::anyhow!(MESSAGE)) } else { Ok(()) }
}

/// Whether `target` may still be opened in read-only mode: web and mail links (the license shop, help pages) and folders.
pub fn may_open(target: &std::path::Path) -> bool {
    let s = target.to_string_lossy();
    let lower = s.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") || target.is_dir()
}

#[cfg(test)]
mod tests {
    use super::may_open;

    // (the switch itself is not flipped here: it is process-wide, and the other tests of this crate copy and delete beside it)
    #[test]
    fn links_and_folders_stay_openable() {
        assert!(may_open(std::path::Path::new("https://example.com/buy")));
        assert!(may_open(&std::env::temp_dir()));
        assert!(!may_open(std::path::Path::new("C:/no/such/file.txt")));
    }
}
