//! The last conversions (Settings › Context menu › Converter › Recent conversions; Filee's history, for the converter of our own,
//! 2026-12-17): what was made from what, and when. Noted by `convert_output` on the job's worker thread as each result is kept, kept
//! in `<local data>\convert-recent.json` so it outlives the program, and only the last [`KEEP`].

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How many conversions are kept.
pub const KEEP: usize = 30;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    /// Seconds since 1970.
    pub when: u64,
    pub source: PathBuf,
    pub made: PathBuf,
}

/// The list, newest first; `None` until it was read from its file.
static RECENT: Mutex<Option<VecDeque<Entry>>> = Mutex::new(None);

fn file() -> Option<PathBuf> {
    crate::settings::local_data_dir().map(|d| d.join("convert-recent.json"))
}

fn loaded(slot: &mut Option<VecDeque<Entry>>) -> &mut VecDeque<Entry> {
    slot.get_or_insert_with(|| {
        file()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice::<VecDeque<Entry>>(&b).ok())
            .unwrap_or_default()
    })
}

/// `list` with `entry` in front and no more than [`KEEP`] (a file made again is listed once, at its newest).
fn push(list: &mut VecDeque<Entry>, entry: Entry) {
    list.retain(|e| e.made != entry.made);
    list.push_front(entry);
    list.truncate(KEEP);
}

/// Notes that `made` was converted from `source` now. Blocking (it writes the small list file): on a worker thread.
pub fn record(source: &Path, made: &Path) {
    if made.as_os_str().is_empty() {
        return;
    }
    let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut slot = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    let list = loaded(&mut slot);
    push(list, Entry { when, source: source.to_path_buf(), made: made.to_path_buf() });
    if let (Some(f), Ok(bytes)) = (file(), serde_json::to_vec(&*list)) {
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Err(e) = std::fs::write(&f, bytes) {
            log::warn!("convert: the recent list could not be written to {}: {e}", f.display());
        }
    }
}

/// The recent conversions, newest first. Reads the small list file the first time.
pub fn list() -> Vec<Entry> {
    let mut slot = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    loaded(&mut slot).iter().cloned().collect()
}

/// Forgets them all.
pub fn clear() {
    let mut slot = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    *slot = Some(VecDeque::new());
    if let Some(f) = file() {
        let _ = std::fs::remove_file(f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(made: &str, when: u64) -> Entry {
        Entry { when, source: PathBuf::from("a.jpg"), made: PathBuf::from(made) }
    }

    #[test]
    fn the_newest_is_first_a_file_made_again_is_listed_once_and_the_list_stays_short() {
        let mut list = VecDeque::new();
        push(&mut list, e("a.png", 1));
        push(&mut list, e("b.png", 2));
        push(&mut list, e("a.png", 3));
        assert_eq!(list.iter().map(|x| x.when).collect::<Vec<_>>(), [3, 2]);
        for i in 0..100 {
            push(&mut list, e(&format!("{i}.png"), 10 + i));
        }
        assert_eq!(list.len(), KEEP);
        assert_eq!(list[0].when, 109);
    }
}
