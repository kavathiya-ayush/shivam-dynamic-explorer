//! Splitting a big file into pieces and joining them back (the owner, 2026-12-19): a 10 GB film onto a FAT32 pen drive (no file
//! there may be 4 GB or more), or a file sent in pieces small enough for an e-mail. The pieces are `name.ext.001`, `.002`, … beside
//! the file, the way 7-Zip and other splitters name them, so any of those can join them too.
//!
//! Every piece is written under a temporary name and renamed when whole; the file itself is never changed. Joining writes the whole
//! file under a temporary name too, and checks that its size is the sum of the pieces before it takes its name.

use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};

/// The biggest file a FAT32 drive holds: 4 GiB less one byte.
pub const FAT32: u64 = 4 * 1024 * 1024 * 1024 - 1;

/// The name of piece `n` (from 1) of `file`: `file.001`.
pub fn part_path(file: &Path, n: u32) -> PathBuf {
    let mut s = file.as_os_str().to_owned();
    s.push(format!(".{n:03}"));
    PathBuf::from(s)
}

/// Whether `path` is the first piece of a split file (`*.001`).
pub fn is_first_part(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "001") && path.file_stem().is_some_and(|s| !s.is_empty())
}

/// The file the pieces of `first` (`name.ext.001`) join into: `name.ext`.
pub fn joined_path(first: &Path) -> Option<PathBuf> {
    is_first_part(first).then(|| first.with_extension(""))
}

/// The pieces that belong with `first`, in order: `.001`, `.002`, … for as long as they are there.
pub fn parts_of(first: &Path) -> Vec<PathBuf> {
    let Some(file) = joined_path(first) else { return Vec::new() };
    let mut out = Vec::new();
    for n in 1..=9999u32 {
        let p = part_path(&file, n);
        if !p.is_file() {
            break;
        }
        out.push(p);
    }
    out
}

/// How many pieces of at most `part` bytes a file of `len` bytes makes.
pub fn count_parts(len: u64, part: u64) -> u64 {
    if part == 0 { 0 } else { len.div_ceil(part).max(1) }
}

/// A size typed for the pieces: "700 MB", "4 GB", "25mb", "1,5 GB", a bare number in MB; at least 64 KB.
pub fn parse_part_size(text: &str) -> Option<u64> {
    let t = text.trim().to_lowercase().replace(',', ".");
    let split = t.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let n: f64 = num.parse().ok()?;
    let unit = unit.trim();
    let mul: f64 = match unit {
        "" | "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "g" | "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        "k" | "kb" | "kib" => 1024.0,
        "b" => 1.0,
        _ => return None,
    };
    let bytes = (n * mul).round();
    (bytes.is_finite() && bytes >= 64.0 * 1024.0 && bytes <= 1e15).then(|| bytes as u64)
}

fn temp_of(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".dsx-part");
    PathBuf::from(s)
}

/// Copies exactly `len` bytes (or to the end) from `input` into `out`, calling `step(bytes)` as it goes.
fn copy_n(input: &mut impl Read, out: &mut impl Write, len: u64, buf: &mut [u8], cancel: &AtomicBool, step: &mut dyn FnMut(u64)) -> Result<u64> {
    let mut left = len;
    let mut done = 0;
    while left > 0 {
        if cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        let want = buf.len().min(left.min(usize::MAX as u64) as usize);
        let n = input.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        left -= n as u64;
        done += n as u64;
        step(n as u64);
    }
    Ok(done)
}

/// Splits `file` into pieces of at most `part` bytes beside it. `progress(done bytes, all bytes)`. The pieces, in order.
pub fn split(file: &Path, part: u64, cancel: &AtomicBool, progress: &mut dyn FnMut(u64, u64)) -> Result<Vec<PathBuf>> {
    let len = fs::metadata(file).with_context(|| format!("{}", file.display()))?.len();
    let count = count_parts(len, part);
    if count < 2 {
        bail!("the file is not bigger than one piece");
    }
    if count > 9999 {
        bail!("that would make more than 9999 pieces");
    }
    for n in 1..=count as u32 {
        let p = part_path(file, n);
        if p.exists() {
            bail!("{} is in the way", p.display());
        }
    }
    let mut input = File::open(file).with_context(|| format!("{}", file.display()))?;
    let mut buf = vec![0u8; 1 << 20];
    let mut made = Vec::new();
    let mut done = 0u64;
    let result = (|| -> Result<()> {
        for n in 1..=count as u32 {
            let dest = part_path(file, n);
            let tmp = temp_of(&dest);
            let _ = fs::remove_file(&tmp);
            let mut out = BufWriter::with_capacity(1 << 20, File::create_new(&tmp).with_context(|| format!("{}", tmp.display()))?);
            let written = copy_n(&mut input, &mut out, part, &mut buf, cancel, &mut |b| {
                done += b;
                progress(done, len);
            });
            let finished = written.and_then(|_| {
                out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
                Ok(())
            });
            if let Err(e) = finished {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
            fs::rename(&tmp, &dest)?;
            made.push(dest);
        }
        Ok(())
    })();
    if let Err(e) = result {
        // (a stopped or failed split leaves nothing half done: the pieces made so far go)
        for p in &made {
            let _ = fs::remove_file(p);
        }
        return Err(e);
    }
    Ok(made)
}

/// Joins the pieces of `first` (`name.ext.001`, `.002`, …) into `name.ext` beside them (`name (2).ext` when that is taken). The
/// pieces are left. `progress(done bytes, all bytes)`. The joined file.
pub fn join(first: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf> {
    let parts = parts_of(first);
    if parts.is_empty() {
        bail!("{} is not the first piece of a split file", first.display());
    }
    let mut dest = joined_path(first).context("not a first piece")?;
    if dest.exists() {
        dest = free_name(&dest);
    }
    let total: u64 = parts.iter().map(|p| fs::metadata(p).map_or(0, |m| m.len())).sum();
    let tmp = temp_of(&dest);
    let _ = fs::remove_file(&tmp);
    let result = (|| -> Result<()> {
        let mut out = BufWriter::with_capacity(1 << 20, File::create_new(&tmp).with_context(|| format!("{}", tmp.display()))?);
        let mut buf = vec![0u8; 1 << 20];
        let mut done = 0u64;
        for p in &parts {
            let mut input = File::open(p).with_context(|| format!("{}", p.display()))?;
            copy_n(&mut input, &mut out, u64::MAX, &mut buf, cancel, &mut |b| {
                done += b;
                progress(done, total);
            })?;
        }
        let f = out.into_inner().map_err(|e| e.into_error())?;
        f.sync_all()?;
        let len = f.metadata()?.len();
        if len != total {
            bail!("the joined file is {len} bytes, the pieces {total}");
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, &dest)?;
    Ok(dest)
}

/// `name (2).ext`, `name (3).ext`, … the first that is free.
fn free_name(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, ext) = match name.rfind('.').filter(|&i| i > 0) {
        Some(i) => (name[..i].to_string(), name[i..].to_string()),
        None => (name.clone(), String::new()),
    };
    (2..)
        .map(|n| path.with_file_name(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("some name is free")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_splits_into_pieces_that_join_to_the_same_bytes() {
        let d = std::env::temp_dir().join(format!("rf-split-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let f = d.join("film.mkv");
        let data: Vec<u8> = (0..300_000u32).map(|x| (x * 7 % 253) as u8).collect();
        fs::write(&f, &data).unwrap();
        let parts = split(&f, 100_000, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], d.join("film.mkv.001"));
        assert!(f.exists(), "the file itself stays");
        assert!(split(&f, 100_000, &AtomicBool::new(false), &mut |_, _| {}).is_err(), "pieces already there are not written over");
        assert_eq!(parts_of(&parts[0]), parts);
        let joined = join(&parts[0], &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(joined, d.join("film (2).mkv"), "the file is still there, so the joined one takes a free name");
        assert_eq!(fs::read(&joined).unwrap(), data);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn sizes_and_names() {
        assert_eq!(parse_part_size("700 MB"), Some(700 * 1024 * 1024));
        assert_eq!(parse_part_size("1,5 gb"), Some(1536 * 1024 * 1024));
        assert_eq!(parse_part_size("25"), Some(25 * 1024 * 1024));
        assert_eq!(parse_part_size("1 kb"), None, "too small");
        assert_eq!(parse_part_size("lots"), None);
        assert_eq!(count_parts(10, 4), 3);
        assert_eq!(count_parts(8, 4), 2);
        assert!(is_first_part(Path::new(r"C:\a\b.zip.001")));
        assert!(!is_first_part(Path::new(r"C:\a\b.zip.002")));
        assert_eq!(joined_path(Path::new(r"C:\a\b.zip.001")), Some(PathBuf::from(r"C:\a\b.zip")));
    }
}
