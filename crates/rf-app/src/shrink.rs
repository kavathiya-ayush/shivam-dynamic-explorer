//! "Daha küçük yap" (Make smaller): files and folders made small the way each kind of file really gets smaller. A video is made into MP4
//! (HEVC where the PC has an encoder for it, else H.264), a JPEG photo into WebP at the converter's "looks the same" quality, a BMP or
//! TIFF into PNG and a WAV into FLAC (both with nothing lost), and everything else is taken as it is and, when the result is one
//! file, packed by 7z. The originals are never touched: the small copies go next to them, and a file that would not come out at
//! least a tenth smaller stays as it was.
//!
//! WHY (the user, 2026-12-17: "i have zip a 6.01 gb file and the zip file size was the same 6.01 gb ... we have to full compress the
//! file into small file"): a zip cannot make a video or a photo smaller, they are compressed by their own formats already. Measured
//! on 2026-12-18 (docs/design/compression.md): one video in every archive format, 0% smaller; the same kind of video made into HEVC,
//! 90% smaller and looking the same. The converters were all there, but nobody finds them at the moment of zipping.
//!
//! Also the question before a zip ([`zip_checked`]): when most of what goes into it is compressed already, Make smaller is offered.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gpui_kit::gpui::{App, SharedString, Window};

use crate::t;

/// What a file is, for Make smaller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A video: made into MP4.
    Video,
    /// A JPEG photo: made into WebP.
    Photo,
    /// A picture with no compression of its own (BMP, TIFF): made into PNG, every pixel the same.
    Bitmap,
    /// Sound with no compression of its own (WAV): made into FLAC, every sample the same.
    Sound,
    /// Anything else: taken as it is.
    Other,
}

pub fn kind_of(path: &Path) -> Kind {
    let ext = rf_convert::ext_of(path);
    match ext.as_str() {
        "jpg" | "jpeg" | "jfif" => Kind::Photo,
        "bmp" | "tif" | "tiff" => Kind::Bitmap,
        "wav" => Kind::Sound,
        e if rf_convert::is_video(e) => Kind::Video,
        _ => Kind::Other,
    }
}

/// One file to make smaller: where it is, where it goes inside the result (its folders kept), how big it is and what it is.
#[derive(Clone, Debug)]
pub struct Entry {
    pub source: PathBuf,
    pub rel: PathBuf,
    pub size: u64,
    pub kind: Kind,
}

/// What a selection holds.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub files: Vec<Entry>,
    /// The folders (inside the result), so that empty ones are made too.
    pub dirs: Vec<PathBuf>,
    /// The selection is one folder: its result folder holds what the folder held, not the folder again.
    pub single_root: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub count: usize,
    pub bytes: u64,
}

impl Plan {
    pub fn tally(&self, kind: Kind) -> Tally {
        self.files.iter().filter(|f| f.kind == kind).fold(Tally::default(), |t, f| Tally { count: t.count + 1, bytes: t.bytes + f.size })
    }

    pub fn total(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// The share of the bytes that are compressed by their own format already (videos, photos, music, archives): a zip leaves them
    /// about as big as they are.
    pub fn packed_share(&self) -> f64 {
        let total = self.total();
        if total == 0 {
            return 0.0;
        }
        let packed: u64 = self.files.iter().filter(|f| rf_archive::already_packed(&f.source)).map(|f| f.size).sum();
        packed as f64 / total as f64
    }
}

/// Reads what `sources` hold, folders walked (links and junctions are not followed), at most `limit` files.
pub fn scan(sources: &[PathBuf], limit: usize) -> Plan {
    fn walk(path: &Path, rel: PathBuf, plan: &mut Plan, limit: usize) {
        // (the question before a zip looks at the first files only)
        if plan.files.len() >= limit {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(path) else { return };
        if meta.is_dir() {
            plan.dirs.push(rel.clone());
            let Ok(rd) = std::fs::read_dir(path) else { return };
            let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            children.sort();
            for c in children {
                let Some(name) = c.file_name() else { continue };
                let rel = rel.join(name);
                walk(&c, rel, plan, limit);
            }
        } else if meta.is_file() {
            plan.files.push(Entry { kind: kind_of(path), size: meta.len(), source: path.to_path_buf(), rel });
        }
    }
    let mut plan = Plan { single_root: sources.len() == 1 && sources[0].is_dir(), ..Default::default() };
    for s in sources {
        if let Some(name) = s.file_name() {
            walk(s, PathBuf::from(name), &mut plan, limit);
        }
    }
    plan
}

/// What is made smaller: the user's answers in the dialog. Pictures and sound with no compression of their own always are (nothing is
/// lost there).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choices {
    pub videos: bool,
    pub photos: bool,
    /// The result is one .7z file (a folder's result only).
    pub pack: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Self { videos: true, photos: true, pack: true }
    }
}

/// About how big the result is, on the careful side of what the converters gave on 2026-12-18 (videos 90% smaller, photos 60 to 85%,
/// docs/design/compression.md): the dialog says "about", and the files that 7z packs are counted as they are.
pub fn estimate(plan: &Plan, c: Choices) -> u64 {
    plan.files
        .iter()
        .map(|f| {
            let share = match f.kind {
                Kind::Video if !c.videos => 1.0,
                Kind::Photo if !c.photos => 1.0,
                k => share(k),
            };
            (f.size as f64 * share) as u64
        })
        .sum()
}

/// About what share of its size a file of this kind keeps when made smaller (also the Space saver tab's, `crate::disk_saver`).
pub fn share(kind: Kind) -> f64 {
    match kind {
        Kind::Video => 0.3,
        Kind::Photo | Kind::Bitmap => 0.5,
        Kind::Sound => 0.6,
        Kind::Other => 1.0,
    }
}

/// Where the result goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// One file that converts: its smaller copy next to it, in this folder.
    File(PathBuf),
    /// Anything else: a folder next to the selection named `stem (smaller)`, packed into a .7z of that name when asked.
    Folder { dir: PathBuf, stem: String },
}

pub fn output_for(sources: &[PathBuf], plan: &Plan) -> Option<Output> {
    let dir = sources.first()?.parent()?.to_path_buf();
    if sources.len() == 1 && plan.dirs.is_empty() && plan.files.len() == 1 && plan.files[0].kind != Kind::Other {
        return Some(Output::File(dir));
    }
    Some(Output::Folder { dir, stem: crate::ops::package_stem(sources) })
}

/// The name of a result: "Wedding (smaller)".
fn smaller_stem(stem: &str) -> String {
    format!("{stem} ({})", t!("küçültülmüş"))
}

/// A name in `dir` that nothing has yet, for a file called `name` ("a.webp", then "a (2).webp").
fn free_name(dir: &Path, name: &Path) -> PathBuf {
    let stem = name.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = name.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    rf_win::fileops::unique_name(dir, &stem, &ext)
}

/// Whether a converted copy is worth keeping: at least a tenth smaller than the original. (A video that is small for its size
/// already can come out bigger: an encoder is told a rate for the picture's size, not for what the file had.)
fn worth_it(made: u64, original: u64) -> bool {
    made.saturating_mul(10) < original.saturating_mul(9)
}

/// The original's time of change, given to its smaller copy: a photo or a video keeps its date in the list.
fn keep_time(from: &Path, to: &Path) {
    if let Ok(time) = std::fs::metadata(from).and_then(|m| m.modified())
        && let Ok(f) = std::fs::OpenOptions::new().write(true).open(to)
    {
        let _ = f.set_modified(time);
    }
}

/// Moves a file we made next to its original into the result (a rename on the same drive, else a copy).
fn move_made(made: &Path, dest: &Path) -> std::io::Result<()> {
    if std::fs::rename(made, dest).is_ok() {
        return Ok(());
    }
    std::fs::copy(made, dest)?;
    std::fs::remove_file(made)
}

/// What Make smaller did.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub before: u64,
    pub after: u64,
    /// The result: the smaller file, the folder or the .7z.
    pub made: Option<PathBuf>,
    /// Files that were to be converted but stayed as they were (not smaller, or they could not be read).
    pub kept: usize,
    /// (name, why) of the files that could not be converted.
    pub failed: Vec<(String, String)>,
}

/// Converts one file next to its original, by its kind and the choices. `Ok(None)`: it is not converted (its kind, or the choice).
fn convert(f: &Entry, c: Choices, encoders: rf_convert::Encoders, cancel: &AtomicBool, progress: &dyn Fn(u32)) -> anyhow::Result<Option<PathBuf>> {
    use rf_convert::{Metadata, PictureFormat, PictureOptions};
    let photo = PictureOptions { metadata: Metadata::Keep, ..Default::default() };
    match f.kind {
        Kind::Video if c.videos => {
            let target = if encoders.hevc { rf_convert::video::VideoTarget::Mp4Hevc } else { rf_convert::video::VideoTarget::Mp4H264 };
            crate::convert_video::convert_one(&f.source, target, &rf_convert::video::VideoOptions::default(), cancel, progress).map(Some)
        }
        Kind::Photo if c.photos => crate::convert_cli::menu_picture(&f.source, PictureFormat::Webp, &photo).map(Some),
        Kind::Bitmap => crate::convert_cli::menu_picture(&f.source, PictureFormat::Png, &photo).map(Some),
        Kind::Sound => {
            let mut out = crate::convert_audio::convert_files(
                std::slice::from_ref(&f.source),
                rf_convert::AudioFormat::Flac,
                &rf_convert::AudioOptions::default(),
                cancel,
                &mut |p, _| progress((p.clamp(0.0, 1.0) * 1000.0) as u32),
            );
            out.pop().map(|o| o.result.map(Some)).unwrap_or(Ok(None))
        }
        _ => Ok(None),
    }
}

/// Makes `plan` smaller into `out`. `progress(permille, name)`. `Ok(None)`: stopped (what was made is taken away again).
pub fn run(plan: &Plan, out: &Output, c: Choices, cancel: &AtomicBool, progress: &dyn Fn(u32, &str)) -> anyhow::Result<Option<Report>> {
    let encoders = if c.videos && plan.files.iter().any(|f| f.kind == Kind::Video) { rf_win::convert_video::encoders() } else { Default::default() };
    let total = plan.total().max(1);
    let stopped = |e: &anyhow::Error| e.downcast_ref::<crate::convert_video::Cancelled>().is_some() || cancel.load(Ordering::Relaxed);
    match out {
        Output::File(dir) => {
            let Some(f) = plan.files.first() else { return Ok(Some(Report::default())) };
            let name = rf_core::history::display_name(&f.source);
            let mut report = Report { before: f.size, after: f.size, ..Default::default() };
            let made = match convert(f, c, encoders, cancel, &|p| progress(p, &name)) {
                Ok(m) => m,
                Err(e) if stopped(&e) => return Ok(None),
                Err(e) => {
                    report.failed.push((name.clone(), format!("{e:#}")));
                    None
                }
            };
            if cancel.load(Ordering::Relaxed) {
                if let Some(m) = made {
                    let _ = std::fs::remove_file(m);
                }
                return Ok(None);
            }
            match made {
                Some(m) => {
                    let size = std::fs::metadata(&m).map(|x| x.len()).unwrap_or(u64::MAX);
                    if worth_it(size, f.size) {
                        let stem = f.source.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                        let ext = m.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                        let dest = rf_win::fileops::unique_name(dir, &smaller_stem(&stem), &ext);
                        move_made(&m, &dest)?;
                        keep_time(&f.source, &dest);
                        report.after = size;
                        report.made = Some(dest);
                    } else {
                        // (ours, made a moment ago: nobody else's file)
                        let _ = std::fs::remove_file(&m);
                        report.kept = 1;
                    }
                }
                None => report.kept = usize::from(report.failed.is_empty()),
            }
            Ok(Some(report))
        }
        Output::Folder { dir, stem } => {
            // Packed: the files are gathered in a working folder that is gone once the .7z is made, under their own names, so that
            // the .7z holds "Wedding\..." like any archive of the folder. Not packed: the result folder, "Wedding (smaller)", holds
            // what the folder held.
            let root = if c.pack {
                rf_win::fileops::unique_name(dir, &format!(".{stem} ({})", t!("küçültülüyor")), "")
            } else {
                rf_win::fileops::unique_name(dir, &smaller_stem(stem), "")
            };
            let place = |rel: &Path| -> PathBuf {
                if plan.single_root && !c.pack {
                    root.join(rel.components().skip(1).collect::<PathBuf>())
                } else {
                    root.join(rel)
                }
            };
            std::fs::create_dir(&root)?;
            let result = (|| -> anyhow::Result<Option<Report>> {
                let mut report = Report { before: plan.total(), ..Default::default() };
                for d in &plan.dirs {
                    std::fs::create_dir_all(place(d))?;
                }
                let mut done = 0u64;
                for f in &plan.files {
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(None);
                    }
                    let name = rf_core::history::display_name(&f.source);
                    let share = |p: u32| ((done + f.size * u64::from(p.min(1000)) / 1000) * 900 / total) as u32;
                    progress(share(0), &name);
                    let made = match convert(f, c, encoders, cancel, &|p| progress(share(p), &name)) {
                        Ok(m) => m,
                        Err(e) if stopped(&e) => return Ok(None),
                        Err(e) => {
                            log::warn!("make smaller: {}: {e:#}", f.source.display());
                            report.failed.push((name.clone(), format!("{e:#}")));
                            None
                        }
                    };
                    let parent = place(f.rel.parent().unwrap_or(Path::new("")));
                    let converted = match made {
                        Some(m) => {
                            let size = std::fs::metadata(&m).map(|x| x.len()).unwrap_or(u64::MAX);
                            if worth_it(size, f.size) {
                                let new_name = f.rel.with_extension(m.extension().unwrap_or_default());
                                let dest = free_name(&parent, Path::new(new_name.file_name().unwrap_or_default()));
                                move_made(&m, &dest)?;
                                keep_time(&f.source, &dest);
                                report.after += size;
                                true
                            } else {
                                let _ = std::fs::remove_file(&m);
                                report.kept += 1;
                                false
                            }
                        }
                        None => false,
                    };
                    if !converted {
                        let dest = free_name(&parent, Path::new(f.rel.file_name().unwrap_or_default()));
                        // (packed: a hard link costs no room and no time, and the folder is gone once the .7z is made; a folder that
                        // stays gets real copies, so that changing a file in it does not change the original)
                        if !(c.pack && std::fs::hard_link(&f.source, &dest).is_ok()) {
                            std::fs::copy(&f.source, &dest)?;
                        }
                        report.after += f.size;
                    }
                    done += f.size;
                }
                if c.pack {
                    let seven = rf_win::fileops::unique_name(dir, &smaller_stem(stem), ".7z");
                    let mut prog = |p: rf_archive::Progress| {
                        let part = p.done_bytes.saturating_mul(100) / p.total_bytes.max(1);
                        progress(900 + part.min(100) as u32, &p.current);
                    };
                    let inside: Vec<PathBuf> = std::fs::read_dir(&root)?.flatten().map(|e| e.path()).collect();
                    let stats = match rf_archive::compress(&inside, &seven, rf_archive::Format::SevenZ, 5, &mut prog, &|| cancel.load(Ordering::Relaxed)) {
                        Ok(s) => s,
                        Err(e) if e.downcast_ref::<rf_archive::Cancelled>().is_some() => return Ok(None),
                        Err(e) => return Err(e),
                    };
                    // (the folder was only the 7z's input, made by us a moment ago)
                    let _ = std::fs::remove_dir_all(&root);
                    report.after = stats.archive_bytes;
                    report.made = Some(stats.path);
                } else {
                    report.made = Some(root.clone());
                }
                progress(1000, "");
                Ok(Some(report))
            })();
            if !matches!(result, Ok(Some(_))) {
                // stopped or failed: the half result goes (ours: made by this run, under a name nothing had)
                let _ = std::fs::remove_dir_all(&root);
            }
            result
        }
    }
}

/// The words of the finished card.
fn done_words(r: &Report) -> String {
    let name = r.made.as_ref().and_then(|m| m.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut s = if r.made.is_none() || r.after >= r.before {
        t!("Hiçbir dosya küçülmedi: hepsi zaten olabildiğince küçük").to_string()
    } else {
        let saved = 100.0 - r.after as f64 * 100.0 / r.before.max(1) as f64;
        format!(
            "{name} · {} → {} · {} {}",
            rf_core::format::size(r.before),
            rf_core::format::size(r.after),
            crate::i18n::pct(saved as f32),
            t!("daha küçük")
        )
    };
    if r.kept > 0 {
        s.push_str(&format!(" · {}", t!("{n} dosya olduğu gibi kaldı").replace("{n}", &r.kept.to_string())));
    }
    if let Some((first, why)) = r.failed.first() {
        s.push_str(&format!(" · {}", t!("{n} dosya dönüştürülemedi. İlki: {name}: {why}").replace("{n}", &r.failed.len().to_string()).replace("{name}", first).replace("{why}", why)));
    }
    s
}

/// Starts the work in the Status Center.
fn launch(plan: Plan, out: Output, c: Choices, cx: &mut App) {
    let name = match &out {
        Output::File(_) => plan.files.first().map(|f| rf_core::history::display_name(&f.source)).unwrap_or_default(),
        Output::Folder { stem, .. } => stem.clone(),
    };
    let title = format!("{} {name}", t!("Küçültülüyor:"));
    let report: Arc<Mutex<Option<Report>>> = Default::default();
    let id = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let (report_done, id_done) = (report.clone(), id.clone());
    let got = crate::status_center::start_with_id(
        cx,
        title,
        move |t| {
            let progress = |p: u32, name: &str| (t.on_progress)(1000, p.min(1000), (!name.is_empty()).then(|| name.to_string()));
            match run(&plan, &out, c, &t.cancel, &progress)? {
                Some(r) => {
                    *report.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
                    Ok(true)
                }
                None => Ok(false),
            }
        },
        Some(Box::new(move |ok, cx: &mut App| {
            let r = report_done.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let (true, Some(r)) = (ok, r) {
                crate::status_center::set_result(cx, id_done.get(), Some(done_words(&r)), None);
            }
        })),
    );
    id.set(got);
}

/// The dialog: what the selection holds, about how small it gets, and what to do with videos and photos.
fn ask(items: Vec<PathBuf>, plan: Plan, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Choice, Kind as ButtonKind};
    use std::cell::Cell;
    use std::rc::Rc;
    let title = t!("Daha küçük yap").to_string();
    if plan.files.is_empty() {
        crate::prompt::notice(title, t!("Küçültülecek dosya yok.").to_string(), window, cx);
        return;
    }
    let Some(out) = output_for(&items, &plan) else { return };
    let line = |label: &str, t: Tally| format!("{label}: {} · {}", t.count, rf_core::format::size(t.bytes));
    let (videos, photos, bitmaps, sounds, others) =
        (plan.tally(Kind::Video), plan.tally(Kind::Photo), plan.tally(Kind::Bitmap), plan.tally(Kind::Sound), plan.tally(Kind::Other));
    let mut lines = Vec::new();
    for (label, t) in [
        (t!("Videolar → MP4"), videos),
        (t!("Fotoğraflar → WebP"), photos),
        (t!("BMP ve TIFF resimler → PNG (kayıpsız)"), bitmaps),
        (t!("WAV sesler → FLAC (kayıpsız)"), sounds),
        (t!("Diğer dosyalar (olduğu gibi)"), others),
    ] {
        if t.count > 0 {
            lines.push(line(label, t));
        }
    }
    let message = format!(
        "{}\n\n{} {} → {} {}\n{}",
        lines.join("\n"),
        t!("Şimdi"),
        rf_core::format::size(plan.total()),
        t!("tahminen yaklaşık"),
        rf_core::format::size(estimate(&plan, Choices::default())),
        t!("Asıl dosyalara dokunulmaz: küçük kopyalar yanlarına yapılır. En az onda bir küçülmeyen dosya olduğu gibi kalır.")
    );
    let (video_sel, photo_sel, pack_sel) = (Rc::new(Cell::new(0usize)), Rc::new(Cell::new(0usize)), Rc::new(Cell::new(0usize)));
    let mut choices = Vec::new();
    if videos.count > 0 {
        choices.push(Choice {
            label: t!("Videolar").into(),
            options: vec![SharedString::from(t!("MP4'e çevir (görünüşü aynı)")), SharedString::from(t!("Olduğu gibi bırak"))],
            selected: video_sel.clone(),
        });
    }
    if photos.count > 0 {
        choices.push(Choice {
            label: t!("Fotoğraflar").into(),
            options: vec![SharedString::from(t!("WebP'ye çevir (görünüşü aynı)")), SharedString::from(t!("Olduğu gibi bırak"))],
            selected: photo_sel.clone(),
        });
    }
    let folder = matches!(out, Output::Folder { .. });
    if folder {
        choices.push(Choice {
            label: t!("Sonuç").into(),
            options: vec![SharedString::from(t!("Tek .7z dosyası (en küçük)")), SharedString::from(t!("Klasör"))],
            selected: pack_sel.clone(),
        });
    }
    let go = Button::new(t!("Daha küçük yap"), ButtonKind::Primary, move |_, _, cx| {
        let c = Choices { videos: video_sel.get() == 0, photos: photo_sel.get() == 0, pack: folder && pack_sel.get() == 0 };
        launch(plan.clone(), out.clone(), c, cx);
        Ok(())
    });
    crate::prompt::show_with(title, Some(message), None, choices, vec![go, Button::cancel()], window, cx);
}

/// The context menu's "Daha küçük yap…": reads the selection off the interface thread, then asks.
pub fn start(items: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let walk = items.clone();
        let plan = cx.background_executor().spawn(async move { scan(&walk, usize::MAX) }).await;
        let _ = handle.update(cx, |_, window, cx| ask(items, plan, window, cx));
    })
    .detach();
}

/// The files the question before a zip looks at: enough to tell what a folder mostly holds, and quick.
const WARN_SCAN_LIMIT: usize = 20_000;

/// Whether a zip of this is worth a question first: mostly files compressed by their own format, and big enough to matter.
pub fn worth_warning(plan: &Plan) -> bool {
    plan.total() >= 20 << 20 && plan.packed_share() >= 0.7
}

/// "Sıkıştır" as ZIP or 7z: compresses at once, unless most of it is video, photos, music or archives. Then it says that a zip will
/// not make them smaller, and offers Make smaller.
pub fn zip_checked(items: Vec<PathBuf>, format: rf_archive::Format, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let walk = items.clone();
        let plan = cx.background_executor().spawn(async move { scan(&walk, WARN_SCAN_LIMIT) }).await;
        let _ = cx.update(|cx| {
            if !worth_warning(&plan) {
                crate::ctx_menu::compress(cx, items, format);
                return;
            }
            let again = items.clone();
            if handle.update(cx, |_, window, cx| warn(items, format, window, cx)).is_err() {
                // (the window went away meanwhile: what was asked for is done)
                crate::ctx_menu::compress(cx, again, format);
            }
        });
    })
    .detach();
}

fn warn(items: Vec<PathBuf>, format: rf_archive::Format, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Kind as ButtonKind};
    let message = format!(
        "{}\n\n{}",
        t!("Bunların çoğu video, fotoğraf, müzik ya da arşiv. Kendi biçimleri onları zaten sıkıştırmış: bir arşiv onları küçültemez, aşağı yukarı aynı boyutta olur."),
        t!("Daha küçük yap onları gerçekten küçültür: videolar genelde %80 ile %90 daha küçük olur, görünüşleri aynı kalır. Asıl dosyalara dokunulmaz.")
    );
    let shrink_items = items.clone();
    let shrink = Button::new(t!("Daha küçük yap…"), ButtonKind::Primary, move |_, window, cx| {
        start(shrink_items.clone(), window, cx);
        Ok(())
    });
    let anyway = Button::new(t!("Yine de sıkıştır"), ButtonKind::Normal, move |_, _, cx| {
        crate::ctx_menu::compress(cx, items.clone(), format);
        Ok(())
    });
    crate::prompt::show(t!("Sıkıştır"), Some(message), None, vec![shrink, anyway, Button::cancel()], window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn base(tag: &str) -> PathBuf {
        let b = std::env::temp_dir().join(format!("rf-shrink-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&b);
        fs::create_dir_all(&b).unwrap();
        b
    }

    #[test]
    fn kinds_go_by_the_extension() {
        assert_eq!(kind_of(Path::new("a/Film.MKV")), Kind::Video);
        assert_eq!(kind_of(Path::new("foto.JPG")), Kind::Photo);
        assert_eq!(kind_of(Path::new("scan.tif")), Kind::Bitmap);
        assert_eq!(kind_of(Path::new("kayıt.wav")), Kind::Sound);
        assert_eq!(kind_of(Path::new("rapor.docx")), Kind::Other);
        // (already small or not safe to make lossy: left as they are)
        assert_eq!(kind_of(Path::new("ekran.png")), Kind::Other);
        assert_eq!(kind_of(Path::new("şarkı.mp3")), Kind::Other);
    }

    #[test]
    fn a_scan_keeps_the_folders_and_counts_by_kind() {
        let b = base("scan");
        let root = b.join("Düğün");
        fs::create_dir_all(root.join("boş")).unwrap();
        fs::create_dir_all(root.join("gün 1")).unwrap();
        fs::write(root.join("gün 1/a.jpg"), vec![0u8; 3000]).unwrap();
        fs::write(root.join("film.mp4"), vec![0u8; 7000]).unwrap();
        fs::write(root.join("not.txt"), b"merhaba").unwrap();
        let plan = scan(&[root.clone()], usize::MAX);
        assert_eq!(plan.files.len(), 3);
        assert!(plan.dirs.contains(&PathBuf::from("Düğün").join("boş")));
        assert_eq!(plan.tally(Kind::Photo), Tally { count: 1, bytes: 3000 });
        assert_eq!(plan.tally(Kind::Video), Tally { count: 1, bytes: 7000 });
        let rel: Vec<_> = plan.files.iter().map(|f| f.rel.clone()).collect();
        assert!(rel.contains(&PathBuf::from("Düğün").join("gün 1").join("a.jpg")));
        // mostly video and photos: a zip would not help
        assert!(plan.packed_share() > 0.9);
        // the walk stops at its limit
        assert_eq!(scan(&[root.clone()], 1).files.len(), 1);
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn the_estimate_follows_the_choices() {
        let e = |kind, size| Entry { source: PathBuf::from("x"), rel: PathBuf::from("x"), size, kind };
        let plan = Plan { files: vec![e(Kind::Video, 1000), e(Kind::Photo, 1000), e(Kind::Other, 1000)], ..Default::default() };
        assert_eq!(estimate(&plan, Choices::default()), 300 + 500 + 1000);
        assert_eq!(estimate(&plan, Choices { videos: false, photos: false, pack: false }), 3000);
    }

    #[test]
    fn one_converting_file_stays_one_file_and_anything_else_gets_a_folder() {
        let b = base("out");
        let (video, doc) = (b.join("film.mp4"), b.join("rapor.docx"));
        fs::write(&video, b"v").unwrap();
        fs::write(&doc, b"d").unwrap();
        let one = [video.clone()];
        assert_eq!(output_for(&one, &scan(&one, usize::MAX)), Some(Output::File(b.clone())));
        let other = [doc.clone()];
        assert!(matches!(output_for(&other, &scan(&other, usize::MAX)), Some(Output::Folder { .. })));
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn only_a_tenth_smaller_is_worth_keeping() {
        assert!(worth_it(80, 100));
        assert!(!worth_it(95, 100));
        assert!(!worth_it(120, 100));
    }

    /// A folder of files that do not convert: copied into the result folder as they are, the original untouched; packed, one .7z
    /// that holds them and no folder left behind.
    #[test]
    fn a_folder_is_copied_or_packed_and_the_original_stays() {
        let b = base("run");
        let root = b.join("Belgeler");
        fs::create_dir_all(root.join("alt")).unwrap();
        let text = "aynı satır tekrar tekrar\n".repeat(5000);
        fs::write(root.join("alt/not.txt"), &text).unwrap();
        fs::write(root.join("liste.csv"), &text).unwrap();
        let sources = [root.clone()];
        let plan = scan(&sources, usize::MAX);
        let out = output_for(&sources, &plan).unwrap();
        let never = AtomicBool::new(false);
        let folder = run(&plan, &out, Choices { pack: false, ..Default::default() }, &never, &|_, _| {}).unwrap().unwrap();
        let made = folder.made.clone().unwrap();
        assert!(made.is_dir());
        assert_eq!(fs::read_to_string(made.join("alt/not.txt")).unwrap(), text);
        assert_eq!(folder.after, folder.before);
        let packed = run(&plan, &out, Choices::default(), &never, &|_, _| {}).unwrap().unwrap();
        let seven = packed.made.clone().unwrap();
        assert_eq!(seven.extension().unwrap(), "7z");
        assert!(packed.after * 10 < packed.before, "text packs small");
        // (the working folder is gone: only the original, the first run's folder and the .7z are there)
        assert_eq!(fs::read_dir(&b).unwrap().count(), 3);
        // the result folder holds what the folder held, not the folder again
        assert_eq!(fs::read_to_string(made.join("liste.csv")).unwrap(), text);
        assert_eq!(fs::read_to_string(root.join("liste.csv")).unwrap(), text);
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn a_stop_leaves_nothing_behind() {
        let b = base("stop");
        let root = b.join("Kaynak");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.txt"), b"a").unwrap();
        let sources = [root.clone()];
        let plan = scan(&sources, usize::MAX);
        let out = output_for(&sources, &plan).unwrap();
        let stop = AtomicBool::new(true);
        assert!(run(&plan, &out, Choices::default(), &stop, &|_, _| {}).unwrap().is_none());
        let left: Vec<_> = fs::read_dir(&b).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("Kaynak")]);
        let _ = fs::remove_dir_all(&b);
    }
}
