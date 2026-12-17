//! Where a converted file ends up (Settings › Context menu › Converter): beside its original as before, in a subfolder there, or in
//! one folder of the user's; what happens when that name is taken; whether a picture is kept only when it came out smaller; and
//! whether the original goes to the Recycle Bin afterwards. The way Filee's output rules work, for the converter of our own.
//!
//! HOW. Every family of the converter (pictures, audio, video, tables, text, documents) writes its result as before: a NEW file next
//! to the original, a taken name getting " (2)" (`rf_convert::write_new`), in a helper process for some. [`finish`] then takes that
//! file to where the settings say, on the job's worker thread. One step after the writing, for all of them, instead of a change in
//! each writer and in each helper process's command line.
//!
//! What is never done: a file is never written over (a name taken by another file is "Replace" only, and the file it replaces goes to
//! the Recycle Bin, so it can come back), and an original is never removed unless its converted file is where it belongs.

use std::path::{Path, PathBuf};

use crate::settings::{ConvertClash, ConvertPlace, Settings};

/// The settings' output rule, read once on the UI thread for a job and carried to its worker.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub place: ConvertPlace,
    /// The subfolder's name ([`ConvertPlace::Subfolder`]).
    pub subfolder: String,
    /// The one folder ([`ConvertPlace::Folder`]); without one the file stays beside its original.
    pub folder: Option<PathBuf>,
    pub clash: ConvertClash,
    pub recycle_originals: bool,
    pub only_smaller: bool,
}

impl Default for Rule {
    /// What the converter did before these settings: beside the original, a number for a taken name, the original kept.
    fn default() -> Self {
        Rule { place: ConvertPlace::Beside, subfolder: String::new(), folder: None, clash: ConvertClash::Number, recycle_originals: false, only_smaller: false }
    }
}

impl Rule {
    pub fn from_settings(s: &Settings) -> Rule {
        let subfolder = match s.convert_subfolder.trim() {
            "" => crate::t!("Dönüştürülenler").to_string(),
            name => name.to_string(),
        };
        let folder = Some(s.convert_folder.trim()).filter(|f| !f.is_empty()).map(PathBuf::from);
        Rule { place: s.convert_place, subfolder, folder, clash: s.convert_clash, recycle_originals: s.convert_recycle_originals, only_smaller: s.convert_only_smaller }
    }

    /// The folders a job's results and originals are in: the originals' own and where the results go (to be read again when the job
    /// ends).
    pub fn touched_dirs(&self, sources: &[PathBuf]) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for d in sources.iter().filter_map(|s| s.parent()) {
            for dir in [d.to_path_buf(), dest_dir(d, self)] {
                if !out.contains(&dir) {
                    out.push(dir);
                }
            }
        }
        out
    }
}

/// The folder a result of a source in `source_dir` belongs in.
pub fn dest_dir(source_dir: &Path, rule: &Rule) -> PathBuf {
    match (rule.place, &rule.folder) {
        (ConvertPlace::Subfolder, _) if is_plain_name(&rule.subfolder) => source_dir.join(&rule.subfolder),
        (ConvertPlace::Folder, Some(folder)) => folder.clone(),
        _ => source_dir.to_path_buf(),
    }
}

/// A subfolder's name that stays one folder down: no path in it, nothing Windows refuses in a name.
fn is_plain_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty() && n != "." && n != ".." && !n.chars().any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')) && !n.ends_with('.')
}

/// The name a result was meant to have: `made`'s name without the " (2)" that `rf_convert::write_new` adds when a name is taken.
/// A source whose own name ends that way ("photo (2).jpg") keeps it.
pub fn intended_name(made_name: &str, source_stem: &str) -> String {
    let (stem, ext) = match made_name.rfind('.') {
        Some(i) if i > 0 => (&made_name[..i], &made_name[i..]),
        _ => (made_name, ""),
    };
    if stem == source_stem || stem.starts_with(&format!("{source_stem}-")) && !stem.ends_with(')') {
        return made_name.to_string();
    }
    if let Some(open) = stem.rfind(" (")
        && stem.ends_with(')')
        && stem[open + 2..stem.len() - 1].chars().all(|c| c.is_ascii_digit())
        && open + 2 < stem.len() - 1
    {
        return format!("{}{ext}", &stem[..open]);
    }
    made_name.to_string()
}

/// The first free name for `name` in `dir`: `name`, `name (2)`, `name (3)`… (as `rf_convert::write_new` numbers them).
pub fn numbered(dir: &Path, name: &str, taken: &dyn Fn(&Path) -> bool) -> PathBuf {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1u32..)
        .map(|n| if n == 1 { dir.join(name) } else { dir.join(format!("{stem} ({n}){ext}")) })
        .find(|p| !taken(p))
        .unwrap_or_else(|| dir.join(name))
}

/// Same file, whatever the letters' case (Windows' names).
fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str()) || a == b
}

/// `from` moved to `to` (a free name): a rename on the same drive, else a copy and the removal of `from`.
fn move_file(from: &Path, to: &Path) -> anyhow::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to).map_err(|e| anyhow::anyhow!("{}: {e}", to.display()))?;
    if let Err(e) = std::fs::remove_file(from) {
        log::warn!("convert: {} was copied to {} but could not be removed: {e}", from.display(), to.display());
    }
    Ok(())
}

/// Notes a kept result in the recent conversions (not from the tests: they must not write to the real list).
fn note(source: &Path, made: &Path) {
    if cfg!(not(test)) {
        crate::convert_recent::record(source, made);
    }
}

/// What [`finish`] did with a result.
#[derive(Debug, PartialEq)]
pub enum Finished {
    /// The result is here (perhaps where it was written).
    At(PathBuf),
    /// Not kept: its name was taken and the rule says skip.
    SkippedTaken,
    /// Not kept: a picture that came out no smaller than its original, with "only if smaller" on.
    SkippedLarger,
}

/// Takes `made`, just written for `source`, to where `rule` puts it. `picture`: the result is a picture (only those are measured
/// for "only if smaller"). Blocking: call it on the job's worker thread. The original is not touched here ([`recycle_original`]).
pub fn finish(source: &Path, made: &Path, rule: &Rule, picture: bool) -> anyhow::Result<Finished> {
    if rule.only_smaller && picture {
        let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();
        if let (Some(new), Some(old)) = (size(made), size(source))
            && new >= old
        {
            let _ = std::fs::remove_file(made);
            return Ok(Finished::SkippedLarger);
        }
    }
    let Some(source_dir) = source.parent() else { return Ok(Finished::At(made.to_path_buf())) };
    let Some(made_name) = made.file_name().map(|n| n.to_string_lossy().into_owned()) else { return Ok(Finished::At(made.to_path_buf())) };
    let source_stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = dest_dir(source_dir, rule);
    let name = intended_name(&made_name, &source_stem);
    let wanted = dir.join(&name);
    let beside = made.parent().is_some_and(|d| same_path(d, &dir));
    // nothing to do: written where it belongs under the name it was meant to have
    if beside && same_path(made, &wanted) {
        return Ok(Finished::At(made.to_path_buf()));
    }
    std::fs::create_dir_all(&dir).map_err(|e| anyhow::anyhow!("{}: {e}", dir.display()))?;
    let taken_by_other = |p: &Path| p.exists() && !same_path(p, made);
    let to = match rule.clash {
        // (beside, the writer has numbered it already)
        ConvertClash::Number if beside => return Ok(Finished::At(made.to_path_buf())),
        ConvertClash::Number => numbered(&dir, &name, &taken_by_other),
        ConvertClash::Skip if taken_by_other(&wanted) => {
            let _ = std::fs::remove_file(made);
            return Ok(Finished::SkippedTaken);
        }
        ConvertClash::Skip => wanted,
        ConvertClash::Replace => {
            if taken_by_other(&wanted) {
                // (to the Recycle Bin, so a wrong choice can be taken back)
                rf_win::fileops::delete(std::slice::from_ref(&wanted), false)?;
                if wanted.exists() {
                    anyhow::bail!("{} could not be moved to the Recycle Bin", wanted.display());
                }
            }
            wanted
        }
    };
    if same_path(&to, made) {
        return Ok(Finished::At(made.to_path_buf()));
    }
    move_file(made, &to)?;
    Ok(Finished::At(to))
}

/// With "send originals to the Recycle Bin" on: `source` goes there once every result of it was kept (`kept`). A result that took
/// the original's own place ("Replace" into the same name) leaves nothing to recycle. Blocking. An original that cannot be
/// recycled stays; the result is not undone for it.
pub fn recycle_original(source: &Path, kept: &[PathBuf], rule: &Rule) {
    if !rule.recycle_originals || kept.is_empty() || kept.iter().any(|k| same_path(k, source)) || !source.is_file() {
        return;
    }
    if let Err(e) = rf_win::fileops::delete(&[source.to_path_buf()], false) {
        log::warn!("convert: {} could not be moved to the Recycle Bin: {e:#}", source.display());
    }
}

/// [`finish`] then [`recycle_original`] for a source with one result: what a family's job runs on each file it converted. Gives the
/// file where it is now, `None` when the rule left it out, or the error.
pub fn finish_one(source: &Path, made: anyhow::Result<PathBuf>, rule: &Rule, picture: bool) -> anyhow::Result<Option<PathBuf>> {
    match finish(source, &made?, rule, picture)? {
        Finished::At(p) => {
            note(source, &p);
            recycle_original(source, std::slice::from_ref(&p), rule);
            Ok(Some(p))
        }
        Finished::SkippedTaken | Finished::SkippedLarger => Ok(None),
    }
}

/// [`finish`] alone, for the picture tools (a new size, a turned copy, pictures joined): the result goes where the rule puts it,
/// but the original always stays and nothing is measured, as these are made beside it, not instead of it. An empty path when the
/// rule left the result out.
pub fn place_only(source: &Path, made: anyhow::Result<PathBuf>, rule: &Rule) -> anyhow::Result<PathBuf> {
    Ok(match finish(source, &made?, rule, false)? {
        Finished::At(p) => {
            note(source, &p);
            p
        }
        Finished::SkippedTaken | Finished::SkippedLarger => PathBuf::new(),
    })
}

/// [`finish`] for a source with several results (a workbook's sheets, a document and its pictures), then the original to the Recycle
/// Bin once all were kept. Gives the files kept.
pub fn finish_many(source: &Path, made: &[PathBuf], rule: &Rule, picture: bool) -> anyhow::Result<Vec<PathBuf>> {
    let mut kept = Vec::new();
    for m in made {
        if let Finished::At(p) = finish(source, m, rule, picture)? {
            note(source, &p);
            kept.push(p);
        }
    }
    if kept.len() == made.len() {
        recycle_original(source, &kept, rule);
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(place: ConvertPlace, clash: ConvertClash) -> Rule {
        Rule { place, subfolder: "Converted".into(), folder: None, clash, recycle_originals: false, only_smaller: false }
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dsx-convert-output-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_number_a_taken_name_got_is_taken_off_and_a_name_of_its_own_stays() {
        assert_eq!(intended_name("photo (2).png", "photo"), "photo.png");
        assert_eq!(intended_name("photo (13).png", "photo"), "photo.png");
        assert_eq!(intended_name("photo.png", "photo"), "photo.png");
        // the source itself was called so
        assert_eq!(intended_name("photo (2).png", "photo (2)"), "photo (2).png");
        // not a number the writer adds
        assert_eq!(intended_name("photo (draft).png", "photo"), "photo (draft).png");
        assert_eq!(intended_name("photo ().png", "photo"), "photo ().png");
        // a PDF's pages and a workbook's sheets keep their own part
        assert_eq!(intended_name("report-Sheet1.csv", "report"), "report-Sheet1.csv");
    }

    #[test]
    fn the_destination_follows_the_place_and_a_bad_subfolder_stays_beside() {
        let src = Path::new(r"C:\pics");
        assert_eq!(dest_dir(src, &rule(ConvertPlace::Beside, ConvertClash::Number)), PathBuf::from(r"C:\pics"));
        assert_eq!(dest_dir(src, &rule(ConvertPlace::Subfolder, ConvertClash::Number)), PathBuf::from(r"C:\pics\Converted"));
        let mut r = rule(ConvertPlace::Subfolder, ConvertClash::Number);
        r.subfolder = r"..\elsewhere".into();
        assert_eq!(dest_dir(src, &r), PathBuf::from(r"C:\pics"), "a path never climbs out");
        let mut f = rule(ConvertPlace::Folder, ConvertClash::Number);
        assert_eq!(dest_dir(src, &f), PathBuf::from(r"C:\pics"), "no folder chosen yet: beside");
        f.folder = Some(PathBuf::from(r"D:\out"));
        assert_eq!(dest_dir(src, &f), PathBuf::from(r"D:\out"));
    }

    #[test]
    fn numbering_skips_the_taken_names() {
        let taken = [PathBuf::from(r"C:\o\a.png"), PathBuf::from(r"C:\o\a (2).png")];
        let p = numbered(Path::new(r"C:\o"), "a.png", &|p| taken.iter().any(|t| t == p));
        assert_eq!(p, PathBuf::from(r"C:\o\a (3).png"));
    }

    #[test]
    fn a_result_moves_into_the_subfolder_and_a_taken_name_follows_the_rule() {
        let d = scratch("move");
        let src = d.join("a.jpg");
        std::fs::write(&src, b"original").unwrap();
        // number: the first gets the name, the second a number
        let made = d.join("a.png");
        std::fs::write(&made, b"one").unwrap();
        let r = rule(ConvertPlace::Subfolder, ConvertClash::Number);
        assert_eq!(finish(&src, &made, &r, true).unwrap(), Finished::At(d.join("Converted").join("a.png")));
        assert!(!made.exists());
        std::fs::write(&made, b"two").unwrap();
        assert_eq!(finish(&src, &made, &r, true).unwrap(), Finished::At(d.join("Converted").join("a (2).png")));
        // skip: the new one is dropped, the old one stays
        std::fs::write(&made, b"three").unwrap();
        assert_eq!(finish(&src, &made, &rule(ConvertPlace::Subfolder, ConvertClash::Skip), true).unwrap(), Finished::SkippedTaken);
        assert!(!made.exists());
        assert_eq!(std::fs::read(d.join("Converted").join("a.png")).unwrap(), b"one");
        assert_eq!(std::fs::read(&src).unwrap(), b"original", "the original is never touched here");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn beside_with_skip_drops_a_result_the_writer_had_to_number() {
        let d = scratch("beside-skip");
        let src = d.join("a.jpg");
        std::fs::write(&src, b"original").unwrap();
        std::fs::write(d.join("a.png"), b"older").unwrap();
        let made = d.join("a (2).png");
        std::fs::write(&made, b"new").unwrap();
        assert_eq!(finish(&src, &made, &rule(ConvertPlace::Beside, ConvertClash::Skip), true).unwrap(), Finished::SkippedTaken);
        assert!(!made.exists());
        // and with number it stays as the writer named it
        std::fs::write(&made, b"new").unwrap();
        assert_eq!(finish(&src, &made, &rule(ConvertPlace::Beside, ConvertClash::Number), true).unwrap(), Finished::At(made.clone()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_if_smaller_drops_a_picture_that_grew_and_keeps_one_that_shrank() {
        let d = scratch("smaller");
        let src = d.join("a.jpg");
        std::fs::write(&src, vec![0u8; 100]).unwrap();
        let mut r = rule(ConvertPlace::Beside, ConvertClash::Number);
        r.only_smaller = true;
        let big = d.join("a.png");
        std::fs::write(&big, vec![0u8; 300]).unwrap();
        assert_eq!(finish(&src, &big, &r, true).unwrap(), Finished::SkippedLarger);
        assert!(!big.exists());
        let small = d.join("a.webp");
        std::fs::write(&small, vec![0u8; 40]).unwrap();
        assert_eq!(finish(&src, &small, &r, true).unwrap(), Finished::At(small.clone()));
        // (only pictures are measured)
        let song = d.join("a.flac");
        std::fs::write(&song, vec![0u8; 300]).unwrap();
        assert_eq!(finish(&src, &song, &r, false).unwrap(), Finished::At(song.clone()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_default_rule_changes_nothing() {
        let d = scratch("default");
        let src = d.join("a.jpg");
        std::fs::write(&src, b"original").unwrap();
        let made = d.join("a.png");
        std::fs::write(&made, b"new").unwrap();
        assert_eq!(finish_one(&src, Ok(made.clone()), &Rule::default(), true).unwrap(), Some(made.clone()));
        assert!(src.is_file() && made.is_file());
        let _ = std::fs::remove_dir_all(&d);
    }
}
