//! The Disk usage page's "Yer kazan" (Space saver) tab: for every folder of the analysis, how much of it is videos, photos and
//! pictures and sound with no compression of their own, and about how much Make smaller (`crate::shrink`) would win there. Worked
//! out once per analysis, on a background thread, from the tree the page already has: no disk is read again.
//!
//! WHY: Make smaller is a menu command nobody finds when the disk is full. Here the space it would win stands next to the folders
//! ("Videos: 48 GB, could be about 14 GB"), with the command one click away (docs/design/compression.md, plan D).

use std::collections::HashMap;
use std::path::Path;

use rf_win::diskusage::DiskTree;

use crate::shrink::{self, Kind};

/// The kinds Make smaller makes smaller, in the order the tab lists them.
pub const KINDS: [Kind; 4] = [Kind::Video, Kind::Photo, Kind::Bitmap, Kind::Sound];

/// Files of one kind under a folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub count: u32,
    pub bytes: u64,
}

/// What every folder (and file) holds of [`KINDS`]. Only the ones that hold any are kept: most of a drive is neither.
#[derive(Debug, Default)]
pub struct Savings {
    by: HashMap<u32, [Part; 4]>,
}

impl Savings {
    /// Counts `tree`: each file of a kind that gets smaller is added to itself and to every folder above it.
    pub fn count(tree: &DiskTree) -> Self {
        let mut by: HashMap<u32, [Part; 4]> = HashMap::new();
        for id in 0..tree.len() as u32 {
            // (a file counts itself; a place a stopped walk never filled counts nothing)
            if tree.is_dir(id) || tree.files(id) == 0 {
                continue;
            }
            let Some(k) = KINDS.iter().position(|k| *k == shrink::kind_of(Path::new(tree.name(id)))) else { continue };
            let size = tree.size(id);
            let mut at = Some(id);
            while let Some(i) = at {
                let part = &mut by.entry(i).or_default()[k];
                part.count += 1;
                part.bytes += size;
                at = tree.parent(i);
            }
        }
        Self { by }
    }

    /// What `id` holds of each of [`KINDS`].
    pub fn parts(&self, id: u32) -> [Part; 4] {
        self.by.get(&id).copied().unwrap_or_default()
    }

    /// About how many bytes Make smaller would win in `id`, with its usual choices.
    pub fn saving(&self, id: u32) -> u64 {
        saving_of(&self.parts(id))
    }
}

/// About how many bytes Make smaller wins on these parts.
pub fn saving_of(parts: &[Part; 4]) -> u64 {
    KINDS.iter().zip(parts).map(|(k, p)| (p.bytes as f64 * (1.0 - shrink::share(*k))) as u64).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_folder_counts_what_is_below_it_and_nothing_else() {
        let b = std::env::temp_dir().join(format!("rf-saver-{}", std::process::id()));
        let _ = fs::remove_dir_all(&b);
        fs::create_dir_all(b.join("Tatil/gün 1")).unwrap();
        fs::create_dir_all(b.join("Belgeler")).unwrap();
        fs::write(b.join("Tatil/gün 1/film.MP4"), vec![0u8; 10_000]).unwrap();
        fs::write(b.join("Tatil/foto.jpg"), vec![0u8; 4_000]).unwrap();
        fs::write(b.join("Tatil/ses.wav"), vec![0u8; 1_000]).unwrap();
        fs::write(b.join("Belgeler/rapor.docx"), vec![0u8; 50_000]).unwrap();
        let tree = DiskTree::build(&b, &AtomicBool::new(false), &Default::default());
        let s = Savings::count(&tree);
        let (tatil, belgeler, film) = (tree.find(&b.join("Tatil")).unwrap(), tree.find(&b.join("Belgeler")).unwrap(), tree.find(&b.join("Tatil/gün 1/film.MP4")).unwrap());
        assert_eq!(s.parts(tatil), [Part { count: 1, bytes: 10_000 }, Part { count: 1, bytes: 4_000 }, Part::default(), Part { count: 1, bytes: 1_000 }]);
        assert_eq!(s.parts(0), s.parts(tatil), "the root holds the same, the document does not count");
        assert_eq!(s.saving(belgeler), 0);
        assert_eq!(s.parts(film)[0], Part { count: 1, bytes: 10_000 });
        // (videos 70% smaller, photos half, WAV 40%)
        assert_eq!(s.saving(tatil), 7_000 + 2_000 + 400);
        let _ = fs::remove_dir_all(&b);
    }
}
