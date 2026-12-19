//! One-click cleanup (the owner, 2026-12-19: what people do by hand with Win+R `temp`, `%temp%` and `prefetch`, select all and
//! delete, and then emptying the Recycle Bin, in one click, with a list of what was deleted).
//!
//! Three folders are cleaned: the user's own temporary folder (`%TEMP%`), Windows' temporary folder (`%SystemRoot%\Temp`) and the
//! Prefetch folder (`%SystemRoot%\Prefetch`). The last two belong to the administrators: they are cleaned in a copy of DS Explorer
//! started with Windows' "runas" verb ([`clean_elevated`]), after Windows' own prompt, and that copy trusts nothing it is given (it
//! asks Windows where those folders are, as [`crate::desktop::shared_delete`] does). The Recycle Bin is `crate::recycle::empty`.
//!
//! What is deleted is what the person would delete by hand, with two cautions that hand deleting lacks: an item changed in the last
//! hour is left (an installer that is running keeps its files there, and taking them away breaks it), and a link is removed as a
//! link, never followed out of the folder. A file a program holds open cannot be deleted and is counted as left, as Windows' "skip"
//! would. Deleting is for good here, as in Disk Cleanup: what lies in these folders is the programs' own scratch, not the user's.
//!
//! The copy engine is not used (the owner asked that copying is not touched): this is `std::fs`, file by file.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A folder the cleanup empties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    /// `%TEMP%`, what Win+R `%temp%` opens.
    UserTemp,
    /// `%SystemRoot%\Temp`, what Win+R `temp` opens.
    WindowsTemp,
    /// `%SystemRoot%\Prefetch`, what Win+R `prefetch` opens. Windows writes it again as programs start (their first starts after
    /// cleaning are a little slower).
    Prefetch,
    /// Microsoft Edge's cache of web pages (`%LOCALAPPDATA%\Microsoft\Edge\User Data\Default\Cache`): pictures and scripts of sites
    /// visited, downloaded again when needed. Cookies, passwords and history are elsewhere and not touched (the owner, 2026-12-19).
    EdgeCache,
    /// Google Chrome's, the same.
    ChromeCache,
    /// Windows Update's downloaded installers (`%SystemRoot%\SoftwareDistribution\Download`), kept after they were installed. An
    /// update being installed now has files changed within the hour, which are left.
    WindowsUpdate,
}

impl Place {
    pub const ALL: [Place; 6] = [Place::UserTemp, Place::WindowsTemp, Place::Prefetch, Place::EdgeCache, Place::ChromeCache, Place::WindowsUpdate];

    pub fn key(self) -> &'static str {
        match self {
            Place::UserTemp => "user-temp",
            Place::WindowsTemp => "windows-temp",
            Place::Prefetch => "prefetch",
            Place::EdgeCache => "edge-cache",
            Place::ChromeCache => "chrome-cache",
            Place::WindowsUpdate => "windows-update",
        }
    }

    pub fn from_key(k: &str) -> Option<Place> {
        Place::ALL.into_iter().find(|p| p.key() == k)
    }

    /// Only an administrator may change it.
    pub fn needs_admin(self) -> bool {
        matches!(self, Place::WindowsTemp | Place::Prefetch | Place::WindowsUpdate)
    }

    /// Where it is on this PC (asked of Windows, never taken from a caller).
    pub fn dir(self) -> Option<PathBuf> {
        match self {
            Place::UserTemp => Some(std::env::temp_dir()).filter(|d| d.is_absolute()),
            Place::WindowsTemp => windows_dir().map(|w| w.join("Temp")),
            Place::Prefetch => windows_dir().map(|w| w.join("Prefetch")),
            Place::EdgeCache => local_app_data().map(|l| l.join(r"Microsoft\Edge\User Data\Default\Cache")),
            Place::ChromeCache => local_app_data().map(|l| l.join(r"Google\Chrome\User Data\Default\Cache")),
            Place::WindowsUpdate => windows_dir().map(|w| w.join(r"SoftwareDistribution\Download")),
        }
    }
}

/// `%LOCALAPPDATA%`, from the environment (the browsers keep their caches under it).
fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute())
}

#[cfg(windows)]
fn windows_dir() -> Option<PathBuf> {
    use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
    let mut buf = [0u16; 260];
    let n = unsafe { GetWindowsDirectoryW(Some(&mut buf)) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

#[cfg(not(windows))]
fn windows_dir() -> Option<PathBuf> {
    None
}

/// An item changed this recently is left alone.
pub const KEEP_NEWER_THAN: Duration = Duration::from_secs(60 * 60);

/// What a folder holds before cleaning.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scan {
    pub files: u64,
    pub bytes: u64,
    /// The folder could be read (an administrator's folder cannot, from a normal copy: its size is known only after cleaning).
    pub readable: bool,
}

/// Counts what `dir` holds (files and their sizes, links not followed). Blocking.
pub fn scan(dir: &Path) -> Scan {
    let Ok(rd) = std::fs::read_dir(dir) else { return Scan::default() };
    let mut s = Scan { readable: true, ..Scan::default() };
    for e in rd.flatten() {
        let (f, b) = size_of_tree(&e.path());
        s.files += f;
        s.bytes += b;
    }
    s
}

fn size_of_tree(p: &Path) -> (u64, u64) {
    let Ok(m) = std::fs::symlink_metadata(p) else { return (0, 0) };
    if m.file_type().is_symlink() {
        return (1, 0);
    }
    if !m.is_dir() {
        return (1, m.len());
    }
    let Ok(rd) = std::fs::read_dir(p) else { return (0, 0) };
    rd.flatten().map(|e| size_of_tree(&e.path())).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}

/// One item of the folder that was deleted (a folder with all that was in it, or what of it could go).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    pub path: PathBuf,
    pub bytes: u64,
    pub files: u64,
    pub is_dir: bool,
}

/// How cleaning a folder went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub removed: Vec<Removed>,
    /// Files that could not go (held open by a program, or refused), or were changed in the last hour.
    pub left: u64,
    pub left_bytes: u64,
}

impl Report {
    pub fn bytes(&self) -> u64 {
        self.removed.iter().map(|r| r.bytes).sum()
    }
    pub fn files(&self) -> u64 {
        self.removed.iter().map(|r| r.files).sum()
    }
}

/// Deletes what lies in `dir` (not `dir` itself), item by item, leaving what changed after `keep_after`. Blocking.
pub fn clean(dir: &Path, keep_after: SystemTime) -> Report {
    let mut report = Report::default();
    // (read-only mode: the trial or license ended; nothing is deleted)
    if crate::readonly::on() {
        return report;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return report };
    for e in rd.flatten() {
        let p = e.path();
        let is_dir = std::fs::symlink_metadata(&p).map(|m| m.is_dir()).unwrap_or(false);
        let mut t = Tally::default();
        remove_tree(&p, keep_after, &mut t);
        if t.files > 0 || (is_dir && !p.exists()) {
            report.removed.push(Removed { path: p, bytes: t.bytes, files: t.files, is_dir });
        }
        report.left += t.left;
        report.left_bytes += t.left_bytes;
    }
    // biggest first: the list shows what made the space
    report.removed.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    report
}

#[derive(Default)]
struct Tally {
    files: u64,
    bytes: u64,
    left: u64,
    left_bytes: u64,
}

fn remove_tree(p: &Path, keep_after: SystemTime, t: &mut Tally) {
    let Ok(m) = std::fs::symlink_metadata(p) else { return };
    let recent = m.modified().is_ok_and(|at| at > keep_after);
    if m.file_type().is_symlink() {
        // the link itself, never what it points at
        if !recent && (std::fs::remove_dir(p).is_ok() || std::fs::remove_file(p).is_ok()) {
            t.files += 1;
        } else {
            t.left += 1;
        }
        return;
    }
    if m.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                remove_tree(&e.path(), keep_after, t);
            }
        }
        // (only an empty folder goes: one with a file left in it stays, with that file)
        let _ = std::fs::remove_dir(p);
        return;
    }
    if recent {
        t.left += 1;
        t.left_bytes += m.len();
        return;
    }
    let mut perms = m.permissions();
    if perms.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = std::fs::set_permissions(p, perms);
    }
    if std::fs::remove_file(p).is_ok() {
        t.files += 1;
        t.bytes += m.len();
    } else {
        t.left += 1;
        t.left_bytes += m.len();
    }
}

// ---------- the administrator's folders, in an elevated copy ----------

/// The first argument of the elevated copy; then the report file and the keys of the places to clean.
pub const ARG: &str = "--clean-system";

/// How the elevated part ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Elevated {
    /// Done: the report of each place.
    Done(Vec<(Place, Report)>),
    /// The user said no to Windows' question. Nothing was changed.
    Declined,
    /// It could not start, did not end in time, or wrote no report.
    Failed,
}

/// The report file's name: the elevated copy writes nothing else, and only a file of this name.
const REPORT_NAME: &str = "dsexplorer-cleanup-report.txt";

/// Cleans `places` (those that need an administrator) in an elevated copy, after Windows' prompt. `work_dir`: a folder of the
/// user's where the copy leaves its report. Blocks until it ends (at most ten minutes): off the interface thread.
#[cfg(windows)]
pub fn clean_elevated(places: &[Place], work_dir: &Path) -> Elevated {
    use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{PCWSTR, w};
    let places: Vec<Place> = places.iter().copied().filter(|p| p.needs_admin()).collect();
    if places.is_empty() {
        return Elevated::Done(Vec::new());
    }
    let report = work_dir.join(REPORT_NAME);
    let _ = std::fs::remove_file(&report);
    let r = report.to_string_lossy();
    if r.contains('"') || r.ends_with('\\') {
        return Elevated::Failed;
    }
    let mut line = format!("{ARG} \"{r}\"");
    for p in &places {
        line.push(' ');
        line.push_str(p.key());
    }
    let Ok(exe) = std::env::current_exe() else { return Elevated::Failed };
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (file, args) = (wide(&exe.to_string_lossy()), wide(&line));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                return Elevated::Declined;
            }
            log::warn!("cleanup: the elevated copy could not start: {e}");
            return Elevated::Failed;
        }
        if info.hProcess.is_invalid() {
            return Elevated::Failed;
        }
        let waited = WaitForSingleObject(info.hProcess, 10 * 60_000);
        let mut code = 1u32;
        let ended = waited == WAIT_OBJECT_0 && GetExitCodeProcess(info.hProcess, &mut code).is_ok();
        let _ = CloseHandle(info.hProcess);
        if !ended || code != 0 {
            log::warn!("cleanup: the elevated copy ended with {code} (wait {})", waited.0);
        }
    }
    let text = std::fs::read_to_string(&report);
    let _ = std::fs::remove_file(&report);
    match text {
        Ok(t) => Elevated::Done(parse_report(&t)),
        Err(_) => Elevated::Failed,
    }
}

/// The elevated copy: `args` after [`ARG`] are the report file and the places' keys. It cleans only the administrator's places,
/// found by asking Windows, and writes the report only to a file of [`REPORT_NAME`]. 0 when it wrote the report.
#[cfg(windows)]
pub fn helper_main(args: &[String]) -> i32 {
    let Some(report) = args.first().map(PathBuf::from) else { return 2 };
    if report.file_name().and_then(|n| n.to_str()) != Some(REPORT_NAME) || !report.parent().is_some_and(Path::is_dir) {
        return 2;
    }
    let keep_after = SystemTime::now() - KEEP_NEWER_THAN;
    let mut done = Vec::new();
    for key in &args[1..] {
        let Some(place) = Place::from_key(key).filter(|p| p.needs_admin()) else { continue };
        let Some(dir) = place.dir() else { continue };
        done.push((place, clean(&dir, keep_after)));
    }
    if std::fs::write(&report, write_report(&done)).is_ok() { 0 } else { 2 }
}

/// The report as text: a line per place (`place\t<key>\t<left>\t<left bytes>`), then a line per item
/// (`item\t<bytes>\t<files>\t<d|f>\t<path>`). Pure.
pub fn write_report(done: &[(Place, Report)]) -> String {
    let mut out = String::new();
    for (place, r) in done {
        out.push_str(&format!("place\t{}\t{}\t{}\n", place.key(), r.left, r.left_bytes));
        for i in &r.removed {
            out.push_str(&format!("item\t{}\t{}\t{}\t{}\n", i.bytes, i.files, if i.is_dir { "d" } else { "f" }, i.path.display()));
        }
    }
    out
}

/// [`write_report`]'s other way. Pure.
pub fn parse_report(text: &str) -> Vec<(Place, Report)> {
    let mut out: Vec<(Place, Report)> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.splitn(5, '\t').collect();
        match f.as_slice() {
            ["place", key, left, left_bytes] => {
                if let Some(p) = Place::from_key(key) {
                    out.push((p, Report { removed: Vec::new(), left: left.parse().unwrap_or(0), left_bytes: left_bytes.parse().unwrap_or(0) }));
                }
            }
            ["item", bytes, files, kind, path] => {
                if let Some((_, r)) = out.last_mut() {
                    r.removed.push(Removed { path: PathBuf::from(path), bytes: bytes.parse().unwrap_or(0), files: files.parse().unwrap_or(0), is_dir: *kind == "d" });
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Place, Removed, Report, clean, parse_report, scan, write_report};
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dsx-cleanup-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn cleaning_empties_the_folder_but_keeps_it_and_what_changed_recently() {
        let d = scratch("clean");
        std::fs::write(d.join("a.tmp"), vec![0u8; 1000]).unwrap();
        std::fs::create_dir_all(d.join("setup").join("deep")).unwrap();
        std::fs::write(d.join("setup").join("deep").join("b.bin"), vec![0u8; 500]).unwrap();
        let before = scan(&d);
        assert_eq!((before.files, before.bytes, before.readable), (2, 1500, true));
        // everything is "recent" for a cut-off in the past: nothing goes
        let kept = clean(&d, SystemTime::now() - Duration::from_secs(3600));
        assert_eq!((kept.files(), kept.left), (0, 2));
        assert!(d.join("a.tmp").exists());
        // a cut-off after the files were written: everything goes, the folder stays
        let r = clean(&d, SystemTime::now() + Duration::from_secs(60));
        assert_eq!((r.files(), r.bytes(), r.left), (2, 1500, 0));
        assert!(d.exists() && std::fs::read_dir(&d).unwrap().next().is_none());
        // the biggest first
        assert_eq!(r.removed[0].path, d.join("a.tmp"));
        assert!(r.removed[1].is_dir);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_that_cannot_be_read_scans_as_unreadable() {
        let s = scan(&std::env::temp_dir().join("dsx-cleanup-test-nothing-here-at-all"));
        assert!(!s.readable);
    }

    #[test]
    fn the_report_reads_back_as_it_was_written() {
        let done = vec![
            (Place::WindowsTemp, Report { removed: vec![Removed { path: PathBuf::from(r"C:\Windows\Temp\a b.log"), bytes: 10, files: 1, is_dir: false }], left: 3, left_bytes: 99 }),
            (Place::Prefetch, Report { removed: vec![Removed { path: PathBuf::from(r"C:\Windows\Prefetch\X.pf"), bytes: 7, files: 1, is_dir: false }], left: 0, left_bytes: 0 }),
        ];
        assert_eq!(parse_report(&write_report(&done)), done);
    }

    #[test]
    fn only_the_two_windows_folders_need_an_administrator() {
        assert!(!Place::UserTemp.needs_admin());
        assert!(Place::WindowsTemp.needs_admin() && Place::Prefetch.needs_admin());
        for p in Place::ALL {
            assert_eq!(Place::from_key(p.key()), Some(p));
        }
    }
}
