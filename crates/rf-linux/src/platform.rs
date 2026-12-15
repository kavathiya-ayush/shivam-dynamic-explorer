//! Scaffolding implementations for the Linux platform layer.
//!
//! Only the minimum needed to compile `rf-app` and open a working window on
//! Linux lives here for now (`known`, `drives`, `listing`, `encoding`, `osver`,
//! `single_instance`, `handover`). Full freedesktop implementations (Trash,
//! UDisks2, inotify, `copy_file_range`, icon themes, `xdg-mime`) will replace
//! these stubs in follow-up PRs.
#![allow(dead_code, unused_variables)]

pub mod accent {
    use std::sync::atomic::{AtomicU32, Ordering};

    pub const DEFAULT_ACCENT: u32 = 0x0078D4;
    static OVERRIDE: AtomicU32 = AtomicU32::new(u32::MAX);

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct AccentPalette {
        pub shades: [u32; 7],
    }

    impl AccentPalette {
        pub fn light2(&self) -> u32 { self.shades[1] }
        pub fn dark1(&self) -> u32 { self.shades[4] }
        pub fn base(&self) -> u32 { self.shades[3] }
    }

    pub fn parse_palette(raw: &[u8]) -> Option<AccentPalette> {
        if raw.len() < 28 { return None; }
        let mut shades = [0u32; 7];
        for (i, chunk) in raw.chunks_exact(4).take(7).enumerate() {
            shades[i] = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        }
        Some(AccentPalette { shades })
    }

    // The desktop's accent colour (issue 2): KDE's AccentColor, a pywal palette (the colour a riced Hyprland or Sway desktop is
    // drawn in), GNOME's accent-color. Files are read at once; GNOME's setting needs `gsettings`, asked on a thread of its own so the
    // first paint never waits for it (the next paint has it).
    static GNOME: std::sync::OnceLock<(Option<u32>, Option<bool>)> = std::sync::OnceLock::new();
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    fn home() -> std::path::PathBuf { std::env::var_os("HOME").map(Into::into).unwrap_or_default() }

    fn rgb_of(text: &str) -> Option<u32> {
        let p: Vec<u32> = text.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (p.len() >= 3).then(|| (p[0].min(255) << 16) | (p[1].min(255) << 8) | p[2].min(255))
    }

    fn kde_value(section: &str, key: &str) -> Option<String> {
        kde_value_in(&std::fs::read_to_string(dirs::config_dir()?.join("kdeglobals")).ok()?, section, key)
    }

    /// A value of KDE's `kdeglobals` (an ini file).
    fn kde_value_in(text: &str, section: &str, key: &str) -> Option<String> {
        let mut inside = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                inside = line == format!("[{section}]");
            } else if inside {
                if let Some(v) = line.strip_prefix(key).and_then(|r| r.strip_prefix('=')) {
                    return Some(v.to_string());
                }
            }
        }
        None
    }

    fn pywal() -> Option<(u32, bool)> {
        pywal_in(&std::fs::read_to_string(home().join(".cache/wal/colors.json")).ok()?)
    }

    /// pywal's `colors.json`: its `color4` is the colour a pywal theme draws its accents in (bars, borders), and its background
    /// says dark or light.
    fn pywal_in(text: &str) -> Option<(u32, bool)> {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        let accent = parse_hex(v["colors"]["color4"].as_str()?)?;
        let bg = parse_hex(v["special"]["background"].as_str()?)?;
        Some((accent, luminance(bg) < 0.5))
    }

    pub fn gnome_named(name: &str) -> Option<u32> {
        Some(match name.trim().trim_matches('\'') {
            "blue" => 0x3584E4,
            "teal" => 0x2190A4,
            "green" => 0x3A944A,
            "yellow" => 0xC88800,
            "orange" => 0xED5B00,
            "red" => 0xE62D42,
            "pink" => 0xD56199,
            "purple" => 0x9141AC,
            "slate" => 0x6F8396,
            _ => return None,
        })
    }

    fn gnome() -> (Option<u32>, Option<bool>) {
        if let Some(v) = GNOME.get() {
            return *v;
        }
        if !ASKED.swap(true, Ordering::Relaxed) {
            std::thread::spawn(|| {
                let ask = |key: &str| {
                    std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", key]).stderr(std::process::Stdio::null()).output().ok()
                        .filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                };
                let accent = ask("accent-color").and_then(|n| gnome_named(&n));
                let dark = ask("color-scheme").map(|s| s.contains("dark"));
                let _ = GNOME.set((accent, dark));
            });
        }
        (None, None)
    }

    fn luminance(c: u32) -> f32 {
        let (r, g, b) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
        (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
    }

    /// (accent, dark), read again at most every few seconds: the palette asks on every paint, and a changed wallpaper (pywal) or
    /// desktop setting is followed soon enough
    /// The desktop's colour as last read: (when, accent, dark, whether GNOME had answered).
    static LAST: parking_lot::Mutex<Option<(std::time::Instant, Option<u32>, bool, bool)>> = parking_lot::Mutex::new(None);

    /// Forgets the colour read last: the next look reads the desktop again (a new pywal palette was just written; without this
    /// it showed only once the 3 s were over).
    pub fn forget() { *LAST.lock() = None; }

    fn desktop() -> (Option<u32>, bool) {
        let mut last = LAST.lock();
        let gnome_now = GNOME.get().is_some();
        if let Some((at, a, d, had_gnome)) = *last {
            if at.elapsed() < std::time::Duration::from_secs(3) && had_gnome == gnome_now {
                return (a, d);
            }
        }
        let accent = kde_value("General", "AccentColor").and_then(|v| rgb_of(&v)).or_else(|| pywal().map(|p| p.0)).or_else(|| gnome().0);
        let dark = read_dark();
        *last = Some((std::time::Instant::now(), accent, dark, GNOME.get().is_some()));
        (accent, dark)
    }

    pub fn desktop_accent() -> Option<u32> { desktop().0 }

    fn mix(c: u32, with: u32, t: f32) -> u32 {
        let ch = |s: u32| -> u32 {
            let (a, b) = (((c >> s) & 255) as f32, ((with >> s) & 255) as f32);
            ((a + (b - a) * t).round() as u32).min(255) << s
        };
        ch(16) | ch(8) | ch(0)
    }

    pub fn system_palette() -> Option<AccentPalette> { Some(from_color(desktop_accent().unwrap_or(DEFAULT_ACCENT))) }

    pub fn set_override(color: Option<u32>) {
        OVERRIDE.store(color.unwrap_or(u32::MAX), Ordering::Relaxed);
    }

    pub fn override_color() -> Option<u32> {
        let v = OVERRIDE.load(Ordering::Relaxed);
        (v != u32::MAX).then_some(v)
    }

    pub fn palette() -> Option<AccentPalette> {
        Some(from_color(color()))
    }

    /// Windows' seven accent shades (light 3, 2, 1, the colour, dark 1, 2, 3), made from one colour.
    pub fn from_color(base: u32) -> AccentPalette {
        let w = 0xFFFFFF;
        AccentPalette { shades: [mix(base, w, 0.60), mix(base, w, 0.40), mix(base, w, 0.20), base, mix(base, 0, 0.20), mix(base, 0, 0.40), mix(base, 0, 0.60)] }
    }

    pub fn parse_hex(text: &str) -> Option<u32> {
        let s = text.trim().trim_start_matches('#');
        if s.len() != 6 { return None; }
        u32::from_str_radix(s, 16).ok()
    }

    pub fn to_hex(color: u32) -> String { format!("#{:06X}", color & 0x00FF_FFFF) }
    pub fn color() -> u32 { override_color().or_else(desktop_accent).unwrap_or(DEFAULT_ACCENT) }
    pub fn dark_from_value(light_theme: Option<u32>) -> bool { light_theme == Some(0) }
    /// KDE's window colour, a pywal background, GNOME's colour scheme, a GTK theme named dark; dark when nothing says.
    pub fn system_is_dark() -> bool { desktop().1 }
    fn read_dark() -> bool {
        if let Some(bg) = kde_value("Colors:Window", "BackgroundNormal").and_then(|v| rgb_of(&v)) {
            return luminance(bg) < 0.5;
        }
        if let Some((_, dark)) = pywal() {
            return dark;
        }
        if let Some(dark) = gnome().1 {
            return dark;
        }
        std::env::var("GTK_THEME").map_or(true, |t| t.to_ascii_lowercase().contains("dark"))
    }
    pub fn apps_use_dark() -> bool { system_is_dark() }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn kde_accent_and_window_colour_are_read() {
            let text = "[General]\nAccentColor=61,174,233\n\n[Colors:Window]\nBackgroundNormal=32,35,38\n";
            assert_eq!(kde_value_in(text, "General", "AccentColor").and_then(|v| rgb_of(&v)), Some(0x3DAEE9));
            let bg = kde_value_in(text, "Colors:Window", "BackgroundNormal").and_then(|v| rgb_of(&v)).unwrap();
            assert!(luminance(bg) < 0.5);
            assert_eq!(kde_value_in(text, "Colors:View", "BackgroundNormal"), None);
        }

        #[test]
        fn a_pywal_palette_gives_the_accent_and_dark() {
            let text = r##"{"special": {"background": "#0b0d10", "foreground": "#c2c2c3"}, "colors": {"color0": "#0b0d10", "color4": "#3D5E85"}}"##;
            assert_eq!(pywal_in(text), Some((0x3D5E85, true)));
            assert_eq!(pywal_in("{}"), None);
        }

        #[test]
        fn gnome_names_and_shades() {
            assert_eq!(gnome_named("'purple'"), Some(0x9141AC));
            assert_eq!(gnome_named("'nope'"), None);
            let p = from_color(0x3D5E85);
            assert_eq!(p.base(), 0x3D5E85);
            // lighter shades before the colour, darker after it
            assert!(luminance(p.light2()) > luminance(p.base()) && luminance(p.dark1()) < luminance(p.base()));
        }
    }
}

pub mod apppkg {
    use std::path::Path;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Kind { Msix, MsixBundle, Apk, Ipa, Nuget }

    #[derive(Debug, Clone, Default)]
    pub struct AppInfo {
        pub name: Option<String>,
        pub id: Option<String>,
        pub version: Option<String>,
        pub publisher: Option<String>,
        pub arch: Vec<String>,
        pub min_os: Option<String>,
        pub permissions: usize,
        pub description: Option<String>,
        pub icon_png: Option<Vec<u8>>,
    }

    pub fn icon(_bytes: &[u8], _max: u32) -> Option<crate::thumbs::Bgra> { None }
    pub fn kind_of(_path: &Path) -> Option<Kind> { None }
    pub fn info(_path: &Path) -> Option<(Kind, AppInfo)> { None }
}

pub mod apps {
    use std::path::{Path, PathBuf};

    #[derive(Debug, Clone)]
    pub struct App {
        pub name: String,
        pub id: String,
    }

    impl App {
        pub fn parsing(&self) -> String { self.id.clone() }
    }

    #[derive(Debug, Clone)]
    pub enum Direct {
        Shortcut(PathBuf),
        Packaged(String),
        Nothing,
    }

    pub fn direct_way(_id: &str, _target: Option<PathBuf>, _args: Option<String>, _shortcut: Option<PathBuf>) -> Direct {
        Direct::Nothing
    }
    pub fn direct_way_of(_app: &App) -> Direct { Direct::Nothing }
    pub fn launch_directly_for_probe(_app: &App) -> anyhow::Result<()> { anyhow::bail!("not implemented on Linux yet") }

    /// The folders applications' `.desktop` entries are read from: the user's first, then the system's (XDG Base Directory).
    fn data_dirs() -> Vec<PathBuf> {
        let mut v = Vec::new();
        if let Some(d) = dirs::data_dir() {
            v.push(d);
        }
        let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
        v.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
        v
    }

    /// One application's `[Desktop Entry]`, as much of it as the app list and starting it need.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Entry {
        /// The `.desktop` file's name ("firefox.desktop"): the id the list gives and the app gives back.
        id: String,
        name: String,
        exec: String,
        icon: String,
    }

    /// The entry a `.desktop` file's text holds, when it is one to show: a program with a name and a command, neither hidden
    /// nor `NoDisplay`, and its `TryExec=` (when it has one) really installed.
    fn entry_of(id: &str, text: &str) -> Option<Entry> {
        let mut section = false;
        let (mut name, mut exec, mut icon, mut kind) = (String::new(), String::new(), String::new(), String::new());
        let (mut try_exec, mut hidden, mut no_display) = (None, false, false);
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                section = line == "[Desktop Entry]";
                continue;
            }
            if !section || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim();
            match k.trim() {
                "Name" => name = v.to_string(),
                "Exec" => exec = v.to_string(),
                "Icon" => icon = v.to_string(),
                "TryExec" => try_exec = Some(v.to_string()),
                "Type" => kind = v.to_string(),
                "NoDisplay" => no_display = v.eq_ignore_ascii_case("true"),
                "Hidden" => hidden = v.eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
        if kind != "Application" || hidden || no_display || name.is_empty() || exec.is_empty() {
            return None;
        }
        if let Some(t) = try_exec.filter(|t| !t.is_empty()) {
            let there = if t.contains('/') { Path::new(&t).is_file() } else { crate::on_path(&t) };
            if !there {
                return None;
            }
        }
        Some(Entry { id: id.to_string(), name, exec, icon })
    }

    /// The applications of these data folders, each `.desktop` id once (the first folder keeps one it shares with a later
    /// folder, as the XDG spec says), sorted by name.
    fn entries_in(dirs: &[PathBuf]) -> Vec<Entry> {
        let mut by_id: std::collections::BTreeMap<String, Entry> = std::collections::BTreeMap::new();
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(d.join("applications")) else { continue };
            for e in rd.flatten() {
                let path = e.path();
                if path.extension().and_then(|x| x.to_str()) != Some("desktop") {
                    continue;
                }
                let Some(id) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
                if by_id.contains_key(&id) {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                if let Some(entry) = entry_of(&id, &text) {
                    by_id.insert(id, entry);
                }
            }
        }
        let mut v: Vec<Entry> = by_id.into_values().collect();
        v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        v
    }

    /// The installed applications of the desktop: what "All apps" lists and what the default-app chooser offers.
    pub fn list() -> anyhow::Result<Vec<App>> {
        Ok(entries_in(&data_dirs()).into_iter().map(|e| App { name: e.name, id: e.id }).collect())
    }

    /// An `Exec=` line as a program and its arguments, with the field codes the spec gives: `%f %F %u %U` are the file (none
    /// here: the app list starts a program, not a file), `%i` the icon, `%c` the name, `%k` the desktop file, `%%` a percent.
    fn exec_argv(exec: &str, icon: &str, name: &str, desktop_file: &str) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for w in crate::thumbnails::split_args(exec) {
            match w.as_str() {
                "%f" | "%F" | "%u" | "%U" => {}
                "%i" => {
                    if !icon.is_empty() {
                        out.push("--icon".into());
                        out.push(icon.into());
                    }
                }
                "%c" => out.push(name.into()),
                "%k" => out.push(desktop_file.into()),
                "%%" => out.push("%".into()),
                _ => out.push(w),
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// Starts `argv` and leaves it running on its own: without a terminal, and reaped on a thread of its own so it is no
    /// zombie of this window.
    fn spawn(argv: &[String]) -> anyhow::Result<()> {
        let mut child = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| anyhow::anyhow!("{}: {e}", argv[0]))?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }

    /// Starts one application of the list.
    pub fn launch(app: &App) -> anyhow::Result<()> {
        let dirs = data_dirs();
        let entry = entries_in(&dirs).into_iter().find(|e| e.id == app.id).ok_or_else(|| anyhow::anyhow!("{}: no application entry", app.id))?;
        let file = dirs.iter().map(|d| d.join("applications").join(&entry.id)).find(|p| p.is_file()).unwrap_or_default();
        let argv = exec_argv(&entry.exec, &entry.icon, &entry.name, &file.to_string_lossy())
            .ok_or_else(|| anyhow::anyhow!("{}: empty Exec=", entry.id))?;
        spawn(&argv)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn scratch(name: &str) -> PathBuf {
            let d = std::env::temp_dir().join(format!("rf-apps-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            d
        }

        fn desktop(name: &str, exec: &str) -> String {
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n")
        }

        /// The list the app asks for is the desktop's own applications (the public call, over XDG's folders).
        #[test]
        fn the_installed_applications_are_listed() {
            let d = scratch("xdg");
            let apps = d.join("applications");
            std::fs::create_dir_all(&apps).unwrap();
            std::fs::write(apps.join("firefox.desktop"), desktop("Firefox", "/usr/bin/firefox %u")).unwrap();
            std::fs::write(apps.join("hidden.desktop"), "[Desktop Entry]\nType=Application\nName=Hidden\nExec=x\nNoDisplay=true\n").unwrap();
            // SAFETY: this test alone sets these two variables, and it puts them back before it ends
            unsafe {
                std::env::set_var("XDG_DATA_HOME", &d);
                std::env::set_var("XDG_DATA_DIRS", d.join("system"));
            }
            let got = list();
            unsafe {
                std::env::remove_var("XDG_DATA_HOME");
                std::env::remove_var("XDG_DATA_DIRS");
            }
            let names: Vec<String> = got.unwrap().into_iter().map(|a| a.name).collect();
            assert_eq!(names, ["Firefox"]);
            let _ = std::fs::remove_dir_all(&d);
        }

        /// The list is read from the data folders: the user's entry wins over the system's of the same id, hidden and
        /// non-program entries are not apps, and the list is by name.
        #[test]
        fn the_application_list_is_read_once_per_id_and_sorted() {
            let d = scratch("list");
            let (user, system) = (d.join("user").join("applications"), d.join("system").join("applications"));
            std::fs::create_dir_all(&user).unwrap();
            std::fs::create_dir_all(&system).unwrap();
            std::fs::write(user.join("firefox.desktop"), desktop("Firefox", "/usr/bin/firefox %u")).unwrap();
            std::fs::write(system.join("firefox.desktop"), desktop("Firefox (system)", "/usr/bin/firefox")).unwrap();
            std::fs::write(system.join("gimp.desktop"), desktop("GIMP", "gimp %U")).unwrap();
            std::fs::write(system.join("hidden.desktop"), "[Desktop Entry]\nType=Application\nName=Hidden\nExec=x\nNoDisplay=true\n").unwrap();
            std::fs::write(system.join("gone.desktop"), "[Desktop Entry]\nType=Application\nName=Gone\nExec=x\nHidden=true\n").unwrap();
            std::fs::write(system.join("link.desktop"), "[Desktop Entry]\nType=Link\nName=A link\nURL=https://example.com\n").unwrap();
            std::fs::write(system.join("nothere.desktop"), "[Desktop Entry]\nType=Application\nName=Not here\nExec=x\nTryExec=/nonexistent/program\n").unwrap();
            std::fs::write(system.join("notes.txt"), "not a desktop entry").unwrap();
            let got: Vec<String> = entries_in(&[d.join("user"), d.join("system")]).into_iter().map(|e| e.name).collect();
            assert_eq!(got, ["Firefox", "GIMP"]);
            let _ = std::fs::remove_dir_all(&d);
        }

        /// `Exec=` becomes the program and its arguments; the field codes that stand for a file go (no file is opened), and
        /// the others are filled in.
        #[test]
        fn an_exec_line_becomes_the_program_and_its_arguments() {
            let argv = |exec, icon, name, file| exec_argv(exec, icon, name, file).unwrap();
            assert_eq!(argv("/usr/bin/firefox --new-window %u", "firefox", "Firefox", "/x/f.desktop"), ["/usr/bin/firefox", "--new-window"]);
            assert_eq!(argv("gimp %i %c %k %%", "gimp", "GIMP", "/x/g.desktop"), ["gimp", "--icon", "gimp", "GIMP", "/x/g.desktop", "%"]);
            // an empty icon gets no --icon with an empty argument
            assert_eq!(argv("app %i", "", "App", ""), ["app"]);
            assert_eq!(exec_argv("%f", "", "", ""), None, "nothing to start");
        }

        /// A program of the list really starts, detached, with the arguments its entry asks for.
        #[test]
        fn an_application_starts_from_its_entry() {
            let d = scratch("launch");
            let apps = d.join("applications");
            std::fs::create_dir_all(&apps).unwrap();
            let mark = d.join("started");
            std::fs::write(apps.join("probe.desktop"), desktop("Probe", &format!("/bin/sh -c \"echo hi > {}\" %U", mark.display()))).unwrap();
            let entry = entries_in(&[d.clone()]).into_iter().find(|e| e.id == "probe.desktop").unwrap();
            let argv = exec_argv(&entry.exec, &entry.icon, &entry.name, "").unwrap();
            spawn(&argv).unwrap();
            for _ in 0..100 {
                if mark.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert_eq!(std::fs::read_to_string(&mark).unwrap(), "hi\n");
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}


pub mod clipboard {
    use std::path::PathBuf;
    use crate::fileops::Transfer;

    pub enum Content {
        Png(Vec<u8>),
        Rgba { w: u32, h: u32, rgba: Vec<u8> },
        Text(String),
    }

    pub fn clear(_owner: isize) -> anyhow::Result<()> { Ok(()) }
    pub fn sequence() -> u32 { 0 }
    pub fn set_files(_owner: isize, _paths: &[PathBuf], _kind: Transfer) -> anyhow::Result<()> { Ok(()) }
    pub fn has_files() -> bool { false }
    pub fn can_paste() -> bool { false }
    pub fn get_files(_owner: isize) -> anyhow::Result<Option<(Vec<PathBuf>, Transfer)>> { Ok(None) }
    pub fn get_content(_owner: isize) -> anyhow::Result<Option<Content>> { Ok(None) }
    pub fn set_image(_owner: isize, _w: u32, _h: u32, _rgba: &[u8], _png: &[u8]) -> anyhow::Result<()> { Ok(()) }
}

pub mod complete {
    use std::path::PathBuf;

    /// Folder completions for `input`: the folders whose name starts with what was typed after
    /// the last separator, in any case, sorted the way the file list sorts names and at most
    /// `limit` of them. `~` at the start is the user's folder; hidden folders are left out unless
    /// `include_hidden`. Only folders, and only for an absolute place (what `completable` takes).
    pub fn complete_dirs(input: &str, limit: usize, include_hidden: bool) -> Vec<PathBuf> {
        if limit == 0 {
            return Vec::new();
        }
        let input = input.trim().trim_matches('"');
        let home = std::env::var("HOME").unwrap_or_default();
        let input = expand_home(input, &home);
        let Some(cut) = input.rfind('/') else { return Vec::new() };
        let (dir, prefix) = (&input[..=cut], input[cut + 1..].to_lowercase());
        if !dir.starts_with('/') {
            return Vec::new();
        }
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else { return out };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !include_hidden && name.starts_with('.') {
                continue;
            }
            if !name.to_lowercase().starts_with(&prefix) {
                continue;
            }
            // (a link to a folder counts, as it does in the file list)
            let path = PathBuf::from(dir).join(entry.file_name());
            if !path.is_dir() {
                continue;
            }
            out.push(path);
        }
        out.sort_by(|a, b| {
            rf_core::sort::natural_cmp(&a.file_name().unwrap_or_default().to_string_lossy(), &b.file_name().unwrap_or_default().to_string_lossy())
        });
        out.truncate(limit);
        out
    }

    /// `~` and `~/...` with the user's folder, as a shell and the address bar read them; any other
    /// text (another user's `~name`, a path) is kept as it is.
    fn expand_home(input: &str, home: &str) -> String {
        let home = home.trim_end_matches('/');
        if home.is_empty() {
            return input.to_string();
        }
        match input.strip_prefix('~') {
            Some("") => home.to_string(),
            Some(rest) if rest.starts_with('/') => format!("{home}{rest}"),
            _ => input.to_string(),
        }
    }
    pub fn completable(p: &str) -> bool { p.starts_with('/') || p.starts_with('~') }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn scratch(name: &str) -> PathBuf {
            let d = std::env::temp_dir().join(format!("rf-complete-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            d
        }

        #[test]
        fn typed_paths_complete_to_their_folders() {
            let base = scratch("dirs");
            for dir in ["Alpha", "alphabet", "Beta", ".hidden"] {
                std::fs::create_dir_all(base.join(dir)).unwrap();
            }
            std::fs::write(base.join("Alpha.txt"), b"x").unwrap();

            let names = |input: &str, limit: usize, hidden: bool| -> Vec<String> {
                complete_dirs(input, limit, hidden).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
            };
            assert_eq!(names(&format!("{}/Al", base.display()), 10, false), ["Alpha", "alphabet"], "prefix in any case, files left out");
            assert_eq!(names(&format!("{}/", base.display()), 10, false), ["Alpha", "alphabet", "Beta"], "hidden folders only when asked");
            assert!(names(&format!("{}/", base.display()), 10, true).contains(&".hidden".to_string()));
            assert_eq!(names(&format!("{}/", base.display()), 2, true).len(), 2, "the limit is kept");
            std::os::unix::fs::symlink(base.join("Alpha"), base.join("link")).unwrap();
            assert!(names(&format!("{}/li", base.display()), 10, false).contains(&"link".to_string()), "a link to a folder completes too");
            assert!(complete_dirs("relative/Al", 5, false).is_empty());
            assert!(complete_dirs(&format!("{}/missing/", base.display()), 5, false).is_empty());
            assert!(complete_dirs(&format!("{}/Al", base.display()), 0, false).is_empty(), "no limit, nothing");
            std::fs::remove_dir_all(&base).unwrap();
        }

        #[test]
        fn a_tilde_is_the_home_folder() {
            assert_eq!(expand_home("~/Pictures", "/home/ada"), "/home/ada/Pictures");
            assert_eq!(expand_home("~", "/home/ada"), "/home/ada");
            assert_eq!(expand_home("~", "/home/ada/"), "/home/ada");
            assert_eq!(expand_home("/tmp/x", "/home/ada"), "/tmp/x");
            assert_eq!(expand_home("~other/x", "/home/ada"), "~other/x");
            assert_eq!(expand_home("~/x", ""), "~/x", "no home known: as typed");
        }
    }
}

pub mod datefmt {
    use chrono::{DateTime, Local};

    pub fn short_date_time(dt: &DateTime<Local>) -> Option<String> {
        Some(dt.format("%Y-%m-%d %H:%M").to_string())
    }
    pub fn short_date(dt: &DateTime<Local>) -> Option<String> {
        Some(dt.format("%Y-%m-%d").to_string())
    }
}

pub mod design {
    use std::path::Path;

    pub const EXTENSIONS: &[&str] = &[
        "cdr", "cdrt", "ai", "eps", "epsf", "fig", "kra", "ora", "sketch", "xd", "xmind", "pdn", "pip", "pix", "procreate",
    ];
    pub fn is_design_ext(ext: &str) -> bool {
        EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext))
    }
    pub fn sniff(_ext: &str, _head: &[u8]) -> bool { false }
    pub fn preview(_path: &Path) -> Option<image::RgbaImage> { None }
}

pub mod dialogs {
    use std::path::{Path, PathBuf};

    pub enum Pick<'a> {
        Folder,
        File { filters: &'a [(&'a str, &'a str)] },
        Save { filters: &'a [(&'a str, &'a str)], default_name: &'a str },
    }

    /// The desktop's own chooser: zenity (GTK) or, on KDE, kdialog. Issue 2: as a stub every "Choose a folder" (Ferry's folder
    /// for received files among them) did nothing on Linux. None when cancelled or when neither program is there.
    pub fn pick(_owner: isize, title: &str, kind: Pick<'_>) -> Option<PathBuf> {
        let out = if crate::on_path("zenity") {
            let mut c = std::process::Command::new("zenity");
            c.args(["--file-selection", &format!("--title={title}")]);
            match &kind {
                Pick::Folder => {
                    c.arg("--directory");
                }
                Pick::File { filters } => {
                    c.args(zenity_filters(filters));
                }
                Pick::Save { filters, default_name } => {
                    c.args(["--save", "--confirm-overwrite", &format!("--filename={default_name}")]).args(zenity_filters(filters));
                }
            }
            c.output().ok()?
        } else if crate::on_path("kdialog") {
            let mut c = std::process::Command::new("kdialog");
            c.args(["--title", title]);
            match &kind {
                Pick::Folder => c.args(["--getexistingdirectory", "."]),
                Pick::File { .. } => c.args(["--getopenfilename", "."]),
                Pick::Save { default_name, .. } => c.args(["--getsavefilename", default_name]),
            };
            c.output().ok()?
        } else {
            log::warn!("pick: neither zenity nor kdialog is installed");
            return None;
        };
        let path = String::from_utf8_lossy(&out.stdout).trim_end_matches(['\r', '\n']).to_string();
        (out.status.success() && !path.is_empty()).then(|| PathBuf::from(path))
    }
    /// Windows' filters ("Pictures", "*.png;*.jpg") as zenity's ("--file-filter=Pictures | *.png *.jpg").
    fn zenity_filters(filters: &[(&str, &str)]) -> Vec<String> {
        filters.iter().map(|(name, pattern)| format!("--file-filter={name} | {}", pattern.replace(';', " "))).collect()
    }
    #[cfg(test)]
    #[test]
    fn filters_are_written_the_zenity_way() {
        assert_eq!(zenity_filters(&[("Pictures", "*.png;*.jpg")]), vec!["--file-filter=Pictures | *.png *.jpg".to_string()]);
    }
    pub fn starts_with_windows() -> bool { false }
    pub fn starts_with_windows_as(_name: &str) -> bool { false }
    pub fn set_start_with_windows(_exe: &Path, _on: bool) -> anyhow::Result<()> { Ok(()) }
    pub fn set_sign_in_task(_exe: &Path, _on: bool) -> std::io::Result<()> { Ok(()) }
    pub fn set_start_with_windows_as(_name: &str, _exe: &Path, _args: &[&str], _on: bool) -> anyhow::Result<()> { Ok(()) }
}

pub mod diskusage {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Metric { Logical, OnDisk }

    #[derive(Default)]
    pub struct Progress {
        pub entries: AtomicU64,
        pub bytes: AtomicU64,
    }

    pub struct DiskTree {
        root: PathBuf,
    }

    impl DiskTree {
        pub fn build(root: &Path, _cancel: &AtomicBool, _progress: &Progress) -> DiskTree {
            DiskTree { root: root.to_path_buf() }
        }
        pub fn root_path(&self) -> &Path { &self.root }
        pub fn len(&self) -> usize { 0 }
        pub fn is_empty(&self) -> bool { true }
        pub fn cancelled(&self) -> bool { false }
        pub fn skipped(&self) -> u32 { 0 }
        pub fn memory(&self) -> usize { 0 }
        pub fn name(&self, _i: u32) -> &str { "" }
        pub fn is_dir(&self, _i: u32) -> bool { false }
        pub fn parent(&self, _i: u32) -> Option<u32> { None }
        pub fn size(&self, _i: u32) -> u64 { 0 }
        pub fn allocated(&self, _i: u32) -> u64 { 0 }
        pub fn weight(&self, _i: u32, _m: Metric) -> u64 { 0 }
        pub fn files(&self, _i: u32) -> u32 { 0 }
        pub fn children(&self, _i: u32) -> std::ops::Range<u32> { 0..0 }
        pub fn sorted_children(&self, _i: u32, _m: Metric) -> Vec<u32> { Vec::new() }
        pub fn path(&self, _i: u32) -> PathBuf { self.root.clone() }
        pub fn find(&self, _path: &Path) -> Option<u32> { None }
    }

    pub struct DiskScan {
        root: PathBuf,
        done: std::sync::atomic::AtomicBool,
    }

    impl DiskScan {
        pub fn start(root: PathBuf) -> DiskScan {
            DiskScan { root, done: std::sync::atomic::AtomicBool::new(false) }
        }
        pub fn start_with(root: PathBuf, _fast: impl FnOnce(&Path, &std::sync::atomic::AtomicBool, &Progress) -> Option<DiskTree> + Send + 'static) -> DiskScan {
            Self::start(root)
        }
        pub fn progress(&self) -> (u64, u64) { (0, 0) }
        pub fn take(&self) -> Option<DiskTree> {
            if !self.done.swap(true, std::sync::atomic::Ordering::Relaxed) {
                Some(DiskTree { root: self.root.clone() })
            } else {
                None
            }
        }
        pub fn cancel(&self) {}
    }
}

pub mod docs {
    use std::path::Path;

    pub mod binary {}

    pub enum Doc {
        Markdown(String),
        Html(String),
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Kind { Docx, Xlsx, Pptx, Odf, Rtf, Html, Sqlite, Minidump, Prefetch }

    pub type Tr<'a> = &'a dyn Fn(&'static str) -> String;

    pub fn kind_of(_ext: &str, _head: &[u8]) -> Option<Kind> { None }
    pub fn read(_path: &Path, _kind: Kind, _tr: Tr) -> anyhow::Result<Doc> {
        anyhow::bail!("document preview not implemented on Linux yet")
    }
}

pub mod drives {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    static HIDDEN_MASK: AtomicU32 = AtomicU32::new(0);

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum DriveKind { Fixed, Removable, Network, Optical, RamDisk, Unknown }

    #[derive(Debug, Clone)]
    pub struct Drive {
        pub root: PathBuf,
        pub letter: char,
        pub label: String,
        pub kind: DriveKind,
        pub total: u64,
        pub free: u64,
        pub fs: String,
        pub external: bool,
        /// Listed but not mounted (an unmounted partition, a card reader with no card), as on Windows.
        pub no_media: bool,
    }

    impl Drive {
        pub fn display_name(&self) -> String {
            if self.label.is_empty() {
                self.root.display().to_string()
            } else {
                self.label.clone()
            }
        }
        pub fn used_fraction(&self) -> f32 {
            if self.total == 0 { return 0.0; }
            (self.total.saturating_sub(self.free) as f64 / self.total as f64) as f32
        }
    }

    pub fn letter_bit(letter: char) -> Option<u32> {
        let up = letter.to_ascii_uppercase();
        if up.is_ascii_uppercase() { Some(1u32 << (up as u32 - 'A' as u32)) } else { None }
    }
    pub fn mask_of_letters<S: AsRef<str>>(letters: &[S]) -> u32 {
        letters.iter().filter_map(|s| s.as_ref().chars().next().and_then(letter_bit)).fold(0, |a, b| a | b)
    }
    pub fn letters_of_mask(mask: u32) -> Vec<char> {
        (0..26).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i) as char).collect()
    }
    pub fn set_hidden(mask: u32) { HIDDEN_MASK.store(mask, Ordering::Relaxed); }
    pub fn hidden() -> u32 { HIDDEN_MASK.load(Ordering::Relaxed) }
    pub fn policy_hidden() -> u32 { 0 }
    pub fn visible_drives() -> Vec<Drive> {
        let hidden = hidden();
        list_drives().into_iter().filter(|d| letter_bit(d.letter).is_none_or(|b| hidden & b == 0)).collect()
    }
    pub fn letter_present(letter: char) -> bool { list_drives().iter().any(|d| d.letter.eq_ignore_ascii_case(&letter)) }

    /// The mounted and mountable volumes (crate::devices: sysfs, udev and mountinfo).
    pub fn list_drives() -> Vec<Drive> { crate::devices::drives().into_iter().map(|(d, _)| d).collect() }

    pub fn share_label(_share: &str) -> Option<String> { None }
    pub fn mapped_label(_share: &str) -> Option<String> { None }
    pub fn set_mapped_label(_share: &str, _label: &str) -> std::io::Result<()> { Ok(()) }
    pub fn share_of(_letter: char) -> Option<String> { None }
    pub fn mapped_drives() -> Vec<(char, String)> { Vec::new() }
    fn volume_of(p: &Path) -> Option<crate::devices::Volume> {
        // the volume whose mount point is the longest prefix of the path
        crate::devices::scan().into_iter().filter(|v| v.mount.as_ref().is_some_and(|m| p.starts_with(m))).max_by_key(|v| v.mount.as_ref().map_or(0, |m| m.as_os_str().len()))
    }
    pub fn is_network_path(p: &Path) -> bool { volume_of(p).is_some_and(|v| v.network) }
    pub fn external_bus(letter: char) -> bool { list_drives().iter().any(|d| d.letter.eq_ignore_ascii_case(&letter) && d.external) }
    pub fn is_removable(path: &Path) -> bool { volume_of(path).is_some_and(|v| v.removable) }
    pub fn slow_to_read(path: &Path) -> bool { volume_of(path).is_some_and(|v| v.network || v.rotational) }
    pub fn drive_mask() -> u32 { crate::devices::mask() }
    pub fn seek_penalty(path: &Path) -> Option<bool> { volume_of(path).filter(|v| !v.network).map(|v| v.rotational) }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Bus { Nvme, Sata, Usb, Sd, Raid, Spaces, Scsi, Virtual, Other(u32) }

    #[derive(Debug, Clone, Default)]
    pub struct DiskInfo {
        pub bus: Option<Bus>,
        pub model: Option<String>,
        pub seek_penalty: Option<bool>,
        pub removable: bool,
        pub host_memory_buffer_kib: Option<(u32, u32)>,
    }

    impl DiskInfo {
        pub fn dramless(&self) -> Option<bool> { None }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
    pub enum DiskKind { Hdd, SataSsd, NvmeSsd, DramlessSsd, UsbStick, Network, Unknown }

    impl DiskKind {
        pub const CHOICES: [DiskKind; 6] = [
            DiskKind::Hdd, DiskKind::SataSsd, DiskKind::NvmeSsd, DiskKind::DramlessSsd, DiskKind::UsbStick, DiskKind::Network,
        ];
    }

    pub fn disk_info(path: &Path) -> DiskInfo {
        let Some(v) = volume_of(path) else { return DiskInfo::default() };
        let bus = if v.network { None } else if v.usb { Some(Bus::Usb) } else if v.disk.starts_with("nvme") { Some(Bus::Nvme) } else if v.disk.starts_with("mmcblk") { Some(Bus::Sd) } else if v.disk.starts_with("sd") { Some(Bus::Sata) } else { Some(Bus::Other(0)) };
        DiskInfo { bus, model: (!v.model.is_empty()).then(|| v.model.clone()), seek_penalty: (!v.network).then_some(v.rotational), removable: v.removable, host_memory_buffer_kib: None }
    }
    pub fn disk_kind(path: &Path) -> DiskKind {
        if volume_of(path).is_some_and(|v| v.network) { return DiskKind::Network; }
        kind_from(&disk_info(path))
    }
    pub fn kind_from(i: &DiskInfo) -> DiskKind {
        match (i.bus, i.seek_penalty) {
            (Some(Bus::Usb | Bus::Sd), Some(false)) if i.removable => DiskKind::UsbStick,
            (_, Some(true)) => DiskKind::Hdd,
            (Some(Bus::Nvme), _) => DiskKind::NvmeSsd,
            (Some(_), Some(false)) => DiskKind::SataSsd,
            _ => DiskKind::Unknown,
        }
    }
}

pub mod editors {
    use std::path::{Path, PathBuf};

    #[derive(Debug, Clone)]
    pub struct Editor {
        pub name: &'static str,
        pub exe: PathBuf,
    }

    pub fn peek() -> (Vec<Editor>, bool) { (Vec::new(), true) }
    pub fn refresh() -> bool { false }
    pub fn installed() -> Vec<Editor> { Vec::new() }
    pub fn name_of(list: &[Editor], exe: &Path) -> Option<&'static str> {
        list.iter().find(|e| e.exe == exe).map(|e| e.name)
    }
    pub fn registered_program(_name: &str, _exe: &str) -> Option<PathBuf> { None }
}

pub mod elf {
    use std::path::Path;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Kind { Unknown, Relocatable, Executable, Shared, Core }

    #[derive(Debug, Clone)]
    pub struct ElfInfo {
        pub bits: u8,
        pub little_endian: bool,
        pub machine: String,
        pub kind: Kind,
        pub os: Option<&'static str>,
        pub interpreter: Option<String>,
        pub soname: Option<String>,
        pub needed: Vec<String>,
    }

    pub fn is_elf(_path: &Path) -> bool { false }
    pub fn info(_path: &Path) -> Option<ElfInfo> { None }
    pub fn parse(_b: &[u8]) -> Option<ElfInfo> { None }
}

pub mod encoding {
    pub fn legacy_ansi_codepage() -> u32 { 65001 }
    pub fn decode_text(raw: &[u8]) -> String { String::from_utf8_lossy(raw).into_owned() }
    pub fn user_locale_is_turkish() -> bool {
        ["LC_ALL", "LC_COLLATE", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|v| !v.is_empty())
            .is_some_and(|v| v.to_ascii_lowercase().starts_with("tr"))
    }
}

pub mod fastcopy {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::SystemTime;
    use crate::drives::DiskKind;
    use crate::fileops::{Tracker, Transfer};

    pub static DROP_WSL_ZONE: AtomicBool = AtomicBool::new(false);
    pub const NOT_VERIFIED: &str = "Unverified files";
    pub const VERIFYING: &str = "Verifying…";

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Verify { Off, Quick, Full }

    #[derive(Debug, Clone)]
    pub struct Conflict {
        pub src: PathBuf,
        pub dst: PathBuf,
        pub src_dir: bool,
        pub dst_dir: bool,
        pub src_size: u64,
        pub dst_size: u64,
        pub src_time: Option<SystemTime>,
        pub dst_time: Option<SystemTime>,
    }

    impl Conflict {
        pub fn mismatched(&self) -> bool { self.src_dir != self.dst_dir }
    }

    /// As on Windows: `As` is "keep both" under a name the user typed.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Resolve { Replace, Skip, KeepBoth, As(String) }

    #[derive(Debug, Clone, Default)]
    pub struct Outcome {
        pub undo: Vec<(PathBuf, PathBuf)>,
        pub failed: Vec<(PathBuf, PathBuf)>,
        pub whole: Vec<PathBuf>,
    }

    #[derive(Debug, Clone)]
    pub struct Interrupted {
        pub journal: PathBuf,
        pub kind: Transfer,
        pub verify: Verify,
        pub sources: Vec<PathBuf>,
        pub dest: PathBuf,
        pub files: usize,
        pub done: usize,
    }

    pub fn on_wsl(_p: &Path) -> bool { false }
    pub fn set_journal_dir(_dir: PathBuf) {}
    pub fn interrupted() -> Vec<Interrupted> { Vec::new() }
    pub fn discard(_journal: &Path) {}
    pub fn resume(_journal: &Path, _tracker: Arc<Tracker>) -> anyhow::Result<bool> { Ok(false) }
    pub fn set_disk_overrides(_list: Vec<(String, DiskKind)>) {}
    pub fn kind_for(_p: &Path) -> DiskKind { DiskKind::Unknown }
    pub fn threads_for_kind(_kind: DiskKind, _cores: usize) -> usize { 1 }
    pub fn copy(sources: &[PathBuf], dest_dir: &Path, tracker: &Tracker, _threads: usize) -> Outcome {
        let before = tracker.results.lock().unwrap().len();
        let ok = crate::ops::transfer(Transfer::Copy, sources, dest_dir, tracker).is_ok();
        let undo = tracker.results.lock().unwrap()[before..].to_vec();
        let failed = if ok { Vec::new() } else { tracker.failures.lock().unwrap().iter().filter_map(|(_, p)| p.clone().map(|p| (p, dest_dir.to_path_buf()))).collect() };
        Outcome { undo, failed, whole: Vec::new() }
    }
    pub fn transfer(kind: Transfer, sources: &[PathBuf], dest_dir: &Path, tracker: Arc<Tracker>) -> anyhow::Result<bool> {
        crate::ops::transfer(kind, sources, dest_dir, &tracker)
    }
}

pub mod fastdelete {
    use std::path::PathBuf;
    use std::sync::Arc;
    use crate::fileops::Tracker;

    pub fn delete_permanent(paths: &[PathBuf], tracker: Arc<Tracker>, _threads: usize) -> anyhow::Result<bool> {
        crate::ops::delete_permanent(paths, &tracker)
    }
    pub fn delete_without_shell(paths: &[PathBuf], tracker: Arc<Tracker>, _threads: usize) -> anyhow::Result<bool> {
        crate::ops::delete_permanent(paths, &tracker)
    }
    pub fn remove_verified(_files: &[PathBuf], _dirs: &[PathBuf]) -> bool { false }
    pub fn threads_for(_paths: &[PathBuf]) -> usize { 1 }
}

pub mod fastrecycle {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use crate::fileops::Tracker;

    pub fn info_bytes(_size: u64, _deleted: u64, _original: &str) -> Vec<u8> { Vec::new() }
    pub fn bin_names(_item: &Path, _six: &str) -> (String, String) { (String::new(), String::new()) }
    pub fn recycle(paths: &[PathBuf], _tracker: &Arc<Tracker>) -> Vec<PathBuf> { paths.to_vec() }
    pub fn bin_refuses_any(_paths: &[PathBuf]) -> bool { false }
}

pub mod fileactions {
    use std::path::{Path, PathBuf};

    pub fn is_image(p: &Path) -> bool {
        p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "bmp" | "webp" | "gif")
        })
    }
    pub fn is_font(p: &Path) -> bool {
        p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc" | "woff" | "woff2")
        })
    }
    pub fn is_runnable(_p: &Path) -> bool { false }
    pub fn is_msi(_p: &Path) -> bool { false }
    pub fn is_disk_image(p: &Path) -> bool {
        p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("iso"))
    }
    pub fn has_verb(_p: &Path, _verb: &str) -> bool { false }
    pub fn has_drop_handler(_p: &Path) -> bool { false }
    pub fn set_wallpaper(_path: &Path) -> anyhow::Result<()> { anyhow::bail!("not implemented on Linux yet") }
    pub fn install_font_for_user(_path: &Path) -> anyhow::Result<PathBuf> { anyhow::bail!("not implemented on Linux yet") }
}

pub mod fileinfo {
    use std::path::Path;

    pub const ARCHIVE: u32 = 0x20;
    pub const NOT_INDEXED: u32 = 0x2000;
    pub const COMPRESSED: u32 = 0x800;
    pub const ENCRYPTED: u32 = 0x4000;

    #[derive(Debug, Clone, Default)]
    pub struct Info {
        pub is_dir: bool,
        pub size: u64,
        pub size_on_disk: Option<u64>,
        pub created_ms: i64,
        pub modified_ms: i64,
        pub accessed_ms: i64,
        pub attrs: u32,
        pub opens_with: Option<String>,
        pub type_name: Option<String>,
    }

    pub fn info(path: &Path) -> std::io::Result<Info> {
        let meta = std::fs::symlink_metadata(path)?;
        Ok(Info {
            is_dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            ..Default::default()
        })
    }
    pub fn size_on_disk(_path: &Path) -> Option<u64> { None }
    pub fn opens_with(_path: &Path) -> Option<String> { None }
    pub fn type_name(_path: &Path) -> Option<String> { None }
    pub fn zone_blocked(_path: &Path) -> bool { false }
    pub fn streams(_path: &Path) -> Vec<(String, u64)> { Vec::new() }
    pub fn mark_downloaded(_path: &Path, _from: &str) -> std::io::Result<()> { Ok(()) }
    pub fn unblock(_path: &Path) -> std::io::Result<()> { Ok(()) }
    pub fn set_flags(_path: &Path, _readonly: Option<bool>, _hidden: Option<bool>) -> std::io::Result<()> { Ok(()) }
    pub fn set_attrs(_path: &Path, _set: u32, _clear: u32) -> std::io::Result<()> { Ok(()) }
    pub fn set_attrs_tree(_dir: &Path, _set: u32, _clear: u32, _cancel: &dyn Fn() -> bool) -> std::io::Result<usize> { Ok(0) }
    pub fn set_compressed(_path: &Path, _on: bool) -> std::io::Result<()> { Ok(()) }
    pub fn set_encrypted(_path: &Path, _on: bool) -> std::io::Result<()> { Ok(()) }
    pub fn volume_caps(_path: &Path) -> (bool, bool) { (false, false) }
    pub fn share_of(_dir: &Path) -> Option<String> { None }
}

pub mod fileops {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Transfer { Copy, Move }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Held { Delete, Move }

    #[derive(Debug)]
    pub struct InUse;
    impl std::fmt::Display for InUse {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("file is in use")
        }
    }
    impl std::error::Error for InUse {}

    #[derive(Default)]
    pub struct ByteProgress {
        done: AtomicU64,
        total: AtomicU64,
    }

    impl ByteProgress {
        pub fn set(&self, done: u64, total: u64) {
            self.done.store(done, Ordering::Relaxed);
            self.total.store(total, Ordering::Relaxed);
        }
        pub fn get(&self) -> (u64, u64) {
            (self.done.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed))
        }
    }

    pub struct Tracker {
        pub bytes: Arc<ByteProgress>,
        pub on_progress: Box<dyn Fn(u32, u32, Option<String>) + Send + Sync>,
        pub cancel: Arc<AtomicBool>,
        pub results: Mutex<Vec<(PathBuf, PathBuf)>>,
        pub paused: Arc<AtomicBool>,
        pub limit: AtomicU64,
        pub verify: AtomicU8,
        pub ask: Option<Box<dyn Fn(&[crate::fastcopy::Conflict]) -> Option<Vec<crate::fastcopy::Resolve>> + Send + Sync>>,
        pub failures: Mutex<Vec<(i32, Option<PathBuf>)>>,
        pub in_use: Option<Box<dyn Fn(&[PathBuf], Held) -> bool + Send + Sync>>,
        pub retitle: Option<Box<dyn Fn(String) + Send + Sync>>,
    }

    impl Tracker {
        pub fn set_verify(&self, v: crate::fastcopy::Verify) {
            let n = match v {
                crate::fastcopy::Verify::Off => 0,
                crate::fastcopy::Verify::Quick => 1,
                crate::fastcopy::Verify::Full => 2,
            };
            self.verify.store(n, Ordering::Relaxed);
        }
        pub fn verify_mode(&self) -> crate::fastcopy::Verify {
            match self.verify.load(Ordering::Relaxed) {
                1 => crate::fastcopy::Verify::Quick,
                2 => crate::fastcopy::Verify::Full,
                _ => crate::fastcopy::Verify::Off,
            }
        }
        pub fn new(on_progress: Box<dyn Fn(u32, u32, Option<String>) + Send + Sync>, cancel: Arc<AtomicBool>) -> Self {
            Self {
                bytes: Arc::new(ByteProgress::default()),
                on_progress,
                cancel,
                results: Mutex::new(Vec::new()),
                paused: Arc::new(AtomicBool::new(false)),
                limit: AtomicU64::new(0),
                verify: AtomicU8::new(0),
                ask: None,
                failures: Mutex::new(Vec::new()),
                in_use: None,
                retitle: None,
            }
        }
    }

    pub fn set_dialog_owner(_hwnd: isize) {}
    pub fn shell_copy(_sources: &[PathBuf], _dest_dir: &Path, _flags: u32) -> anyhow::Result<()> {
        anyhow::bail!("not implemented on Linux yet")
    }
    fn quiet() -> Tracker { Tracker::new(Box::new(|_, _, _| {}), Arc::new(AtomicBool::new(false))) }
    pub fn transfer(kind: Transfer, sources: &[PathBuf], dest_dir: &Path) -> anyhow::Result<bool> {
        crate::ops::transfer(kind, sources, dest_dir, &quiet())
    }
    pub fn transfer_tracked(kind: Transfer, sources: &[PathBuf], dest_dir: &Path, tracker: Arc<Tracker>) -> anyhow::Result<bool> {
        crate::ops::transfer(kind, sources, dest_dir, &tracker)
    }
    pub fn delete(paths: &[PathBuf], permanent: bool) -> anyhow::Result<bool> {
        crate::ops::delete_tracked(paths, permanent, &quiet())
    }
    pub fn delete_tracked(paths: &[PathBuf], permanent: bool, tracker: Arc<Tracker>) -> anyhow::Result<bool> {
        crate::ops::delete_tracked(paths, permanent, &tracker)
    }
    /// (Windows only: there a name such as `nul` is a device's; here it is a file like any other)
    pub fn device_named(_p: &Path) -> bool { false }
    pub fn rename(_path: &Path, _new_name: &str) -> anyhow::Result<bool> {
        anyhow::bail!("not implemented on Linux yet")
    }
    pub fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let src = CString::new(from.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "source path contains NUL byte"))?;
        let dst = CString::new(to.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "destination path contains NUL byte"))?;
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                src.as_ptr(),
                libc::AT_FDCWD,
                dst.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    pub fn unique_name(dir: &Path, stem: &str, ext: &str) -> PathBuf {
        let base = if ext.is_empty() { stem.to_string() } else { format!("{stem}.{ext}") };
        let first = dir.join(&base);
        if !first.exists() { return first; }
        for n in 2..=9999 {
            let name = if ext.is_empty() { format!("{stem} ({n})") } else { format!("{stem} ({n}).{ext}") };
            let p = dir.join(name);
            if !p.exists() { return p; }
        }
        first
    }
    pub fn new_folder(dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
        let p = unique_name(dir, name, "");
        std::fs::create_dir(&p)?;
        Ok(p)
    }
    pub fn new_folder_in_shell(_parsing: &str, _name: &str) -> anyhow::Result<bool> {
        anyhow::bail!("shell folders are not implemented on Linux yet")
    }
    pub fn new_text_file(dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
        let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
        let p = unique_name(dir, stem, ext);
        std::fs::write(&p, b"")?;
        Ok(p)
    }
}

pub mod foldersize {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, OnceLock};

    pub use crate::hash::Cancelled;
    pub const PERSIST_LIMIT: usize = 20_000;

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct FolderSize {
        pub bytes: u64,
        pub files: u64,
        pub dirs: u64,
        pub allocated: Option<u64>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SizeState {
        Partial(u64),
        Provisional(FolderSize),
        Done(FolderSize),
    }

    pub struct SizeBatch {
        count: usize,
    }

    impl SizeBatch {
        pub fn start(dirs: Vec<PathBuf>) -> Arc<Self> { Arc::new(Self { count: dirs.len() }) }
        pub fn len(&self) -> usize { self.count }
        pub fn is_empty(&self) -> bool { self.count == 0 }
        pub fn state(&self, _i: usize) -> SizeState { SizeState::Done(FolderSize::default()) }
        pub fn totals(&self, _i: usize) -> FolderSize { FolderSize::default() }
        pub fn finished(&self) -> bool { true }
        pub fn cancel(&self) {}
    }

    pub fn folder_size(
        _dir: &Path,
        _cancel: &dyn Fn() -> bool,
        _on_progress: &mut dyn FnMut(&FolderSize),
    ) -> anyhow::Result<FolderSize> {
        Ok(FolderSize::default())
    }

    pub struct FolderSizeCache;

    impl FolderSizeCache {
        pub fn new(_capacity: usize) -> Self { Self }
        pub fn get(&self, _dir: &Path) -> Option<FolderSize> { None }
        pub fn provisional(&self, _dir: &Path) -> Option<FolderSize> { None }
        pub fn insert(&self, _dir: &Path, _size: FolderSize) {}
        pub fn invalidate(&self, _dir: &Path) {}
        pub fn invalidate_up(&self, _dir: &Path) {}
        pub fn clear(&self) {}
        pub fn get_or_compute(
            &self,
            _dir: &Path,
            _cancel: &dyn Fn() -> bool,
            _on_progress: &mut dyn FnMut(&FolderSize),
        ) -> anyhow::Result<FolderSize> {
            Ok(FolderSize::default())
        }
        pub fn save_to(&self, _path: &Path, _limit: usize) -> std::io::Result<()> { Ok(()) }
        pub fn load_from(&self, _path: &Path) -> usize { 0 }
        pub fn persist(&'static self, _path: PathBuf) {}
    }

    pub fn shared_cache() -> &'static FolderSizeCache {
        static CACHE: OnceLock<FolderSizeCache> = OnceLock::new();
        CACHE.get_or_init(|| FolderSizeCache)
    }
}

pub mod git {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use anyhow::Result;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum FileState { Modified, Added, Deleted, Renamed, Untracked, Ignored, Conflicted }

    impl FileState {
        pub fn label(self) -> &'static str {
            match self {
                Self::Modified => "M",
                Self::Added => "A",
                Self::Deleted => "D",
                Self::Renamed => "R",
                Self::Untracked => "?",
                Self::Ignored => "!",
                Self::Conflicted => "U",
            }
        }
    }

    #[derive(Debug, Clone, Default)]
    pub struct GitStatus {
        pub root: PathBuf,
        pub branch: String,
        pub ahead: u32,
        pub behind: u32,
        pub files: HashMap<PathBuf, FileState>,
        pub dirs: HashMap<PathBuf, FileState>,
    }

    impl GitStatus {
        pub fn reindex(&mut self) {}
        pub fn is_clean(&self) -> bool { self.files.is_empty() }
    }

    #[derive(Debug, Clone)]
    pub struct Branch {
        pub name: String,
        pub is_remote: bool,
        pub is_head: bool,
        pub upstream: Option<String>,
        pub ahead: u32,
        pub behind: u32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CheckoutMode { Normal, Stash, Discard }

    #[derive(Debug, Clone)]
    pub struct Commit {
        pub sha: String,
        pub message: String,
        pub author: String,
        pub time_ms: i64,
    }

    pub fn repo_root(_dir: &Path) -> Option<PathBuf> { None }
    pub fn status(_repo_root: &Path) -> Result<GitStatus> { anyhow::bail!("git not wired on Linux yet") }
    pub fn parse_porcelain_v2(root: &Path, _raw: &[u8]) -> GitStatus {
        GitStatus { root: root.to_path_buf(), ..Default::default() }
    }
    pub fn state_for_child(_status: &GitStatus, _dir: &Path, _name: &str) -> Option<FileState> { None }
    pub fn states_in(_status: &GitStatus, _dir: &Path) -> Vec<FileState> { Vec::new() }
    pub fn branches(_root: &Path) -> Result<Vec<Branch>> { Ok(Vec::new()) }
    pub fn checkout(_root: &Path, _branch: &str, _mode: CheckoutMode) -> Result<()> { anyhow::bail!("not implemented") }
    pub fn is_valid_branch_name(name: &str) -> bool { !name.is_empty() && !name.contains(' ') }
    pub fn create_branch(_root: &Path, _name: &str, _from: Option<&str>, _checkout: bool) -> Result<()> { anyhow::bail!("not implemented") }
    pub fn delete_branch(_root: &Path, _name: &str, _force: bool) -> Result<()> { anyhow::bail!("not implemented") }
    pub fn fetch(_root: &Path, _on_progress: &mut dyn FnMut(&str)) -> Result<()> { anyhow::bail!("not implemented") }
    pub fn pull(_root: &Path, _on_progress: &mut dyn FnMut(&str)) -> Result<()> { anyhow::bail!("not implemented") }
    pub fn push(_root: &Path, _on_progress: &mut dyn FnMut(&str)) -> Result<()> { anyhow::bail!("not implemented") }
    pub fn sync(_root: &Path, _on_progress: &mut dyn FnMut(&str)) -> Result<()> { anyhow::bail!("not implemented") }
    pub fn remote_url(_root: &Path) -> Option<String> { None }
    pub fn connect_remote(_root: &Path, _url: &str) -> Result<()> { anyhow::bail!("not implemented") }
    pub fn has_changes(_root: &Path) -> bool { false }
    pub fn commit_all(_root: &Path, _message: &str) -> Result<()> { anyhow::bail!("not implemented") }
    pub fn init(_dir: &Path) -> Result<()> { anyhow::bail!("not implemented") }
    pub fn clone(_url: &str, _dest_parent: &Path, _on_progress: &mut dyn FnMut(&str)) -> Result<PathBuf> { anyhow::bail!("not implemented") }
    pub fn last_commit(_root: &Path, _path: Option<&Path>) -> Option<Commit> { None }
    pub fn last_commits_of_children(_root: &Path, _dir: &Path, _names: &[String], _max_commits: usize) -> HashMap<String, Commit> {
        HashMap::new()
    }
}

pub mod git_program {
    pub fn set(_program: &str) {}
    pub fn peek(_setting: &str) -> (Option<Option<String>>, bool) { (Some(None), true) }
    pub fn refresh(_setting: &str) -> bool { false }
    pub fn forget(_setting: &str) {}
}

pub mod handover {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use crate::single_instance::{InstanceGuard, Role};

    pub struct Limits {
        pub connect: Duration,
        pub stall: Duration,
        pub exit_wait: Duration,
    }

    pub const LIMITS: Limits = Limits {
        connect: Duration::from_secs(2),
        stall: Duration::from_secs(5),
        exit_wait: Duration::from_secs(5),
    };

    pub struct Gate {
        leaving: AtomicBool,
    }

    impl Gate {
        pub const fn new() -> Gate { Gate { leaving: AtomicBool::new(false) } }
        pub fn admit(&self) -> bool { !self.leaving.load(Ordering::Relaxed) }
        pub fn finished(&self) -> bool { false }
        pub fn try_leave(&self) -> bool {
            self.leaving.store(true, Ordering::Relaxed);
            true
        }
        pub fn leave_now(&self) { self.leaving.store(true, Ordering::Relaxed); }
        pub fn is_leaving(&self) -> bool { self.leaving.load(Ordering::Relaxed) }
        pub fn stay(&self) { self.leaving.store(false, Ordering::Relaxed); }
    }

    pub static GATE: Gate = Gate::new();
    /// For the sockets of programs that never leave half-way (DirectLook, the dock's search): always admits.
    pub static OPEN: Gate = Gate::new();

    /// Whether `RUSTYFILES_TRACE_HANDOVER` is on, as on Windows; the steps then go to the log.
    pub fn tracing() -> bool { std::env::var_os("RUSTYFILES_TRACE_HANDOVER").is_some() }
    pub fn trace(step: &str) {
        if tracing() {
            log::info!("handover: {step}");
        }
    }

    // One running rustyfiles per user: a second launch hands its folder to the first through a Unix socket in
    // $XDG_RUNTIME_DIR and ends (the Windows side does this with a named pipe). A line goes over, a line ("ok" or
    // "no") comes back. Issue 2: without it every folder opened from another program was a new process.
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;

    /// The socket each first instance listens on, by app name, from `acquire_in` until `serve_with` takes it.
    static LISTENERS: parking_lot::Mutex<Vec<(String, UnixListener)>> = parking_lot::Mutex::new(Vec::new());

    fn take_listener(app: &str) -> Option<UnixListener> {
        let mut l = LISTENERS.lock();
        let i = l.iter().position(|(a, _)| a == app)?;
        Some(l.remove(i).1)
    }

    /// Binds `app`'s socket for `serve_with` to take, taking over one a crash left behind.
    pub(crate) fn bind(app: &str) {
        if let Some(l) = listen(app) {
            LISTENERS.lock().push((app.to_string(), l));
        }
    }
    fn listen(app: &str) -> Option<UnixListener> {
        let path = socket_path(app);
        let _ = std::fs::remove_file(&path);
        let l = UnixListener::bind(&path).map_err(|e| log::warn!("single instance socket {}: {e}", path.display())).ok()?;
        // only this user may hand folders over (the socket falls back to the shared temp folder without $XDG_RUNTIME_DIR)
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        Some(l)
    }
    #[cfg(test)]
    pub(crate) fn unbind(app: &str) { let _ = std::fs::remove_file(socket_path(app)); }
    /// Sends one line to `app`: None when nobody listens, else whether it answered "ok".
    pub(crate) fn send_line(app: &str, message: &str, limit: Duration) -> Option<bool> {
        send(app, message, &Limits { connect: limit, stall: limit, exit_wait: limit })
    }

    fn socket_path(app: &str) -> PathBuf {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        dir.join(format!("{app}-{}.sock", unsafe { libc::getuid() }))
    }

    pub struct Ack(Option<UnixStream>);
    impl Ack {
        fn answer(&mut self, word: &str) -> bool {
            self.0.take().is_some_and(|mut s| s.write_all(word.as_bytes()).is_ok())
        }
        /// (the return is whether a quit was held back for this request: never here, `Gate::try_leave` holds none back)
        pub fn done(mut self) -> bool { self.answer("ok\n"); false }
        pub fn refuse(mut self) -> bool { trace("first: request refused, the second launch shows it itself"); self.answer("no\n"); false }
    }
    impl Drop for Ack {
        fn drop(&mut self) { let _ = self.answer("ok\n"); }
    }

    pub fn serve(on_message: impl Fn(String, Ack) + Send + Sync + 'static) { serve_with("rustyfiles", &GATE, on_message) }
    pub fn serve_with(app: &str, gate: &'static Gate, on_message: impl Fn(String, Ack) + Send + Sync + 'static) {
        // (a program that took no socket in `acquire_in`, such as the dock's search, makes it here)
        let Some(listener) = take_listener(app).or_else(|| listen(app)) else { return };
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(LIMITS.connect));
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                let msg = line.trim_end_matches(['\r', '\n']).to_string();
                let mut ack = Ack(Some(stream));
                if !gate.admit() {
                    ack.answer("no\n");
                    continue;
                }
                on_message(msg, ack);
            }
        });
    }

    fn send(app: &str, message: &str, lim: &Limits) -> Option<bool> {
        let mut s = UnixStream::connect(socket_path(app)).ok()?;
        let _ = s.set_write_timeout(Some(lim.connect));
        let _ = s.set_read_timeout(Some(lim.stall));
        s.write_all(format!("{}\n", message.replace('\n', " ")).as_bytes()).ok()?;
        let mut reply = String::new();
        BufReader::new(&s).read_line(&mut reply).ok()?;
        Some(reply.trim() == "ok")
    }

    /// Brings the running window forward: Wayland gives no program that right, Hyprland's own command does.
    fn raise_running() {
        if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            let _ = std::process::Command::new("hyprctl").args(["dispatch", "focuswindow", "class:com.rustyfiles.linux"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
        }
    }

    pub fn acquire(message: &str) -> Role { acquire_in("rustyfiles", message, &LIMITS) }
    pub fn send_followup(message: &str) -> bool { send("rustyfiles", message, &LIMITS).unwrap_or(false) }
    pub fn acquire_in(app: &str, message: &str, lim: &Limits) -> Role {
        // A "no" is asked again for a moment: the running one may be between two states (a window closing, one being made). Going on
        // at once made a second rustyfiles with a window of its own, which then lived on in the background (issue 2).
        let mut answer = send(app, message, lim);
        let mut tries = 0;
        while answer == Some(false) && tries < 6 {
            std::thread::sleep(Duration::from_millis(250));
            tries += 1;
            answer = send(app, message, lim);
        }
        match answer {
            Some(true) => {
                trace(&format!("second: handed over (after {tries} retries)"));
                std::thread::sleep(Duration::from_millis(150));
                raise_running();
                return Role::Forwarded;
            }
            // the running one is leaving: this one shows the folder itself (without the socket)
            Some(false) => {
                trace("second: refused, showing it here");
                return Role::Primary(InstanceGuard);
            }
            None => trace("second: nobody answered, this one is the first"),
        }
        // nobody answered: a socket left by a crash is taken over
        bind(app);
        Role::Primary(InstanceGuard)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        static TEST_GATE: Gate = Gate::new();

        #[test]
        fn a_second_launch_is_handed_to_the_first() {
            let app = format!("rf-test-{}", std::process::id());
            let lim = Limits { connect: Duration::from_secs(1), stall: Duration::from_secs(2), exit_wait: Duration::from_secs(1) };
            // nobody there: this one is the first, and holds the socket
            assert!(matches!(acquire_in(&app, "", &lim), Role::Primary(_)));
            let (tx, rx) = std::sync::mpsc::channel();
            serve_with(&app, &TEST_GATE, move |m, ack| {
                let _ = tx.send(m);
                ack.done();
            });
            assert!(matches!(send(&app, "/tmp/some folder", &lim), Some(true)));
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "/tmp/some folder");
            let _ = std::fs::remove_file(socket_path(&app));
        }

        #[test]
        fn a_socket_left_by_a_crash_is_taken_over() {
            let app = format!("rf-test-stale-{}", std::process::id());
            let lim = Limits { connect: Duration::from_secs(1), stall: Duration::from_secs(1), exit_wait: Duration::from_secs(1) };
            // a socket file nobody listens on
            drop(UnixListener::bind(socket_path(&app)).unwrap());
            assert!(matches!(acquire_in(&app, "", &lim), Role::Primary(_)));
            assert!(take_listener(&app).is_some());
            let _ = std::fs::remove_file(socket_path(&app));
        }
    }
}

pub mod hash {
    use std::io::Read;
    use std::path::Path;

    #[derive(Debug, Clone, Default)]
    pub struct Hashes {
        pub md5: String,
        pub sha1: String,
        pub sha256: String,
        pub sha384: String,
        pub sha512: String,
        pub crc32: String,
        pub size: u64,
    }

    #[derive(Debug)]
    pub struct Cancelled;

    impl std::fmt::Display for Cancelled {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Cancelled")
        }
    }
    impl std::error::Error for Cancelled {}

    pub fn compute(
        _path: &Path,
        _on_progress: &mut dyn FnMut(u64, u64),
        _cancel: &dyn Fn() -> bool,
    ) -> anyhow::Result<Hashes> {
        anyhow::bail!("hash not implemented on Linux yet")
    }

    pub fn compute_reader(
        _reader: &mut dyn Read,
        _total: u64,
        _on_progress: &mut dyn FnMut(u64, u64),
        _cancel: &dyn Fn() -> bool,
    ) -> anyhow::Result<Hashes> {
        anyhow::bail!("hash not implemented on Linux yet")
    }
}

pub mod known {
    use std::path::PathBuf;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum KnownFolder { Desktop, Downloads, Documents, Pictures, Music, Videos, Profile }

    impl KnownFolder {
        pub const PINNED_DEFAULTS: [KnownFolder; 6] = [
            KnownFolder::Desktop,
            KnownFolder::Downloads,
            KnownFolder::Documents,
            KnownFolder::Pictures,
            KnownFolder::Music,
            KnownFolder::Videos,
        ];

        pub fn title(self) -> &'static str {
            match self {
                Self::Desktop => "Desktop",
                Self::Downloads => "Downloads",
                Self::Documents => "Documents",
                Self::Pictures => "Pictures",
                Self::Music => "Music",
                Self::Videos => "Videos",
                Self::Profile => "Home",
            }
        }

        pub fn this_pc_name(self) -> &'static str {
            self.title()
        }

        pub fn path(self) -> Option<PathBuf> {
            match self {
                Self::Desktop => dirs::desktop_dir(),
                Self::Downloads => dirs::download_dir(),
                Self::Documents => dirs::document_dir(),
                Self::Pictures => dirs::picture_dir(),
                Self::Music => dirs::audio_dir(),
                Self::Videos => dirs::video_dir(),
                Self::Profile => dirs::home_dir(),
            }
        }
    }

    pub fn known_folders() -> Vec<(KnownFolder, PathBuf)> {
        [
            KnownFolder::Profile,
            KnownFolder::Desktop,
            KnownFolder::Downloads,
            KnownFolder::Documents,
            KnownFolder::Pictures,
            KnownFolder::Music,
            KnownFolder::Videos,
        ]
        .into_iter()
        .filter_map(|k| k.path().filter(|p| p.exists()).map(|p| (k, p)))
        .collect()
    }
}

pub mod listing {
    use std::path::Path;
    use std::time::UNIX_EPOCH;
    use rf_core::{Entry, EntryKind};

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum ListError {
        NotFound,
        AccessDenied,
        InvalidName,
        NotReady,
        NetworkPath,
        ServerSilent,
        Os(u32),
        Cancelled,
    }

    impl std::fmt::Display for ListError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::NotFound => f.write_str("not found"),
                Self::AccessDenied => f.write_str("access denied"),
                Self::InvalidName => f.write_str("invalid name"),
                Self::NotReady => f.write_str("not ready"),
                Self::NetworkPath => f.write_str("network path"),
                Self::ServerSilent => f.write_str("server did not answer"),
                Self::Os(code) => write!(f, "OS error {code}"),
                Self::Cancelled => f.write_str("cancelled"),
            }
        }
    }
    impl std::error::Error for ListError {}

    fn map_err(e: std::io::Error) -> ListError {
        match e.kind() {
            std::io::ErrorKind::NotFound => ListError::NotFound,
            std::io::ErrorKind::PermissionDenied => ListError::AccessDenied,
            _ => ListError::Os(e.raw_os_error().unwrap_or(0) as u32),
        }
    }

    fn entry_from(name: &str, meta: &std::fs::Metadata, link: bool) -> Entry {
        let is_dir = meta.is_dir();
        let kind = if is_dir { EntryKind::Dir } else { EntryKind::File };
        let to_ms = |t: std::io::Result<std::time::SystemTime>| -> i64 {
            t.ok()
                .and_then(|s| s.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64)
        };
        let mut attrs = 0u32;
        if is_dir { attrs |= rf_core::entry::attrs::DIRECTORY; }
        if name.starts_with('.') { attrs |= rf_core::entry::attrs::HIDDEN; }
        if meta.permissions().readonly() { attrs |= rf_core::entry::attrs::READONLY; }
        if link { attrs |= rf_core::entry::attrs::REPARSE_POINT; }
        let mut e = Entry::new(
            name,
            kind,
            if is_dir { 0 } else { meta.len() },
            to_ms(meta.modified()),
            to_ms(meta.created()),
            attrs,
        );
        e.link = link;
        e
    }

    /// Minimal `read_dir` scaffolding so opening a folder works; full POSIX
    /// listing with tests lands in the next PR.
    pub fn list_dir(
        dir: &Path,
        batch_size: usize,
        cancel: &dyn Fn() -> bool,
        on_batch: &mut dyn FnMut(Vec<Entry>),
    ) -> Result<usize, ListError> {
        // a drive in the list that is not mounted yet: opening it mounts it (udisks2)
        if !dir.exists() {
            match crate::devices::mount_for(dir) {
                Ok(Some(at)) if at != dir => return list_dir(&at, batch_size, cancel, on_batch),
                Ok(Some(_)) => {}
                Ok(None) => return Err(ListError::NotFound),
                Err(e) => {
                    log::warn!("mount {}: {e:#}", dir.display());
                    return Err(ListError::NotReady);
                }
            }
        }
        let rd = std::fs::read_dir(dir).map_err(map_err)?;
        let cap = batch_size.max(1).min(4096);
        let mut batch = Vec::with_capacity(cap);
        let mut total = 0usize;
        for item in rd {
            if cancel() {
                return Err(ListError::Cancelled);
            }
            let Ok(de) = item else { continue };
            let name = de.file_name().to_string_lossy().into_owned();
            let link = de.file_type().map_or(false, |ft| ft.is_symlink());
            let Ok(meta) = de.metadata().or_else(|_| std::fs::symlink_metadata(de.path())) else { continue };
            batch.push(entry_from(&name, &meta, link));
            total += 1;
            if batch.len() >= cap {
                on_batch(std::mem::replace(&mut batch, Vec::with_capacity(cap)));
            }
        }
        if !batch.is_empty() {
            on_batch(batch);
        }
        Ok(total)
    }

    pub fn stat_entry(dir: &Path, name: &str) -> Result<Option<Entry>, ListError> {
        let path = dir.join(name);
        let link = std::fs::symlink_metadata(&path).map_or(false, |m| m.file_type().is_symlink());
        match std::fs::metadata(&path).or_else(|_| std::fs::symlink_metadata(&path)) {
            Ok(meta) => Ok(Some(entry_from(name, &meta, link))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(map_err(e)),
        }
    }
}

pub mod look {
    pub mod keys {
        pub const VK_RETURN: u32 = 0x0D;
        pub const VK_ESCAPE: u32 = 0x1B;
        pub const VK_SPACE: u32 = 0x20;
        pub const VK_LEFT: u32 = 0x25;
        pub const VK_UP: u32 = 0x26;
        pub const VK_RIGHT: u32 = 0x27;
        pub const VK_DOWN: u32 = 0x28;
        pub const VK_F5: u32 = 0x74;
        pub const VK_F11: u32 = 0x7A;
        pub const HOLD_CLOSE_MS: u64 = 750;
        pub const GUARD_MS: u64 = 1000;

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum LookKey { Space, Enter, Escape, Up, Down, Left, Right, F5, F11 }
        impl LookKey {
            pub fn from_vk(_vk: u32) -> Option<LookKey> { None }
        }

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum LookAction { Toggle, RunAndClose, Close, Reload, Fullscreen, SelectionMoved }

        #[derive(Default)]
        pub struct KeyGate;
        impl KeyGate {
            pub fn new() -> KeyGate { KeyGate }
            pub fn foreground_changed(&mut self) {}
            pub fn space_held(&self) -> bool { false }
            pub fn pointer_used(&mut self) {}
            pub fn on_key(&mut self, _vk: u32, _down: bool, _modifiers: bool, _now_ms: u64, _target_ok: bool) -> Option<LookAction> {
                None
            }
        }
    }

    pub mod target {
        use std::path::PathBuf;

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum TargetKind { Explorer, Desktop, Dialog, Everything, DirectoryOpus, None }

        pub enum ExplorerPlace {
            Path(PathBuf),
            Shell(String),
            None,
        }

        pub fn classify(_class: &str, _title: &str, _has_shell_view: bool, _has_dui_view: bool) -> TargetKind {
            TargetKind::None
        }
        pub fn foreground_target() -> (TargetKind, isize) { (TargetKind::None, 0) }
        pub fn is_typing(_hwnd: isize) -> bool { false }
        pub fn selected_path(_kind: TargetKind, _hwnd: isize) -> Option<PathBuf> { None }
        pub fn explorer_place(_hwnd: isize) -> Option<crate::explorer_catch::Caught> { None }
        pub fn explorer_place_now(_hwnd: isize) -> ExplorerPlace { ExplorerPlace::None }
    }

    pub mod hook {
        use super::keys::LookAction;
        use super::target::TargetKind;

        pub struct LookEvent {
            pub action: LookAction,
            pub target: TargetKind,
            pub hwnd: isize,
        }

        pub struct HookHandle;
        impl HookHandle {
            pub fn stop(self) {}
        }

        pub fn set_own_windows(_hwnds: Vec<isize>) {}
        pub fn pointer_in_preview() {}
        pub fn start(_on_event: impl Fn(LookEvent) + Send + 'static) -> HookHandle { HookHandle }
    }

    pub mod win {
        pub fn work_area_at_cursor() -> [f32; 4] { [0.0, 0.0, 1920.0, 1080.0] }
        pub fn work_area_of(_hwnd: isize) -> [f32; 4] { [0.0, 0.0, 1920.0, 1080.0] }
        pub fn allow_any_foreground() {}
        pub fn set_topmost(_hwnd: isize, _on: bool) {}
        pub fn set_rect(_hwnd: isize, _rect: [f32; 4], _scale: f32) {}
        pub fn set_show_in_taskbar(_hwnd: isize, _show: bool) {}
        pub fn process_running(_exe: &str) -> bool { false }
        pub fn in_top_strip(_p: (i32, i32), _width: i32, _strip: i32) -> bool { false }
        pub fn pointer_in_top_strip(_hwnd: isize, _strip: i32) -> bool { false }
        pub fn raise_without_focus(_hwnd: isize) {}
    }

    pub mod decode {
        use std::path::Path;
        use crate::thumbs::Bgra;

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum DecodedSource {
            Image,
            WindowsCodec,
            EmbeddedJpeg,
            ShellThumbnail,
            ShellImage,
        }

        pub struct Decoded {
            pub source: DecodedSource,
            pub frames: Vec<(Bgra, u32)>,
            pub orientation: u8,
            pub exif: Vec<(String, String)>,
            pub width: u32,
            pub height: u32,
        }

        pub fn is_raw(_ext: &str) -> bool { false }
        pub fn decode_raw_preview(_path: &Path, _max_side: u32) -> Option<Decoded> { None }
        pub fn dimensions(_path: &Path) -> Option<(u32, u32)> { None }
        pub fn decode_full(_path: &Path, _max_side: u32) -> anyhow::Result<Decoded> {
            anyhow::bail!("image decode not implemented on Linux yet")
        }
        pub fn decode_picture(_path: &Path, _max_side: u32) -> anyhow::Result<Decoded> {
            anyhow::bail!("image decode not implemented on Linux yet")
        }
        pub fn decode_raw_detail(
            _path: &Path,
            _max_side: u32,
            _preview_orientation: u8,
            _preview_size: (u32, u32),
        ) -> anyhow::Result<Decoded> {
            anyhow::bail!("RAW decode not implemented on Linux yet")
        }
        pub fn same_raw_aspect(_a: (u32, u32), _b: (u32, u32)) -> bool { true }
    }

    pub mod pdf {
        use std::path::Path;
        use crate::thumbs::Bgra;

        pub const MAX_WIDTH: u32 = 4096;

        #[derive(Debug, PartialEq, Eq)]
        pub enum PdfError { Password, Unreadable }
        impl std::fmt::Display for PdfError {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("PDF password error")
            }
        }
        impl std::error::Error for PdfError {}

        pub struct Pdf;
        impl Pdf {
            pub fn open(_path: &Path, _password: Option<&str>) -> anyhow::Result<Pdf> {
                anyhow::bail!("PDF preview not implemented on Linux yet")
            }
            pub fn page_count(&self) -> u32 { 0 }
            pub fn page_size(&self, _index: u32) -> anyhow::Result<(f32, f32)> { Ok((0.0, 0.0)) }
            pub fn render(&self, _index: u32, _width: u32) -> anyhow::Result<Bgra> {
                anyhow::bail!("PDF preview not implemented on Linux yet")
            }
        }
    }
}

pub mod memory {
    pub fn trim_working_set() {}
}

pub mod openrules {
    use std::path::Path;
    use std::sync::{Arc, OnceLock};
    use parking_lot::RwLock;
    use rf_core::openrules::OpenRule;

    fn store() -> &'static RwLock<Arc<Vec<OpenRule>>> {
        static RULES: OnceLock<RwLock<Arc<Vec<OpenRule>>>> = OnceLock::new();
        RULES.get_or_init(|| RwLock::new(Arc::new(Vec::new())))
    }

    pub fn set(rules: Vec<OpenRule>) { *store().write() = Arc::new(rules); }
    pub fn set_open_alone(_on: bool) {}
    pub fn rules() -> Arc<Vec<OpenRule>> { store().read().clone() }
    pub fn programs_for(_path: &Path) -> Vec<String> { Vec::new() }
    pub fn open_many(files: Vec<std::path::PathBuf>) {
        for f in files {
            let _ = open(&f);
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Opened { Default, With(String) }

    pub fn default_for(_path: &Path, _rules: &[OpenRule], _is_dir: impl Fn(&Path) -> bool) -> Option<String> { None }
    pub fn open(path: &Path) -> anyhow::Result<Opened> {
        crate::shell::open(path)?;
        Ok(Opened::Default)
    }
    pub fn open_in_order(path: &Path, _key: rf_core::sort::SortKey, _ascending: bool) -> anyhow::Result<Opened> {
        open(path)
    }
    pub fn open_in(_program: &str, _file: &Path) -> anyhow::Result<()> {
        anyhow::bail!("open_in not implemented on Linux yet")
    }
}

pub mod organize {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use rf_core::organize::{FileFact, FileKind, ProtectedPaths, Step};

    pub trait Recycler {
        fn can_recycle(&self, path: &Path) -> bool;
        fn bin_takes(&self, _path: &Path) -> bool { true }
        fn recycle(&self, paths: &[PathBuf]) -> anyhow::Result<Vec<(PathBuf, PathBuf)>>;
    }

    pub const SETTLE_MS: i64 = 10_000;
    pub const AUTO_CAP: usize = 500;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Why { Gone, NotAFile, Hidden, Partial, OutsideRoot, Link, InUse, TooYoung, NoRecycleBin, BinRefuses, Changed }
    impl Why {
        pub fn text(self) -> &'static str { "" }
        pub fn retry_later(self) -> bool { false }
    }

    #[derive(Debug, Clone)]
    pub struct Skip { pub path: PathBuf, pub why: Why }
    #[derive(Debug, Clone)]
    pub struct Failure { pub path: PathBuf, pub message: String }

    #[derive(Debug, Clone, Default)]
    pub struct Record {
        pub token: u64,
        pub moves: Vec<(PathBuf, PathBuf)>,
        pub recycled: Vec<(PathBuf, PathBuf)>,
        pub created_dirs: Vec<PathBuf>,
    }
    impl Record {
        pub fn count(&self) -> usize { self.moves.len() + self.recycled.len() }
    }

    #[derive(Debug, Clone, Default)]
    pub struct Report {
        pub record: Record,
        pub failed: Vec<Failure>,
        pub skipped: Vec<Skip>,
        pub deferred_by_cap: usize,
        pub cancelled: bool,
    }
    impl Report {
        pub fn retry_later(&self) -> Vec<PathBuf> { Vec::new() }
    }

    #[derive(Debug, Clone)]
    pub struct RunOptions { pub automatic: bool, pub cap: usize, pub now_ms: i64 }
    impl RunOptions {
        pub fn manual(now_ms: i64) -> Self { Self { automatic: false, cap: usize::MAX, now_ms } }
        pub fn automatic(now_ms: i64) -> Self { Self { automatic: true, cap: AUTO_CAP, now_ms } }
    }

    pub struct ShellRecycler { pub tracker: Arc<crate::fileops::Tracker> }
    impl Recycler for ShellRecycler {
        fn can_recycle(&self, _path: &Path) -> bool { false }
        fn recycle(&self, _paths: &[PathBuf]) -> anyhow::Result<Vec<(PathBuf, PathBuf)>> {
            anyhow::bail!("not implemented on Linux yet")
        }
    }

    #[derive(Debug, Clone, Copy, Default)]
    pub struct BinSettings { pub disabled: bool, pub max_bytes: Option<u64>, pub drive_bytes: u64 }
    pub fn bin_accepts(_s: BinSettings, _size: u64) -> bool { false }
    pub fn bin_settings(_path: &Path) -> BinSettings { BinSettings::default() }
    pub fn move_no_replace(from: &Path, to: &Path) -> std::io::Result<()> { crate::fileops::rename_no_replace(from, to) }
    pub fn run(_steps: &[Step], _opts: &RunOptions, _recycler: &dyn Recycler, _progress: &dyn Fn(usize, usize, &str), _cancel: &AtomicBool) -> Report {
        Report::default()
    }

    #[derive(Debug, Clone, Default)]
    pub struct UndoReport { pub restored: usize, pub failed: Vec<Failure> }
    pub fn undo_moves(_rec: &Record) -> UndoReport { UndoReport::default() }
    pub fn redo_moves(_rec: &Record) -> UndoReport { UndoReport::default() }
    pub fn scan(_root: &Path, _subfolders: bool, _classify: fn(&str) -> FileKind, _protected: &ProtectedPaths, _cancelled: &dyn Fn() -> bool) -> Vec<FileFact> {
        Vec::new()
    }
    pub fn facts_for_names(_dir: &Path, _names: &[String], _classify: fn(&str) -> FileKind) -> Vec<FileFact> { Vec::new() }
    pub fn facts_for_paths(_paths: &[PathBuf], _classify: fn(&str) -> FileKind) -> Vec<FileFact> { Vec::new() }
    pub fn folder_problem(_root: &Path) -> Option<String> { None }
    pub fn exists(p: &Path) -> bool { p.exists() }
}

pub mod osver {
    pub const SYSTEM_BACKDROP_BUILD: u32 = 22621;
    pub fn build() -> u32 { 0 }
    pub fn system_backdrops() -> bool { false }
    pub fn has_system_backdrops(_build: u32) -> bool { false }
}

pub mod ownfolder {
    use std::path::{Path, PathBuf};

    pub fn is_inside(dir: &Path, root: &Path) -> bool { dir.starts_with(root) }
    pub fn install_root(_exe: &Path) -> Option<PathBuf> { None }
    pub fn neutral(profile: Option<PathBuf>, temp: PathBuf) -> PathBuf { profile.unwrap_or(temp) }
    pub fn must_leave(_exe: &Path, _cwd: &Path) -> bool { false }
    pub fn leave() -> Option<PathBuf> { None }
}

pub mod pane_picture {
    use std::path::Path;
    use crate::thumbs::Bgra;

    pub fn handles(_path: &Path) -> bool { false }
    pub fn decode(_path: &Path, _max_side: u32) -> anyhow::Result<Bgra> {
        anyhow::bail!("not implemented on Linux yet")
    }
}

pub mod pe {
    use std::path::Path;

    #[derive(Debug, Clone, Default)]
    pub struct PeInfo {
        pub arch: &'static str,
        pub version: Option<String>,
        pub product: Option<String>,
        pub company: Option<String>,
        pub description: Option<String>,
        pub product_version: Option<String>,
        pub copyright: Option<String>,
        pub original_filename: Option<String>,
        pub language: Option<String>,
        pub trademarks: Option<String>,
        pub internal_name: Option<String>,
    }

    pub fn info(_path: &Path) -> Option<PeInfo> { None }
}

pub mod portable {
    use std::path::{Path, PathBuf};

    pub fn data_dir_for(_exe: &Path, _is_file: &dyn Fn(&Path) -> bool) -> Option<PathBuf> { None }
    pub fn data_dir() -> Option<PathBuf> { None }
    pub fn launcher() -> Option<PathBuf> { None }
    pub fn mark_window(_hwnd: isize, _app_id: &str) {}
}

pub mod psd_thumb {
    use std::path::Path;
    use crate::thumbs::Bgra;

    pub fn handles(_path: &Path) -> bool { false }
    pub fn thumbnail(_path: &Path, _size: u32) -> Option<Bgra> { None }
}

pub mod recycle {
    use std::path::{Path, PathBuf};

    #[derive(Debug, Clone)]
    pub struct RecycleItem {
        pub name: String,
        pub original_location: String,
        pub deleted_ms: i64,
        pub size: u64,
        pub parsing_path: String,
        pub is_dir: bool,
    }

    #[derive(Debug, Clone, Default)]
    pub struct Restored {
        pub done: usize,
        pub gone: usize,
        pub taken: Vec<(PathBuf, PathBuf)>,
    }

    pub struct ShellBin;
    impl crate::organize::Recycler for ShellBin {
        fn can_recycle(&self, _path: &Path) -> bool { false }
        fn recycle(&self, _paths: &[PathBuf]) -> anyhow::Result<Vec<(PathBuf, PathBuf)>> {
            anyhow::bail!("trash not implemented on Linux yet")
        }
    }
    impl rf_core::recycle_bin::BinBackend for ShellBin {
        fn list_keys(&self) -> anyhow::Result<Vec<String>> { Ok(Vec::new()) }
        fn delete_keys(&self, _keys: &[String]) -> anyhow::Result<()> { Ok(()) }
    }

    pub fn attribute_survey() -> anyhow::Result<(usize, usize, usize, usize, usize)> { Ok((0, 0, 0, 0, 0)) }
    pub fn list_keys_only() -> anyhow::Result<Vec<String>> { Ok(Vec::new()) }
    pub fn list() -> anyhow::Result<Vec<RecycleItem>> { Ok(Vec::new()) }
    pub fn restore(_items: &[RecycleItem]) -> anyhow::Result<()> { Ok(()) }

    /// Puts back what a delete moved to the trash (the undo of a delete): each pair is (where it
    /// was, where the trash keeps it now). A file whose old place is taken again is left in the
    /// trash and reported in `taken`, never written over. `cancel` stops between two items.
    pub fn restore_moved(pairs: &[(PathBuf, PathBuf)], cancel: &dyn Fn() -> bool) -> Restored {
        let trash = rf_core::freedesktop_trash::Trash::from_env();
        restore_moved_into(trash.as_ref(), pairs, cancel)
    }

    fn restore_moved_into(trash: Option<&rf_core::freedesktop_trash::Trash>, pairs: &[(PathBuf, PathBuf)], cancel: &dyn Fn() -> bool) -> Restored {
        let mut out = Restored::default();
        for (orig, bin) in pairs {
            if cancel() {
                break;
            }
            if std::fs::symlink_metadata(bin).is_err() {
                out.gone += 1;
                continue;
            }
            if std::fs::symlink_metadata(orig).is_ok() {
                out.taken.push((orig.clone(), bin.clone()));
                continue;
            }
            let r = match trash {
                // the trash knows its record file and how to cross a file system
                Some(t) => t
                    .restore(&[rf_core::freedesktop_trash::TrashItem {
                        name: bin.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                        original_path: orig.clone(),
                        deletion_date: String::new(),
                        deleted_ms: 0,
                        size: 0,
                        trashed_path: bin.clone(),
                        is_dir: false,
                    }])
                    .pop()
                    .map(|(_, r)| r)
                    .unwrap_or_else(|| Err(std::io::Error::other("nothing to restore"))),
                None => crate::fileops::rename_no_replace(bin, orig).map(|()| orig.clone()),
            };
            match r {
                Ok(_) => out.done += 1,
                Err(e) => {
                    log::warn!("restore {}: {e}", orig.display());
                    out.taken.push((orig.clone(), bin.clone()));
                }
            }
        }
        out
    }

    pub fn cut(_items: &[RecycleItem]) -> anyhow::Result<()> { Ok(()) }
    pub fn in_bin(_path: &Path) -> bool { false }
    pub fn delete_by_keys(_keys: &[String]) -> anyhow::Result<()> { Ok(()) }
    pub fn empty(_confirm: bool) -> anyhow::Result<()> { Ok(()) }
    pub fn info() -> anyhow::Result<(u64, u64)> { Ok((0, 0)) }
    pub fn drag_out(_owner: isize, _ui_thread: u32, _keys: &[String]) -> anyhow::Result<crate::dnd::DropEffect> {
        Ok(crate::dnd::DropEffect(0))
    }
    pub fn drop_into(_owner: isize, _dir: &Path, _bin_paths: &[PathBuf]) -> anyhow::Result<()> { Ok(()) }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn scratch(name: &str) -> PathBuf {
            let d = std::env::temp_dir().join(format!("rf-linux-recycle-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            d
        }

        #[test]
        fn undoing_a_delete_puts_the_file_back_and_clears_its_trash_record() {
            let d = scratch("undo");
            let trash = rf_core::freedesktop_trash::Trash::new(d.join("Trash"));
            let f = d.join("notes.txt");
            std::fs::write(&f, b"hello").unwrap();
            let dest = trash.trash(std::slice::from_ref(&f)).pop().unwrap().1.unwrap();
            assert!(!f.exists() && dest.exists());
            let r = restore_moved_into(Some(&trash), &[(f.clone(), dest.clone())], &|| false);
            assert_eq!((r.done, r.gone, r.taken.len()), (1, 0, 0));
            assert_eq!(std::fs::read(&f).unwrap(), b"hello");
            assert!(!dest.exists());
            assert!(trash.list().unwrap().is_empty(), "the .trashinfo record goes too");
            let _ = std::fs::remove_dir_all(&d);
        }

        #[test]
        fn a_taken_place_is_reported_and_the_trash_entry_kept() {
            let d = scratch("undo-taken");
            let trash = rf_core::freedesktop_trash::Trash::new(d.join("Trash"));
            let f = d.join("notes.txt");
            std::fs::write(&f, b"old").unwrap();
            let dest = trash.trash(std::slice::from_ref(&f)).pop().unwrap().1.unwrap();
            std::fs::write(&f, b"new").unwrap();
            let r = restore_moved_into(Some(&trash), &[(f.clone(), dest.clone())], &|| false);
            assert_eq!((r.done, r.taken.len()), (0, 1));
            assert_eq!(std::fs::read(&f).unwrap(), b"new", "the file there is not written over");
            assert_eq!(std::fs::read(&dest).unwrap(), b"old");
            let _ = std::fs::remove_dir_all(&d);
        }

        #[test]
        fn a_missing_trash_entry_is_counted_as_gone() {
            let d = scratch("undo-gone");
            let gone = d.join("Trash/files/notes.txt");
            let r = restore_moved_into(None, &[(d.join("notes.txt"), gone)], &|| false);
            assert_eq!((r.done, r.gone, r.taken.len()), (0, 1, 0));
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

pub mod rotate {
    use std::path::Path;

    pub fn can_rotate(_p: &Path) -> bool { false }
    pub fn next_orientation(cur: u16, _clockwise: bool) -> u16 { cur }
    pub fn rotate(_path: &Path, _clockwise: bool) -> anyhow::Result<()> {
        anyhow::bail!("rotate not implemented on Linux yet")
    }
}

pub mod runcmd {
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    use rf_core::addrcmd::CommandLine;

    #[derive(Debug, Clone)]
    pub struct Found {
        pub exe: PathBuf,
        pub args: String,
    }

    #[derive(Debug, Clone)]
    pub enum Started { Yes, Declined, Pending, Failed(String) }

    pub fn is_program_file(_p: &Path) -> bool { false }
    pub fn search_dirs() -> Vec<PathBuf> { Vec::new() }
    pub fn find(_readings: &[CommandLine], _work_dir: &Path) -> Option<Found> { None }
    pub fn find_with(
        _readings: &[CommandLine],
        _work_dir: &Path,
        _dirs: &[PathBuf],
        _exists: &dyn Fn(&Path) -> bool,
    ) -> Option<Found> {
        None
    }
    pub fn start(_found: &Found, _work_dir: &Path) -> Started { Started::Failed("not implemented on Linux yet".into()) }
    pub fn wait_for_start(_rx: &std::sync::mpsc::Receiver<Result<(), (u32, String)>>, _limit: Duration) -> Started {
        Started::Pending
    }
}

pub mod runfind {
    pub use crate::runcmd::{Found, find, is_program_file, search_dirs};
}

pub mod search {
    use std::path::PathBuf;
    use rf_core::Entry;

    #[derive(Debug, Clone)]
    pub struct SearchQuery {
        pub root: PathBuf,
        pub pattern: String,
        pub include_hidden: bool,
        pub max_results: usize,
    }

    #[derive(Debug, Clone)]
    pub struct SearchHit {
        pub path: PathBuf,
        pub entry: Entry,
    }

    #[derive(Debug, Clone, Default)]
    pub struct SearchStats {
        pub dirs_scanned: usize,
        pub entries_scanned: usize,
        pub hits: usize,
        pub skipped_dirs: usize,
        pub truncated: bool,
        pub cancelled: bool,
    }

    pub fn search(
        _query: &SearchQuery,
        _cancel: &dyn Fn() -> bool,
        _on_batch: &mut dyn FnMut(Vec<SearchHit>),
    ) -> anyhow::Result<SearchStats> {
        Ok(SearchStats::default())
    }
}

pub mod shell {
    use std::path::{Path, PathBuf};

    pub fn ensure_com() {}
    pub fn mark_ui_thread() {}
    pub fn suppress_critical_error_dialogs() {}
    pub fn notify_updated(_dir: &Path) {}
    pub fn note_recent(_path: &Path) {}
    pub fn records_recent(_path: &Path) -> bool { false }
    pub fn set_terminal(_program: &str, _profile: &str) {}
    pub fn is_windows_terminal(_program: &str) -> bool { false }
    pub fn open(_path: &Path) -> anyhow::Result<()> { anyhow::bail!("open not implemented on Linux yet") }
    pub fn open_with(_path: &Path) -> anyhow::Result<()> { anyhow::bail!("open_with not implemented on Linux yet") }
    pub fn open_with_dialog(_owner: isize, _path: &Path) -> anyhow::Result<()> {
        anyhow::bail!("open_with_dialog not implemented on Linux yet")
    }
    pub fn properties(_path: &Path) -> anyhow::Result<()> { Ok(()) }
    pub fn run_program(_program: &Path, _args: &str, _dir: Option<&Path>) -> anyhow::Result<()> {
        anyhow::bail!("run_program not implemented on Linux yet")
    }
    pub fn open_terminal(_dir: &Path) -> anyhow::Result<()> { anyhow::bail!("open_terminal not implemented on Linux yet") }
    pub fn open_terminal_admin(_dir: &Path) -> anyhow::Result<()> {
        anyhow::bail!("open_terminal_admin not implemented on Linux yet")
    }
    pub fn resolve_shell_path(_s: &str) -> Option<PathBuf> { None }
}

pub mod single_instance {
    use std::time::Duration;

    pub enum Role {
        Primary(InstanceGuard),
        Forwarded,
    }

    pub struct InstanceGuard;
    pub struct Presence;

    pub fn session_id() -> u32 { 0 }
    pub fn instance_name() -> String { "rustyfiles".into() }
    pub fn announce(_what: &str) -> Option<Presence> { Some(Presence) }
    pub fn is_announced(_what: &str) -> bool { false }
    pub fn wait_until_gone(_what: &str) -> bool { true }
    pub fn acquire(_message: &str) -> Role { Role::Primary(InstanceGuard) }
    // The other programs (DirectLook, the dock's search) talk over the same kind of socket as the file manager's own launches
    // (`handover`): one per program and user in $XDG_RUNTIME_DIR, a line over and "ok" back. Issue 2: as stubs, Space in rustyfiles
    // never reached DirectLook, and a second DirectLook started for every file.

    /// The first copy of `app` takes its socket; a later one hands `message` to it and is told to end.
    pub fn acquire_app(app: &str, message: &str) -> Role {
        match crate::handover::send_line(app, message, Duration::from_secs(2)) {
            Some(true) => Role::Forwarded,
            _ => {
                crate::handover::bind(app);
                Role::Primary(InstanceGuard)
            }
        }
    }
    /// Whether a running `app` took the line.
    pub fn send_to(app: &str, message: &str) -> bool { crate::handover::send_line(app, message, Duration::from_secs(2)) == Some(true) }
    pub fn serve(on_message: impl Fn(String) + Send + Sync + 'static) { serve_app(&instance_name(), on_message) }
    /// Every line that comes to `app`'s socket, on a thread of its own; the socket is made here when `acquire_app` did not.
    pub fn serve_app(app: &str, on_message: impl Fn(String) + Send + Sync + 'static) {
        crate::handover::serve_with(app, &crate::handover::OPEN, move |m, ack| {
            on_message(m);
            ack.done();
        });
    }
    pub fn runs_elevated_elsewhere(_app: &str) -> bool { false }
    pub fn elevated_copy_runs() -> bool { false }
    pub fn notice(_title: &str, _text: &str) {}

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_line_reaches_the_program_that_serves_it() {
            let app = format!("rf-test-look-{}", std::process::id());
            assert!(!send_to(&app, "x"), "nobody serves it yet");
            assert!(matches!(acquire_app(&app, "first"), Role::Primary(_)));
            let (tx, rx) = std::sync::mpsc::channel();
            serve_app(&app, move |m| {
                let _ = tx.send(m);
            });
            assert!(send_to(&app, "hello"));
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "hello");
            assert!(matches!(acquire_app(&app, "second"), Role::Forwarded));
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "second");
            crate::handover::unbind(&app);
        }
    }
}

pub mod sta {
    pub fn run(f: impl FnOnce(isize) + Send + 'static) { std::thread::spawn(move || f(0)); }
    pub fn run_drag(f: impl FnOnce(isize) + Send + 'static) { std::thread::spawn(move || f(0)); }
    pub fn run_preview(f: impl FnOnce(isize) + Send + 'static) { std::thread::spawn(move || f(0)); }
    pub fn call<R: Send + 'static>(limit: std::time::Duration, f: impl FnOnce() -> R + Send + 'static) -> Option<R> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || { let _ = tx.send(f()); });
        rx.recv_timeout(limit).ok()
    }
}

pub mod thumbs {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    #[derive(Clone)]
    pub struct Bgra {
        pub width: u32,
        pub height: u32,
        pub data: Vec<u8>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Kind { Icon, Thumbnail, ThumbnailOnly }

    pub fn has_provider(ext: &str) -> bool { crate::thumbnails::has_provider(ext) }
    pub fn stand_in(_is_dir: bool, _ext: &str) -> PathBuf { PathBuf::new() }
    pub fn keep_gdiplus_alive() {}
    pub fn folder_has_own_icon(_attrs: u32) -> bool { false }
    pub fn has_unique_icon(_ext: &str) -> bool { false }
    pub fn picture_only(path: &Path, size: u32) -> Option<Bgra> { crate::thumbnails::thumbnail(path, size) }
    pub fn get_image(path: &Path, size: u32, kind: Kind) -> anyhow::Result<Bgra> {
        // (a file type's icon is the app's own on Linux, from its icon set: only a file's own picture is made here)
        if kind == Kind::Icon {
            anyhow::bail!("no file icons from the system on Linux");
        }
        crate::thumbnails::thumbnail(path, size).ok_or_else(|| anyhow::anyhow!("no thumbnail"))
    }

    #[derive(Clone)]
    pub struct Request {
        pub key: u64,
        pub path: PathBuf,
        pub size: u32,
        pub kind: Kind,
        pub urgent: bool,
        pub fit: Option<u32>,
        pub keep_icon: bool,
    }

    impl Request {
        pub fn new(key: u64, path: PathBuf, size: u32, kind: Kind) -> Self {
            Self { key, path, size, kind, urgent: false, fit: None, keep_icon: false }
        }
    }

    pub struct Response {
        pub key: u64,
        pub image: Option<Arc<Bgra>>,
        pub dropped: bool,
        pub waited: Duration,
        pub took: Duration,
        pub urgent: bool,
    }

    type Queue = Arc<(parking_lot::Mutex<Vec<(Request, std::time::Instant)>>, parking_lot::Condvar)>;

    /// Workers for thumbnails. The newest requests go first (they are the rows the user looks at now), an `urgent` one (the
    /// preview of the file just selected) before them all; the workers run at a lower priority (nice 10), so a folder of large
    /// pictures never slows the window down.
    pub struct ThumbPool {
        queue: Queue,
        on_done: Arc<dyn Fn(Response) + Send + Sync>,
    }

    /// Requests waiting past this many: the oldest half (scrolled away) is dropped and told, to be asked again when seen.
    const BACKLOG: usize = 512;

    impl ThumbPool {
        pub fn with_priority(workers: usize, _foreground: bool, on_done: impl Fn(Response) + Send + Sync + 'static) -> Self {
            Self::new(workers, on_done)
        }
        pub fn new(workers: usize, on_done: impl Fn(Response) + Send + Sync + 'static) -> Self {
            let queue: Queue = Arc::new(Default::default());
            let on_done: Arc<dyn Fn(Response) + Send + Sync> = Arc::new(on_done);
            for i in 0..workers.max(1) {
                let (queue, on_done) = (queue.clone(), on_done.clone());
                let _ = std::thread::Builder::new().name(format!("rf-thumb-{i}")).spawn(move || {
                    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
                    loop {
                        let (req, queued) = {
                            let mut q = queue.0.lock();
                            loop {
                                if let Some(i) = q.iter().rposition(|(r, _)| r.urgent) {
                                    break q.remove(i);
                                }
                                if let Some(x) = q.pop() {
                                    break x;
                                }
                                queue.1.wait(&mut q);
                            }
                        };
                        let started = std::time::Instant::now();
                        let image = get_image(&req.path, req.fit.unwrap_or(req.size), req.kind).ok().map(Arc::new);
                        on_done(Response { key: req.key, image, dropped: false, waited: started - queued, took: started.elapsed(), urgent: req.urgent });
                    }
                });
            }
            Self { queue, on_done }
        }
        pub fn request(&self, req: Request) {
            let mut q = self.queue.0.lock();
            let dropped: Vec<(Request, std::time::Instant)> = if q.len() >= BACKLOG { q.drain(0..BACKLOG / 2).collect() } else { Vec::new() };
            q.push((req, std::time::Instant::now()));
            drop(q);
            self.queue.1.notify_one();
            for (d, at) in dropped {
                (self.on_done)(Response { key: d.key, image: None, dropped: true, waited: at.elapsed(), took: Duration::ZERO, urgent: d.urgent });
            }
        }
        pub fn clear(&self) { self.queue.0.lock().clear(); }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_pool_answers_every_request() {
            let d = std::env::temp_dir().join(format!("rf-thumbpool-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            let p = d.join("a.txt-not-a-picture");
            std::fs::write(&p, b"x").unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let tx = parking_lot::Mutex::new(tx);
            let pool = ThumbPool::new(2, move |r| {
                let _ = tx.lock().send(r.key);
            });
            for k in 0..5 {
                pool.request(Request::new(k, p.clone(), 96, Kind::Thumbnail));
            }
            let mut got: Vec<u64> = (0..5).map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap()).collect();
            got.sort();
            assert_eq!(got, vec![0, 1, 2, 3, 4]);
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

pub mod toast_post {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    pub struct Button {
        pub label: String,
        pub argument: String,
    }

    pub struct Toast<'a> {
        pub tag: &'a str,
        pub title: &'a str,
        pub lines: &'a [&'a str],
        pub launch: &'a str,
        pub buttons: &'a [Button],
        pub stays: bool,
    }

    // The desktop's own notifications (any freedesktop notification daemon: mako, dunst, swaync, GNOME's, KDE's) through
    // notify-send, which waits for a click and prints the chosen action. Issue 2: as a stub Ferry's "Accept?" question and its
    // "received" note never showed on Linux. notify-send rather than a D-Bus crate: no new dependency, and libnotify is on
    // practically every desktop.

    /// The notifications on screen, by tag, with the id the daemon gave them (to close or replace them).
    static SHOWN: parking_lot::Mutex<Vec<(String, u32)>> = parking_lot::Mutex::new(Vec::new());

    pub fn available() -> bool { crate::on_path("notify-send") }

    pub fn show(_app_id: &str, toast: &Toast<'_>, on_activate: impl Fn(String) + Send + Sync + 'static) -> anyhow::Result<()> {
        let mut cmd = Command::new("notify-send");
        cmd.args(["--app-name=rustyfiles", "--icon=rustyfiles", "--print-id"]);
        // (one that asks stays until answered, as the Windows toast with scenario "reminder" does)
        cmd.arg(if toast.stays { "--expire-time=0" } else { "--expire-time=8000" });
        if let Some(id) = id_of(toast.tag) {
            cmd.arg(format!("--replace-id={id}"));
        }
        let mut arguments = Vec::new();
        if !toast.launch.is_empty() {
            // ("default" is the click on the notification itself)
            cmd.arg("--action=default=Open");
            arguments.push(("default".to_string(), toast.launch.to_string()));
        }
        for (i, b) in toast.buttons.iter().enumerate() {
            cmd.arg(format!("--action=b{i}={}", b.label));
            arguments.push((format!("b{i}"), b.argument.clone()));
        }
        cmd.arg(toast.title).arg(toast.lines.join("\n"));
        let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let out = child.stdout.take().ok_or_else(|| anyhow::anyhow!("notify-send: no output"))?;
        let tag = toast.tag.to_string();
        std::thread::spawn(move || {
            let mut lines = BufReader::new(out).lines();
            // first the id, then (after a click) the action's name
            if let Some(Ok(id)) = lines.next()
                && let Ok(id) = id.trim().parse::<u32>()
            {
                let mut shown = SHOWN.lock();
                shown.retain(|(t, _)| *t != tag);
                shown.push((tag.clone(), id));
            }
            let chosen = lines.next().and_then(Result::ok);
            let _ = child.wait();
            SHOWN.lock().retain(|(t, _)| *t != tag);
            if let Some(argument) = chosen.and_then(|c| arguments.into_iter().find(|(n, _)| *n == c.trim()).map(|(_, a)| a)) {
                on_activate(argument);
            }
        });
        Ok(())
    }

    fn id_of(tag: &str) -> Option<u32> { SHOWN.lock().iter().find(|(t, _)| t == tag).map(|(_, id)| *id) }

    /// Takes the notification away (the question was answered in the window, or the other side stopped waiting).
    pub fn remove(_app_id: &str, tag: &str) {
        let Some(id) = id_of(tag) else { return };
        let _ = Command::new("gdbus")
            .args([
                "call", "--session", "--dest", "org.freedesktop.Notifications", "--object-path", "/org/freedesktop/Notifications",
                "--method", "org.freedesktop.Notifications.CloseNotification",
            ])
            .arg(id.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

pub mod tree_watch {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    pub struct TreeWatch;
    #[derive(Debug, Clone, Default)]
    pub struct TreeChanges {
        pub paths: Vec<PathBuf>,
        pub rescan: bool,
    }

    pub fn watch_tree(_dir: &Path, _debounce: Duration, _on_change: impl Fn(TreeChanges) + Send + Sync + 'static) -> anyhow::Result<TreeWatch> {
        Ok(TreeWatch)
    }
}

pub mod volume {
    use std::path::{Path, PathBuf};

    #[derive(Debug, Clone, Default)]
    pub struct VolumeInfo {
        pub root: PathBuf,
        pub label: String,
        pub filesystem: String,
        pub serial: u32,
        pub total: u64,
        pub free: u64,
        pub drive_type: String,
    }

    impl VolumeInfo {
        pub fn serial_string(&self) -> String { format!("{:08X}", self.serial) }
    }

    pub fn drive_type_name(_t: u32) -> &'static str { "Fixed" }
    pub fn volume_info(root: &Path) -> anyhow::Result<VolumeInfo> {
        let v = crate::devices::scan().into_iter().filter(|v| v.mount.as_ref().is_some_and(|m| root.starts_with(m))).max_by_key(|v| v.mount.as_ref().map_or(0, |m| m.as_os_str().len()));
        let (free, total) = crate::devices::free_and_total(root).unwrap_or((0, 0));
        let serial = v.as_ref().map_or(0, |v| u32::from_str_radix(&v.uuid.replace('-', "").chars().take(8).collect::<String>(), 16).unwrap_or(0));
        let drive_type = match &v { Some(v) if v.network => "Network", Some(v) if v.removable => "Removable", _ => "Fixed" };
        Ok(VolumeInfo { root: root.to_path_buf(), label: v.as_ref().map(|v| v.label.clone()).unwrap_or_default(), filesystem: v.map(|v| v.fs).unwrap_or_default(), serial, total, free, drive_type: drive_type.into() })
    }
    pub fn set_label(_root: &Path, _label: &str) -> std::io::Result<()> { Ok(()) }
    pub fn bitlocker_state(_letter: char) -> Option<u32> { None }
    pub fn bitlocker_locked(_letter: char) -> bool { false }
    pub fn bitlocker_unlock_prompt(_letter: char) -> std::io::Result<()> { Ok(()) }
    pub fn removable_drives() -> Vec<(char, String)> {
        crate::drives::list_drives().into_iter().filter(|d| d.kind == crate::drives::DriveKind::Removable).map(|d| (d.letter, d.display_name())).collect()
    }
    pub fn eject(drive_letter: char) -> anyhow::Result<()> { crate::devices::eject(drive_letter) }
}

pub mod watch {
    use std::path::Path;
    use std::time::Duration;

    /// Keeps the watch alive (crate::inotify); drop to stop.
    pub struct DirWatch(#[allow(dead_code)] crate::inotify::Watch);
    #[derive(Debug, Clone, Default)]
    pub struct Changes {
        pub names: Vec<String>,
        pub rescan: bool,
    }

    pub fn watch_dir(dir: &Path, debounce: Duration, on_change: impl Fn() + Send + Sync + 'static) -> anyhow::Result<DirWatch> {
        Ok(DirWatch(crate::inotify::watch(dir, debounce, move |_| on_change())?))
    }
    pub fn watch_dir_tree(dir: &Path, debounce: Duration, on_change: impl Fn() + Send + Sync + 'static) -> anyhow::Result<DirWatch> {
        watch_dir(dir, debounce, on_change)
    }
    pub fn watch_dir_changes(dir: &Path, debounce: Duration, on_change: impl Fn(Changes) + Send + Sync + 'static) -> anyhow::Result<DirWatch> {
        Ok(DirWatch(crate::inotify::watch(dir, debounce, move |b| on_change(Changes { names: b.names, rescan: b.rescan }))?))
    }
}

pub mod wide {
    use std::ffi::OsStr;
    use std::path::Path;

    pub fn wide<S: AsRef<OsStr>>(s: S) -> Vec<u16> {
        s.as_ref().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect()
    }
    pub fn from_wide(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }
    pub fn long_path(p: &Path) -> Vec<u16> { wide(p) }
    pub fn shell_name<S: AsRef<OsStr>>(s: S) -> Vec<u16> { wide(s) }
}

pub mod window {
    pub fn set_topmost(_hwnd: isize, _on: bool) -> anyhow::Result<()> { Ok(()) }
    pub fn is_topmost(_hwnd: isize) -> bool { false }
    pub fn app_in_front() -> bool { true }
    pub fn rect(_hwnd: isize) -> Option<([i32; 4], bool)> { None }
    pub fn place(_hwnd: isize, _r: [i32; 4]) {}
    pub fn place_quietly(_hwnd: isize, _r: [i32; 4]) {}
    pub fn other_window_at_cursor(_own: isize) -> bool { false }
    pub fn root_window_at(_own: isize, _x: i32, _y: i32) -> Option<(isize, (i32, i32))> { None }
    pub fn is_minimized(_hwnd: isize) -> bool { false }
    pub fn maximize(_hwnd: isize) {}
    pub fn set_min_size(_hwnd: isize, _size: Option<(u16, u16)>) {}
    pub fn set_app_id(_id: &str) {}
    pub fn set_rounded_no_border(_hwnd: isize) {}
    pub fn set_border_color(_hwnd: isize, _colorref: u32) {}
    pub fn set_dark_mode(_hwnd: isize, _dark: bool) {}
    pub fn set_system_corners(_hwnd: isize) {}
    pub fn set_small_corners(_hwnd: isize) {}
    pub fn set_round_corners(_hwnd: isize) {}
    pub fn set_owner(_hwnd: isize, _owner: isize) {}
    pub fn raise_above_owner(_hwnd: isize) {}
    pub fn owner_chain_topmost(_hwnd: isize) -> bool { false }
    pub fn enable(_hwnd: isize) {}
    pub fn hand_foreground(_owner: isize) {}
    pub fn bring_to_front(_hwnd: isize) {}
    pub fn bring_to_front_quietly(_hwnd: isize) {}
    pub fn is_foreground(_hwnd: isize) -> bool { true }
    pub fn screen_color(_hwnd: isize, _x: i32, _y0: i32, _y1: i32) -> Option<[u8; 3]> { None }
    pub fn describe(_hwnd: isize) -> String { String::new() }
    pub fn owner_of(_hwnd: isize) -> isize { 0 }
    pub fn is_above(_a: isize, _b: isize) -> Option<bool> { None }
    pub fn exists(_hwnd: isize) -> bool { false }
    pub fn foreground() -> isize { 0 }
    pub fn set_cloaked(_hwnd: isize, _cloaked: bool) {}
    pub fn set_click_through(_hwnd: isize) {}
    pub fn rect_of(_hwnd: isize) -> Option<[i32; 4]> { None }
}
