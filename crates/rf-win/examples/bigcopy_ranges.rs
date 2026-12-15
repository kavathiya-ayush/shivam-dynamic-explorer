//! One big file, copied three ways, to see whether splitting a single file over several threads beats CopyFile2 (what the copy
//! engine does today: one thread per file). Each way is timed twice: when it returns, and after the copy is flushed to the disk
//! (FlushFileBuffers), so a copy that only reached the cache does not look faster than one that reached the disk.
//!
//!     cargo run --profile fast -p rf-win --example bigcopy_ranges -- <source file> <destination folder> [runs] [threads]
//!
//! Ways: `copyfile2` (buffered, as `fastcopy::copy_file`), `copyfile2-nobuf` (COPY_FILE_NO_BUFFERING), `ranges-N` (N threads,
//! each reading and writing its own part of the file through unbuffered handles, 8 MB at a time, the file's size set first).
//! The source is read once before each way, so every way reads it from the cache alike when it fits there.

use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Instant;

use windows::Win32::Storage::FileSystem::{COPY_FILE_NO_BUFFERING, COPYFILE2_EXTENDED_PARAMETERS, COPYFILE_FLAGS, CopyFile2};
use windows::core::PCWSTR;

const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
const CHUNK: u64 = 8 << 20;

fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain([0]).collect()
}

fn flush(p: &Path) {
    use std::os::windows::io::AsRawHandle;
    let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
    unsafe {
        windows::Win32::Storage::FileSystem::FlushFileBuffers(windows::Win32::Foundation::HANDLE(f.as_raw_handle())).unwrap();
    }
}

fn warm(src: &Path) {
    let mut f = std::fs::File::open(src).unwrap();
    let mut buf = vec![0u8; 8 << 20];
    while std::io::Read::read(&mut f, &mut buf).unwrap() > 0 {}
}

fn copyfile2(src: &Path, dst: &Path, flags: u32) {
    let (s, d) = (wide(src), wide(dst));
    let params = COPYFILE2_EXTENDED_PARAMETERS {
        dwSize: std::mem::size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32,
        dwCopyFlags: COPYFILE_FLAGS(flags),
        ..Default::default()
    };
    unsafe { CopyFile2(PCWSTR(s.as_ptr()), PCWSTR(d.as_ptr()), Some(&params)) }.unwrap();
}

/// A buffer aligned for unbuffered I/O (4 KB sectors and pages).
struct Aligned {
    ptr: *mut u8,
    len: usize,
}
impl Aligned {
    fn new(len: usize) -> Self {
        let layout = std::alloc::Layout::from_size_align(len, 4096).unwrap();
        Self { ptr: unsafe { std::alloc::alloc(layout) }, len }
    }
    fn buf(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}
impl Drop for Aligned {
    fn drop(&mut self) {
        unsafe { std::alloc::dealloc(self.ptr, std::alloc::Layout::from_size_align(self.len, 4096).unwrap()) }
    }
}

fn ranges(src: &Path, dst: &Path, threads: usize) {
    let size = std::fs::metadata(src).unwrap().len();
    // the whole sectors go through unbuffered handles; the tail (under 4 KB) is written buffered at the end
    let whole = size / 4096 * 4096;
    {
        let f = std::fs::File::create(dst).unwrap();
        f.set_len(whole).unwrap();
    }
    let chunks = whole.div_ceil(CHUNK);
    let next = std::sync::atomic::AtomicU64::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let r = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_NO_BUFFERING).open(src).unwrap();
                let w = std::fs::OpenOptions::new().write(true).custom_flags(FILE_FLAG_NO_BUFFERING).open(dst).unwrap();
                let mut a = Aligned::new(CHUNK as usize);
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= chunks {
                        break;
                    }
                    let at = i * CHUNK;
                    let n = CHUNK.min(whole - at) as usize;
                    let buf = &mut a.buf()[..n];
                    let mut got = 0;
                    while got < n {
                        got += r.seek_read(&mut buf[got..], at + got as u64).unwrap();
                    }
                    let mut put = 0;
                    while put < n {
                        put += w.seek_write(&buf[put..], at + put as u64).unwrap();
                    }
                }
            });
        }
    });
    if whole < size {
        let r = std::fs::File::open(src).unwrap();
        let mut tail = vec![0u8; (size - whole) as usize];
        r.seek_read(&mut tail, whole).unwrap();
        let w = std::fs::OpenOptions::new().write(true).open(dst).unwrap();
        w.seek_write(&tail, whole).unwrap();
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let src = PathBuf::from(&a[1]);
    let dir = PathBuf::from(&a[2]);
    let runs: usize = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(3);
    let counts: Vec<usize> = a.get(4).map_or(vec![2, 4, 8], |s| s.split(',').filter_map(|x| x.parse().ok()).collect());
    let size = std::fs::metadata(&src).unwrap().len();
    std::fs::create_dir_all(&dir).unwrap();
    let dst = dir.join("bigcopy_ranges.out");
    let mut ways: Vec<(String, Box<dyn Fn(&Path, &Path)>)> = vec![
        ("copyfile2".into(), Box::new(|s: &Path, d: &Path| copyfile2(s, d, 0))),
        ("copyfile2-nobuf".into(), Box::new(|s: &Path, d: &Path| copyfile2(s, d, COPY_FILE_NO_BUFFERING.0))),
    ];
    for n in counts {
        ways.push((format!("ranges-{n}"), Box::new(move |s: &Path, d: &Path| ranges(s, d, n))));
    }
    println!("{} ({:.2} GB) -> {}", src.display(), size as f64 / 1e9, dir.display());
    println!("{:<18} {:>10} {:>10} {:>12}", "way", "done ms", "+flush ms", "GB/s (disk)");
    for (name, f) in &ways {
        let (mut done, mut flushed) = (Vec::new(), Vec::new());
        for _ in 0..runs {
            let _ = std::fs::remove_file(&dst);
            warm(&src);
            let t = Instant::now();
            f(&src, &dst);
            done.push(t.elapsed().as_secs_f64() * 1e3);
            flush(&dst);
            flushed.push(t.elapsed().as_secs_f64() * 1e3);
            assert_eq!(std::fs::metadata(&dst).unwrap().len(), size, "{name}: wrong size");
        }
        let med = |v: &mut Vec<f64>| {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v[v.len() / 2]
        };
        let (d, fl) = (med(&mut done), med(&mut flushed));
        println!("{name:<18} {d:>10.0} {fl:>10.0} {:>12.2}", size as f64 / 1e9 / (fl / 1e3));
    }
    let _ = std::fs::remove_file(&dst);
}
