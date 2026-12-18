//! Secure delete: every file is written over with random bytes, flushed to the disk, cut to nothing, given a name that says nothing,
//! and only then deleted, so that a recovery program finds neither the contents nor the name. Folders are emptied the same way and
//! removed. One pass of random data is what NIST SP 800-88 calls "Clear" for a hard disk: more passes add nothing on a disk made
//! this century.
//!
//! Honest limits (the interface says them before it starts): an SSD or a USB stick writes the new bytes somewhere else and keeps
//! the old ones until it reuses that place, and a file's older copies in shadow copies, backups or the cloud are not reached. Only
//! encryption of the whole drive (BitLocker) makes those safe.
//!
//! Links and junctions are never followed: the link itself is removed and what it points at is not touched.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// How much is under the items: files and bytes (links count as nothing).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub files: u64,
    pub bytes: u64,
}

/// What a secure delete did.
#[derive(Debug, Default)]
pub struct Report {
    pub files: u64,
    pub bytes: u64,
    /// The items that could not be deleted, and why (a file in use, no access).
    pub failed: Vec<(PathBuf, String)>,
    /// Stopped by the user before the end: the items not reached are still there, untouched.
    pub stopped: bool,
}

/// A link or a junction: removed as it is, never followed.
fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

pub fn measure(paths: &[PathBuf]) -> Totals {
    fn walk(p: &Path, t: &mut Totals) {
        let Ok(meta) = fs::symlink_metadata(p) else { return };
        if is_link(&meta) {
            return;
        }
        if meta.is_dir() {
            for e in fs::read_dir(p).into_iter().flatten().flatten() {
                walk(&e.path(), t);
            }
        } else {
            t.files += 1;
            t.bytes += meta.len();
        }
    }
    let mut t = Totals::default();
    for p in paths {
        walk(p, &mut t);
    }
    t
}

/// A quick generator of bytes that look random (xorshift64*). Not for keys: for writing over a file, where only "not the old bytes
/// and not a pattern a disk could compress away" matters.
struct Noise(u64);

impl Noise {
    fn new() -> Self {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        let here = &t as *const u64 as u64;
        Self((t ^ here.rotate_left(32)) | 1)
    }

    fn fill(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(8) {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            let v = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes();
            chunk.copy_from_slice(&v[..chunk.len()]);
        }
    }
}

/// A name in `dir` that says nothing about what was there.
fn blank_name(dir: &Path, noise: &mut Noise) -> PathBuf {
    let mut b = [0u8; 8];
    loop {
        noise.fill(&mut b);
        let name: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let p = dir.join(name);
        if fs::symlink_metadata(&p).is_err() {
            return p;
        }
    }
}

/// Writes random bytes over the whole of the file at `path`, flushed to the disk, and cuts it to nothing. `progress(bytes)` is told
/// as it goes.
pub fn overwrite(path: &Path, noise_seed: Option<u64>, progress: &mut dyn FnMut(u64)) -> std::io::Result<()> {
    let mut noise = noise_seed.map_or_else(Noise::new, |s| Noise(s | 1));
    let meta = fs::metadata(path)?;
    if meta.permissions().readonly() {
        let mut perm = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        fs::set_permissions(path, perm)?;
    }
    let mut f = fs::OpenOptions::new().write(true).open(path)?;
    let len = f.metadata()?.len();
    let mut buf = vec![0u8; 1 << 20];
    let mut left = len;
    while left > 0 {
        let n = left.min(buf.len() as u64) as usize;
        noise.fill(&mut buf[..n]);
        f.write_all(&buf[..n])?;
        left -= n as u64;
        progress(n as u64);
    }
    // (on the disk, not in Windows' cache, before the file is cut: else the cut could reach the disk first and the new bytes never)
    f.sync_all()?;
    f.set_len(0)?;
    f.sync_all()
}

/// Securely deletes `paths` (files and folders). `progress(bytes done, bytes in all, the item)`. A file that fails is left and
/// listed; the rest go on. A stop is seen between files.
pub fn shred(paths: &[PathBuf], cancel: &AtomicBool, progress: &mut dyn FnMut(u64, u64, &Path)) -> Report {
    let total = measure(paths).bytes;
    let mut report = Report::default();
    let mut noise = Noise::new();
    let mut done = 0u64;
    fn one(p: &Path, total: u64, done: &mut u64, noise: &mut Noise, report: &mut Report, cancel: &AtomicBool, progress: &mut dyn FnMut(u64, u64, &Path)) {
        if cancel.load(Ordering::Relaxed) {
            report.stopped = true;
            return;
        }
        let meta = match fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) => {
                report.failed.push((p.to_path_buf(), e.to_string()));
                return;
            }
        };
        let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
        if is_link(&meta) {
            // (only the link: a folder link is removed as a folder, and what it points at stays as it was)
            if let Err(e) = fs::remove_file(p).or_else(|_| fs::remove_dir(p)) {
                report.failed.push((p.to_path_buf(), e.to_string()));
            }
            return;
        }
        if meta.is_dir() {
            let children: Vec<PathBuf> = fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
            for c in children {
                one(&c, total, done, noise, report, cancel, progress);
            }
            if report.stopped {
                return;
            }
            let blank = blank_name(&dir, noise);
            let at = if fs::rename(p, &blank).is_ok() { blank } else { p.to_path_buf() };
            if let Err(e) = fs::remove_dir(&at) {
                // (a file in it failed: the folder stays, under the name it had)
                if at != p {
                    let _ = fs::rename(&at, p);
                }
                if !report.failed.iter().any(|(f, _)| f.starts_with(p)) {
                    report.failed.push((p.to_path_buf(), e.to_string()));
                }
            }
            return;
        }
        let start = *done;
        let size = meta.len();
        let result = overwrite(p, Some(noise.0), &mut |n| {
            *done += n;
            progress(*done, total, p);
        })
        .and_then(|()| {
            let blank = blank_name(&dir, noise);
            let at = if fs::rename(p, &blank).is_ok() { blank } else { p.to_path_buf() };
            fs::remove_file(&at).inspect_err(|_| {
                // (it stays where the user can find it, under its own name: its contents are gone already)
                if at != p {
                    let _ = fs::rename(&at, p);
                }
            })
        });
        // (the progress is the file's whole size whatever happened, so the bar still reaches the end)
        *done = start + size;
        match result {
            Ok(()) => {
                report.files += 1;
                report.bytes += size;
            }
            Err(e) => report.failed.push((p.to_path_buf(), e.to_string())),
        }
        noise.fill(&mut [0u8; 8]);
    }
    for p in paths {
        one(p, total, &mut done, &mut noise, &mut report, cancel, progress);
        if report.stopped {
            break;
        }
    }
    progress(total, total, Path::new(""));
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(tag: &str) -> PathBuf {
        let b = std::env::temp_dir().join(format!("rf-shred-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&b);
        fs::create_dir_all(&b).unwrap();
        b
    }

    #[test]
    fn overwriting_changes_every_byte_region_and_then_cuts_the_file() {
        let b = base("over");
        let f = b.join("gizli.txt");
        let secret = "parola: 1234\n".repeat(200_000);
        fs::write(&f, &secret).unwrap();
        let mut seen = 0;
        overwrite(&f, Some(7), &mut |n| seen += n).unwrap();
        assert_eq!(seen, secret.len() as u64, "every byte was written over");
        assert_eq!(fs::metadata(&f).unwrap().len(), 0, "and the file was cut");
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn the_noise_has_no_run_of_the_old_bytes() {
        let mut n = Noise(42);
        let mut buf = vec![0u8; 4096];
        n.fill(&mut buf);
        assert!(buf.windows(16).all(|w| w.iter().any(|&x| x != w[0])), "no 16 equal bytes in a row");
    }

    #[test]
    fn files_and_folders_are_gone_and_the_rest_stays() {
        let b = base("all");
        let dir = b.join("Eski");
        fs::create_dir_all(dir.join("iç/boş")).unwrap();
        fs::write(dir.join("iç/a.txt"), vec![1u8; 3_000_000]).unwrap();
        fs::write(dir.join("b.txt"), b"bbb").unwrap();
        let ro = b.join("salt-okunur.txt");
        fs::write(&ro, b"ro").unwrap();
        let mut perm = fs::metadata(&ro).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&ro, perm).unwrap();
        let keep = b.join("kalsın.txt");
        fs::write(&keep, b"keep").unwrap();
        assert_eq!(measure(&[dir.clone(), ro.clone()]), Totals { files: 3, bytes: 3_000_005 });
        let mut last = (0, 0);
        let r = shred(&[dir.clone(), ro.clone()], &AtomicBool::new(false), &mut |d, t, _| last = (d, t));
        assert!(r.failed.is_empty(), "{:?}", r.failed);
        assert_eq!((r.files, r.bytes), (3, 3_000_005));
        assert_eq!(last, (3_000_005, 3_000_005));
        assert!(!dir.exists() && !ro.exists());
        // nothing else is in the folder: no file under a blank name was left behind
        let left: Vec<_> = fs::read_dir(&b).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("kalsın.txt")]);
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn a_stop_before_the_start_touches_nothing() {
        let b = base("stop");
        let f = b.join("a.txt");
        fs::write(&f, b"aaa").unwrap();
        let r = shred(&[f.clone()], &AtomicBool::new(true), &mut |_, _, _| {});
        assert!(r.stopped);
        assert_eq!(fs::read(&f).unwrap(), b"aaa");
        let _ = fs::remove_dir_all(&b);
    }
}
