//! dsexplorer' side of DS Filee, Shivam Dynamic's file converter (the donut of formats at the cursor; a .NET program of its own, from
//! `darshbhalodi/shivam-dynamic-filee`). DS Filee is never code loaded into dsexplorer: .NET and its 145 MB of converters stay out of
//! dsexplorer' process and its download, and a crash of one never takes down the other. dsexplorer only starts it: "Convert with DS
//! Filee" on files opens DS Filee's donut for them, the Add-ons page's Open button opens its window, and with "Start DS Filee with
//! DS Explorer" on (switched on by installing it) DS Filee waits in the tray, so a Ctrl + drag out of DS Explorer opens its donut.
//!
//! WHICH COPY. The add-on (`addons.json`, installed on the user's click into `<local data>\addons\filee\`) comes first; else a copy
//! the user installed with DS Filee's own Setup (found by its uninstall entry). Without either, the menu row does not show.
//!
//! WHY THE ID IS "filee". Every released dsexplorer reads the same `addons.json` and looks for `<id>.exe` at the top of the zip.
//! DS Filee's portable zip has `Filee.exe` there; Windows finds it as `filee.exe` too, so an older dsexplorer installs and opens it
//! as well instead of showing a card whose install fails.
//!
//! ITS DATA. The portable zip carries a `filee.portable` marker: DS Filee then keeps its settings beside its exe and leaves Windows
//! alone (no start with Windows, no Explorer menu: `PortableMode.DisableIntegration` in DS Filee). Beside the exe, an add-on update
//! (a new version folder, the old one removed) would lose them, so the add-on copy is started with `FILEE_DATA_DIR` naming
//! `<local data>\ds-filee`, as HyperDownload keeps its data in `<local data>\hyperdownload`.

use std::path::{Path, PathBuf};

/// The add-on's id in `addons.json`.
pub const ID: &str = "filee";

/// The variable DS Filee reads for its data folder (`UserDataStore.DirectoryVariable` there).
const DATA_VARIABLE: &str = "FILEE_DATA_DIR";

/// DS Filee Setup's uninstall entry (`SetupNames.UninstallKey` there; its AppGuid is DS Filee's own, not the original Filee's).
#[cfg(windows)]
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{C7FA6BC2-F9FE-406B-898B-F25A1AAA715E}_is1";

/// The list file's name start that DS Filee deletes after reading it (`CommandLine.ListFilePrefix` there). It deletes only such
/// a file in the temp folder, so the name has to be this.
const LIST_PREFIX: &str = "Filee-convert-";

/// How long a command line may be before the files go through a list file. CreateProcess takes 32767 UTF-16 units; the rest is
/// room for the quotes Rust adds (FileeExplorerMenu.c in DS Filee draws the same line).
const COMMAND_LINE_LIMIT: usize = 32_000;

/// A DS Filee this PC can start.
#[derive(Clone, Debug, PartialEq)]
enum Found {
    /// The add-on (portable): started with its data folder in dsexplorer' local data.
    Addon(PathBuf),
    /// Installed with DS Filee's own Setup: its data is its own.
    Installed(PathBuf),
}

impl Found {
    fn exe(&self) -> &Path {
        match self {
            Found::Addon(p) | Found::Installed(p) => p,
        }
    }
}

/// `<local data>\ds-filee`: the add-on copy's settings, presets and engines, kept across its updates.
fn data_dir() -> Option<PathBuf> {
    crate::settings::local_data_dir().map(|d| d.join("ds-filee"))
}

/// The `Filee.exe` DS Filee's Setup installed (per user first, then for every user), if it is still there.
#[cfg(windows)]
fn installed_copy() -> Option<PathBuf> {
    [windows_registry::CURRENT_USER, windows_registry::LOCAL_MACHINE].into_iter().find_map(|hive| {
        let folder = hive.open(UNINSTALL_KEY).ok()?.get_string("InstallLocation").ok()?;
        let exe = Path::new(folder.trim()).join("Filee.exe");
        exe.is_file().then_some(exe)
    })
}

#[cfg(not(windows))]
fn installed_copy() -> Option<PathBuf> {
    None
}

fn find() -> Option<Found> {
    crate::addons::program(ID).map(Found::Addon).or_else(|| installed_copy().map(Found::Installed))
}

/// Whether a DS Filee is there to start (the menu row shows only then). A look at one file and one registry key, as the menu's
/// other add-on rows do (`addons::installed`).
pub fn available() -> bool {
    find().is_some()
}

/// The length CreateProcess sees for `exe` started with `args`: each part in UTF-16, with two quotes and a space.
fn command_line_len(exe: &Path, args: &[std::ffi::OsString]) -> usize {
    let len = |s: &std::ffi::OsStr| s.to_string_lossy().encode_utf16().count() + 3;
    len(exe.as_os_str()) + args.iter().map(|a| len(a.as_os_str())).sum::<usize>()
}

/// How the files are handed over: on the command line (`--convert a b …`) while it fits, else in a list file.
#[derive(Debug, PartialEq)]
enum Handover {
    Args(Vec<std::ffi::OsString>),
    List(String),
}

/// [`Handover`] for `files` started from `exe`. Pure.
fn handover(exe: &Path, files: &[PathBuf]) -> Handover {
    let mut args: Vec<std::ffi::OsString> = vec!["--convert".into()];
    args.extend(files.iter().map(|f| f.as_os_str().to_owned()));
    if command_line_len(exe, &args) <= COMMAND_LINE_LIMIT {
        Handover::Args(args)
    } else {
        Handover::List(list_body(files))
    }
}

/// A list file's text: one path per line, UTF-8 (`CommandLine.ReadListFile` in DS Filee trims each line and skips blank ones).
fn list_body(files: &[PathBuf]) -> String {
    let mut s = String::new();
    for f in files {
        s.push_str(&f.to_string_lossy());
        s.push_str("\r\n");
    }
    s
}

/// A fresh list file name in the temp folder, one DS Filee will delete once read.
fn list_path(temp: &Path, pid: u32, nanos: u128) -> PathBuf {
    temp.join(format!("{LIST_PREFIX}dsx-{pid}-{nanos}.txt"))
}

/// A command that starts `copy`, the add-on one with its data folder.
fn command(copy: &Found) -> std::process::Command {
    let mut cmd = std::process::Command::new(copy.exe());
    if let Found::Addon(_) = copy
        && let Some(data) = data_dir()
    {
        let _ = std::fs::create_dir_all(&data);
        cmd.env(DATA_VARIABLE, data);
    }
    if let Some(dir) = copy.exe().parent() {
        cmd.current_dir(dir);
    }
    cmd
}

/// "Convert with DS Filee": DS Filee's donut for `files` (a running DS Filee takes them over: it lets one copy run). Off the UI
/// thread: the files are checked, a list file may be written and a program started.
pub fn convert(files: Vec<PathBuf>) {
    std::thread::spawn(move || {
        // (DS Filee drops a path that is not there; with none left there is nothing to open it for)
        let files: Vec<PathBuf> = files.into_iter().filter(|f| f.exists()).collect();
        if files.is_empty() {
            return;
        }
        let Some(copy) = find() else { return };
        let mut cmd = command(&copy);
        let list = match handover(copy.exe(), &files) {
            Handover::Args(args) => {
                cmd.args(args);
                None
            }
            Handover::List(body) => {
                let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
                let path = list_path(&std::env::temp_dir(), std::process::id(), nanos);
                if let Err(e) = std::fs::write(&path, body) {
                    log::warn!("DS Filee: could not write the list of files {}: {e}", path.display());
                    return;
                }
                cmd.arg("--convert-list").arg(&path);
                Some(path)
            }
        };
        if let Err(e) = cmd.spawn() {
            log::warn!("DS Filee: could not start {}: {e}", copy.exe().display());
            // (DS Filee deletes the list once read; one it never got is ours to remove)
            if let Some(path) = list {
                let _ = std::fs::remove_file(path);
            }
        }
    });
}

/// Whether `exe` is a DS Filee program (`Filee.exe`, any case), not one of the helpers that run from its folder.
fn is_filee(exe: &Path) -> bool {
    exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Filee.exe"))
}

/// Whether a DS Filee runs already: the add-on's or the one DS Filee's Setup installed. Both count. A copy started with its own
/// data folder keeps its own single-instance name, so the add-on would not hand over to an installed one that runs: two would
/// then both answer Ctrl + drag with a donut. Blocking (a walk over the processes).
#[cfg(windows)]
fn running() -> bool {
    let folders = [crate::addons::dir_of(ID), installed_copy().and_then(|e| e.parent().map(Path::to_path_buf))];
    folders.into_iter().flatten().any(|dir| rf_win::folder_procs::running_in(&dir).iter().any(|(_, exe)| is_filee(exe)))
}

#[cfg(not(windows))]
fn running() -> bool {
    false
}

/// DS Filee in the tray (`--background`: no window), unless one runs already. Its Ctrl + drag donut works only while it runs. A
/// DS Filee that runs is never started again with `--background`: it takes a later launch as "show Filee" and would open its window
/// (`HandleCommandLine` in DS Filee). Off the UI thread.
pub fn start_background() {
    std::thread::spawn(|| {
        let Some(copy) = find() else { return };
        if running() {
            return;
        }
        if let Err(e) = command(&copy).arg("--background").spawn() {
            log::warn!("DS Filee: could not start {} in the background: {e}", copy.exe().display());
        }
    });
}

/// At DS Explorer's start (with a window, or in the background at sign-in): [`start_background`] when the switch is on
/// (`Settings::ds_filee_with_app`). DS Filee is started by DS Explorer, never put among Windows' startup programs.
pub fn start_with_app(cx: &gpui_kit::App) {
    if cx.global::<crate::settings::Settings>().ds_filee_with_app {
        start_background();
    }
}

/// The Add-ons page's Open: DS Filee's own window (its home page with the drop zone, presets and settings). Off the UI thread.
pub fn open() {
    std::thread::spawn(|| {
        let Some(copy) = find() else { return };
        if let Err(e) = command(&copy).spawn() {
            log::warn!("DS Filee: could not start {}: {e}", copy.exe().display());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_few_files_go_on_the_command_line_after_convert() {
        let exe = Path::new(r"C:\Users\u\AppData\Local\dsexplorer\addons\filee\2.6.0\filee.exe");
        let files = vec![PathBuf::from(r"C:\photos\a b.heic"), PathBuf::from(r"D:\docs\report.docx")];
        assert_eq!(
            handover(exe, &files),
            Handover::Args(vec!["--convert".into(), r"C:\photos\a b.heic".into(), r"D:\docs\report.docx".into()])
        );
    }

    #[test]
    fn a_selection_too_long_for_a_command_line_goes_through_a_list_file() {
        let exe = Path::new(r"C:\filee\Filee.exe");
        // 400 paths of about 100 characters: more than CreateProcess takes
        let files: Vec<PathBuf> = (0..400).map(|i| PathBuf::from(format!(r"C:\{}\file {i}.png", "x".repeat(90)))).collect();
        match handover(exe, &files) {
            Handover::List(body) => {
                let lines: Vec<&str> = body.lines().collect();
                assert_eq!(lines.len(), 400);
                assert_eq!(lines[7], files[7].to_string_lossy());
            }
            other => panic!("expected a list file, got {other:?}"),
        }
        // and right at the edge it still fits
        let one = vec![PathBuf::from(format!(r"C:\{}", "y".repeat(COMMAND_LINE_LIMIT - 40)))];
        assert!(matches!(handover(exe, &one), Handover::Args(_)));
    }

    #[test]
    fn the_length_counts_utf16_units_with_quotes_and_a_space() {
        // "Ö" is one UTF-16 unit, "😀" two: what CreateProcess counts
        let args: Vec<std::ffi::OsString> = vec!["Ö".into(), "😀".into()];
        assert_eq!(command_line_len(Path::new("a.exe"), &args), (5 + 3) + (1 + 3) + (2 + 3));
    }

    #[test]
    fn the_list_file_has_the_name_ds_filee_deletes() {
        let p = list_path(Path::new(r"C:\Temp"), 42, 7);
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with(LIST_PREFIX) && name.ends_with(".txt"), "{name}");
        assert_eq!(p.parent(), Some(Path::new(r"C:\Temp")));
    }

    #[test]
    fn only_filee_exe_counts_as_ds_filee_running() {
        assert!(is_filee(Path::new(r"C:\x\addons\filee\2.6.0\filee.exe")));
        assert!(is_filee(Path::new(r"C:\Program Files\DS Filee\Filee.exe")));
        // (helpers in its folder, such as the bundled 7-Zip, are not DS Filee itself)
        assert!(!is_filee(Path::new(r"C:\x\addons\filee\2.6.0\engines\7z.exe")));
        assert!(!is_filee(Path::new(r"C:\x\filee-cli.exe")));
    }

    #[test]
    fn the_listed_add_on_is_a_plain_x64_zip_with_the_exe_ds_filee_ships() {
        let list: crate::addons::Manifest = serde_json::from_slice(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../addons.json")).unwrap()).unwrap();
        let a = list.addons.iter().find(|a| a.id == ID).expect("DS Filee is in addons.json");
        assert!(crate::addons::valid_version(&a.version));
        let x64 = a.files.get("x64").expect("an x64 zip");
        assert!(x64.url.starts_with("https://github.com/darshbhalodi/shivam-dynamic-filee/releases/download/"), "{}", x64.url);
        assert!(x64.url.contains(&format!("/v{}/", a.version)), "the zip is the listed version's: {}", x64.url);
        assert!(x64.sha256.len() == 64 && x64.sha256.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(x64.size > 0);
    }
}
