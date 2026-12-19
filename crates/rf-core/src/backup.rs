//! Folder backup (the owner, 2026-12-19): a folder copied into another place, `dest\<folder's name>`, so that the copy holds every
//! file of the folder. Each run copies only what is new or changed since the last (by size and time); nothing is ever deleted at the
//! destination, so a file removed from the folder by mistake is still in the backup. A file is written beside its place first and
//! renamed over it only when whole, so a run that is stopped never leaves a half file in the backup.
//!
//! Links and junctions are not followed (they could lead outside the folder, or round in a circle).
//!
//! OLDER VERSIONS (the owner, 2026-12-19, when asked for: `keep` > 0). A file that changed is not simply written over: its copy in
//! the backup first moves into `dest\.dsx-versions\<folder's name>\<the same subfolders>` as `name (2026-12-19 14-32-05).ext`, its
//! own last-change time, and only the newest `keep` of each file are kept there. [`versions`] lists them for "Previous versions".

use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// Files written (new or changed).
    pub copied: usize,
    pub copied_bytes: u64,
    /// Files that were already the same in the backup.
    pub unchanged: usize,
    /// (the file, why it could not be copied)
    pub failed: Vec<(PathBuf, String)>,
    /// The run was stopped before every file was looked at.
    pub cancelled: bool,
}

/// Where `source` is backed up inside `dest`: `dest\<source's name>`.
pub fn target_of(source: &Path, dest: &Path) -> PathBuf {
    dest.join(source.file_name().unwrap_or(source.as_os_str()))
}

/// Why a backup of `source` into `dest` cannot be made, if it cannot: the backup would be inside the folder itself (it would copy
/// itself without end), or the folder inside its own backup.
pub fn refusal(source: &Path, dest: &Path) -> Option<&'static str> {
    let norm = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase().replace('/', "\\");
    let (s, t) = (norm(source), norm(&target_of(source, dest)));
    let inside = |a: &str, b: &str| a == b || a.starts_with(&format!("{b}\\"));
    if inside(&t, &s) || inside(&s, &t) { Some("the backup would be inside the folder") } else { None }
}

/// Whether the file at `to` is already the same as the one whose metadata is `from` (same size, and not older).
fn same(from: &std::fs::Metadata, to: &Path) -> bool {
    let Ok(t) = std::fs::metadata(to) else { return false };
    let older = |m: &std::fs::Metadata| m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    t.is_file() && t.len() == from.len() && older(&t) >= older(from)
}

/// Copies one file: beside its place under a temporary name, the source's time put on it, then renamed over the old copy.
fn copy_file(from: &Path, to: &Path, modified: Option<SystemTime>) -> std::io::Result<u64> {
    let part = to.with_file_name(format!("{}.dsx-part", to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
    let result = (|| {
        let bytes = std::fs::copy(from, &part)?;
        if let Some(t) = modified {
            // (so that the next run sees the copy as the same; a drive that cannot keep times only copies the file again next time)
            let _ = std::fs::File::options().write(true).open(&part).and_then(|f| f.set_modified(t));
        }
        std::fs::rename(&part, to)?;
        Ok(bytes)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// The folder of the older versions of `source`'s backup in `dest`.
pub fn versions_root(source: &Path, dest: &Path) -> PathBuf {
    dest.join(VERSIONS).join(source.file_name().unwrap_or(source.as_os_str()))
}

/// The folder older versions are kept in, at the top of a backup destination.
pub const VERSIONS: &str = ".dsx-versions";

/// `name (2026-12-19 14-32-05).ext` for a version of `name.ext` last changed at `when`.
pub fn version_name(name: &str, when: SystemTime) -> String {
    let at: chrono::DateTime<chrono::Local> = when.into();
    let stamp = at.format("%Y-%m-%d %H-%M-%S");
    match name.rfind('.').filter(|&i| i > 0) {
        Some(i) => format!("{} ({stamp}){}", &name[..i], &name[i..]),
        None => format!("{name} ({stamp})"),
    }
}

/// Whether `candidate` is a version of `name` written by [`version_name`].
fn is_version_of(candidate: &str, name: &str) -> bool {
    let (stem, ext) = match name.rfind('.').filter(|&i| i > 0) {
        Some(i) => (&name[..i], &name[i..]),
        None => (name, ""),
    };
    // "stem (" + 19 characters of the time + ")" + ext
    candidate.len() == stem.len() + 2 + 19 + 1 + ext.len()
        && candidate.starts_with(stem)
        && candidate[stem.len()..].starts_with(" (")
        && candidate.ends_with(&format!("){ext}"))
}

/// The older versions of `name` in the folder `dir`, newest first.
fn versions_in(dir: &Path, name: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| is_version_of(&e.file_name().to_string_lossy(), name))
        .map(|e| e.path())
        .collect();
    // (the time in the name sorts as text)
    v.sort();
    v.reverse();
    v
}

/// The copies of `file` (somewhere under `source`) in its backup in `dest`: the backed-up copy first when there is one, then the
/// older versions, newest first.
pub fn versions(file: &Path, source: &Path, dest: &Path) -> Vec<PathBuf> {
    let Ok(rel) = file.strip_prefix(source) else { return Vec::new() };
    let Some(name) = file.file_name().map(|n| n.to_string_lossy().into_owned()) else { return Vec::new() };
    let mut out = Vec::new();
    let current = target_of(source, dest).join(rel);
    if current.is_file() {
        out.push(current);
    }
    if let Some(sub) = rel.parent() {
        out.extend(versions_in(&versions_root(source, dest).join(sub), &name));
    }
    out
}

/// Moves the backed-up copy `to` (of the file `rel` in the folder) into the versions folder, and keeps only the newest `keep`.
fn keep_version(to: &Path, rel: &Path, source: &Path, dest: &Path, keep: usize) -> std::io::Result<Option<(PathBuf, PathBuf)>> {
    let Some(name) = rel.file_name().map(|n| n.to_string_lossy().into_owned()) else { return Ok(None) };
    let when = std::fs::metadata(to).and_then(|m| m.modified()).unwrap_or_else(|_| SystemTime::now());
    let dir = versions_root(source, dest).join(rel.parent().unwrap_or(Path::new("")));
    std::fs::create_dir_all(&dir)?;
    let version = dir.join(version_name(&name, when));
    if version.exists() {
        // (the same time twice: that version is already kept)
        std::fs::remove_file(to)?;
    } else {
        std::fs::rename(to, &version)?;
    }
    for old in versions_in(&dir, &name).into_iter().skip(keep) {
        let _ = std::fs::remove_file(old);
    }
    Ok(Some((version, to.to_path_buf())))
}

/// Backs `source` up into `dest` (see the top of this file). `progress(files looked at, current name)` is called as it goes.
pub fn run(source: &Path, dest: &Path, cancelled: &dyn Fn() -> bool, progress: &dyn Fn(usize, &str)) -> std::io::Result<Report> {
    run_keeping(source, dest, 0, cancelled, progress)
}

/// [`run`], keeping the newest `keep` older versions of each changed file (0: none, the old copy is written over).
pub fn run_keeping(source: &Path, dest: &Path, keep: usize, cancelled: &dyn Fn() -> bool, progress: &dyn Fn(usize, &str)) -> std::io::Result<Report> {
    if let Some(why) = refusal(source, dest) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, why));
    }
    if !source.is_dir() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "the folder is not there"));
    }
    let target = target_of(source, dest);
    std::fs::create_dir_all(&target)?;
    let mut report = Report::default();
    let mut seen = 0usize;
    // (folders to walk: the one in the source and its place in the backup)
    let mut stack = vec![(source.to_path_buf(), target)];
    while let Some((from_dir, to_dir)) = stack.pop() {
        let entries = match std::fs::read_dir(&from_dir) {
            Ok(e) => e,
            Err(e) => {
                report.failed.push((from_dir, e.to_string()));
                continue;
            }
        };
        for entry in entries.flatten() {
            if cancelled() {
                report.cancelled = true;
                return Ok(report);
            }
            let from = entry.path();
            let to = to_dir.join(entry.file_name());
            // (symlink_metadata: a link is seen as itself, never followed)
            let Ok(meta) = std::fs::symlink_metadata(&from) else { continue };
            if meta.file_type().is_symlink() || is_reparse(&meta) {
                continue;
            }
            if meta.is_dir() {
                if let Err(e) = std::fs::create_dir_all(&to) {
                    report.failed.push((from, e.to_string()));
                } else {
                    stack.push((from, to));
                }
                continue;
            }
            seen += 1;
            progress(seen, &entry.file_name().to_string_lossy());
            if same(&meta, &to) {
                report.unchanged += 1;
                continue;
            }
            // the copy that is about to be written over goes to the older versions first
            let mut moved = None;
            if keep > 0 && to.is_file() {
                let rel = from.strip_prefix(source).unwrap_or(&from).to_path_buf();
                match keep_version(&to, &rel, source, dest, keep) {
                    Ok(m) => moved = m,
                    Err(e) => {
                        report.failed.push((from, e.to_string()));
                        continue;
                    }
                }
            }
            match copy_file(&from, &to, meta.modified().ok()) {
                Ok(bytes) => {
                    report.copied += 1;
                    report.copied_bytes += bytes;
                }
                Err(e) => {
                    // (the old copy goes back to its place: the backup is never left with less than it had)
                    if let Some((version, place)) = moved
                        && !place.exists()
                    {
                        let _ = std::fs::copy(&version, &place);
                    }
                    report.failed.push((from, e.to_string()));
                }
            }
        }
    }
    Ok(report)
}

/// A junction or another reparse point that `symlink_metadata` does not call a link.
#[cfg(windows)]
fn is_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse(_: &std::fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{refusal, run, run_keeping, target_of, version_name, versions};

    #[test]
    fn only_new_and_changed_files_are_copied_and_nothing_is_deleted() {
        let root = std::env::temp_dir().join(format!("dsx-backup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (src, dest) = (root.join("Photos"), root.join("Drive"));
        std::fs::create_dir_all(src.join("2026")).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(src.join("a.txt"), "one").unwrap();
        std::fs::write(src.join("2026").join("b.txt"), "two").unwrap();

        let first = run(&src, &dest, &|| false, &|_, _| {}).unwrap();
        assert_eq!((first.copied, first.unchanged), (2, 0));
        let copy = target_of(&src, &dest);
        assert_eq!(std::fs::read_to_string(copy.join("2026").join("b.txt")).unwrap(), "two");

        let again = run(&src, &dest, &|| false, &|_, _| {}).unwrap();
        assert_eq!((again.copied, again.unchanged), (0, 2), "nothing changed, nothing copied");

        std::fs::write(src.join("a.txt"), "changed").unwrap();
        std::fs::remove_file(src.join("2026").join("b.txt")).unwrap();
        let third = run(&src, &dest, &|| false, &|_, _| {}).unwrap();
        assert_eq!(third.copied, 1);
        assert_eq!(std::fs::read_to_string(copy.join("a.txt")).unwrap(), "changed");
        assert!(copy.join("2026").join("b.txt").exists(), "a file removed from the folder stays in the backup");
        assert!(!copy.join("a.txt.dsx-part").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn changed_files_keep_their_newest_older_versions() {
        let root = std::env::temp_dir().join(format!("dsx-backup-versions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (src, dest) = (root.join("Docs"), root.join("Drive"));
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        let file = src.join("sub").join("note.txt");
        let base = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
        for (i, text) in ["v1", "v2", "v3", "v4"].into_iter().enumerate() {
            std::fs::write(&file, text).unwrap();
            let f = std::fs::File::options().write(true).open(&file).unwrap();
            f.set_modified(base + std::time::Duration::from_secs(60 * i as u64)).unwrap();
            drop(f);
            run_keeping(&src, &dest, 2, &|| false, &|_, _| {}).unwrap();
        }
        let found = versions(&file, &src, &dest);
        assert_eq!(found.len(), 3, "the backed-up copy and two older versions: {found:?}");
        assert_eq!(std::fs::read_to_string(&found[0]).unwrap(), "v4");
        assert_eq!(std::fs::read_to_string(&found[1]).unwrap(), "v3");
        assert_eq!(std::fs::read_to_string(&found[2]).unwrap(), "v2");
        assert!(target_of(&src, &dest).join("sub").join("note.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn version_names_carry_the_time() {
        let t = std::time::SystemTime::now();
        let n = version_name("report.final.docx", t);
        assert!(n.starts_with("report.final (") && n.ends_with(").docx"), "{n}");
        assert!(super::is_version_of(&n, "report.final.docx"));
        assert!(!super::is_version_of("report.final.docx", "report.final.docx"));
        assert!(version_name("README", t).starts_with("README ("));
    }

    #[test]
    #[cfg(windows)]
    fn a_backup_inside_its_own_folder_is_refused() {
        assert!(refusal(Path::new(r"D:\Photos"), Path::new(r"D:\Photos")).is_some());
        assert!(refusal(Path::new(r"D:\Photos"), Path::new(r"D:\Photos\backup")).is_some());
        assert!(refusal(Path::new(r"D:\Photos"), Path::new(r"D:\")).is_some(), "the copy would be the folder itself");
        assert!(refusal(Path::new(r"D:\Photos\2026"), Path::new(r"D:\")).is_none(), "D:\\2026 is beside the folder, not in it");
        assert!(refusal(Path::new(r"D:\Photos"), Path::new(r"E:\Backup")).is_none());
    }
}
