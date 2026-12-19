//! The PDF tools (the owner, 2026-12-19): merge PDFs into one, split one into a file a page, turn its pages, and compress it.
//! The pages are copied as they are (lopdf), so text stays text and stays selectable: nothing is redrawn as a picture. Every tool
//! writes a new file next to the source and never changes the source itself.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use lopdf::{Dictionary, Document, Object, ObjectId, SaveOptions};

/// A free file name in `dir`: "stem.pdf", else "stem (2).pdf", "stem (3).pdf"... (an existing file is never written over).
pub fn free_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2u32..)
        .map(|n| dir.join(format!("{stem} ({n}).{ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

fn open(path: &Path) -> Result<Document> {
    let doc = Document::load(path).with_context(|| format!("{}", path.display()))?;
    // (a password-protected PDF would come out broken or unprotected: neither is acceptable)
    if doc.is_encrypted() {
        bail!("password-protected PDF");
    }
    if doc.get_pages().is_empty() {
        bail!("no pages");
    }
    Ok(doc)
}

/// Saves `doc` to `out`; a half-written file is removed when saving fails.
fn save(doc: &mut Document, out: &Path, small: bool) -> Result<()> {
    let result = (|| -> Result<()> {
        let mut file = std::io::BufWriter::new(std::fs::File::create(out)?);
        if small {
            let options = SaveOptions::builder().use_object_streams(true).use_xref_streams(true).compression_level(9).build();
            doc.save_with_options(&mut file, options)?;
        } else {
            doc.save_to(&mut file)?;
        }
        use std::io::Write as _;
        file.flush()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(out);
    }
    result
}

/// A page attribute the page may take from the page tree above it (MediaBox, CropBox, Resources, Rotate).
fn inherited(doc: &Document, page: ObjectId, key: &[u8]) -> Option<Object> {
    let mut current = page;
    let mut seen = HashSet::new();
    while seen.insert(current) {
        let node = doc.get_dictionary(current).ok()?;
        if let Ok(value) = node.get(key) {
            match doc.dereference(value) {
                Ok((_, Object::Null)) | Err(_) => {}
                Ok(_) => return Some(value.clone()),
            }
        }
        current = node.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

/// The page's dictionary with what it inherits written into it, so it stays the same page under another page tree.
fn standalone_page(doc: &Document, page: ObjectId) -> Result<Dictionary> {
    let mut dict = doc.get_dictionary(page)?.clone();
    let media = inherited(doc, page, b"MediaBox").unwrap_or_else(|| Object::Array(vec![Object::Integer(0), Object::Integer(0), Object::Integer(595), Object::Integer(842)]));
    let crop = inherited(doc, page, b"CropBox").unwrap_or_else(|| media.clone());
    dict.set("MediaBox", media);
    dict.set("CropBox", crop);
    dict.set("Resources", inherited(doc, page, b"Resources").unwrap_or_else(|| Object::Dictionary(Dictionary::new())));
    dict.set("Rotate", inherited(doc, page, b"Rotate").unwrap_or(Object::Integer(0)));
    Ok(dict)
}

/// A new document made of `pages` (each page's dictionary under its id) and every other object of `objects`, with a fresh page
/// tree and catalog. The old catalogs, page trees and outlines are left out (they point at pages of the old files).
fn assemble(mut objects: BTreeMap<ObjectId, Object>, pages: Vec<(ObjectId, Dictionary)>, mut next_id: u32) -> Document {
    let mut doc = Document::with_version("1.5");
    let pages_id = (next_id, 0);
    let catalog_id = (next_id + 1, 0);
    next_id += 2;
    let page_ids: HashSet<ObjectId> = pages.iter().map(|(id, _)| *id).collect();
    for (id, object) in std::mem::take(&mut objects) {
        if page_ids.contains(&id) {
            continue;
        }
        match object.type_name().unwrap_or(b"") {
            b"Catalog" | b"Pages" | b"Outlines" | b"Outline" => {}
            _ => {
                doc.objects.insert(id, object);
            }
        }
    }
    let mut kids = Vec::with_capacity(pages.len());
    let count = pages.len() as i64;
    for (id, mut dict) in pages {
        dict.set("Parent", Object::Reference(pages_id));
        doc.objects.insert(id, Object::Dictionary(dict));
        kids.push(Object::Reference(id));
    }
    let mut tree = Dictionary::new();
    tree.set("Type", "Pages");
    tree.set("Kids", kids);
    tree.set("Count", count);
    doc.objects.insert(pages_id, Object::Dictionary(tree));
    let mut catalog = Dictionary::new();
    catalog.set("Type", "Catalog");
    catalog.set("Pages", Object::Reference(pages_id));
    doc.objects.insert(catalog_id, Object::Dictionary(catalog));
    doc.trailer.set("Root", Object::Reference(catalog_id));
    doc.max_id = next_id;
    // (what only the old catalogs and page trees used goes)
    doc.prune_objects();
    doc
}

/// The PDFs `sources`, in this order, as one PDF at `out`. Returns the number of pages.
pub fn merge(sources: &[PathBuf], out: &Path, cancelled: &dyn Fn() -> bool, progress: &dyn Fn(u32, u32, &str)) -> Result<usize> {
    let mut next_id = 1;
    let mut objects = BTreeMap::new();
    let mut pages = Vec::new();
    for (i, path) in sources.iter().enumerate() {
        if cancelled() {
            bail!("cancelled");
        }
        progress(i as u32, sources.len() as u32, &path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        let mut doc = open(path)?;
        // (inherited attributes are written into the pages before the ids change, so no reference can point at a wrong object)
        for id in doc.get_pages().into_values() {
            let page = standalone_page(&doc, id)?;
            doc.objects.insert(id, Object::Dictionary(page));
        }
        doc.renumber_objects_with(next_id);
        next_id = doc.max_id + 1;
        for id in doc.get_pages().into_values() {
            pages.push((id, doc.get_dictionary(id)?.clone()));
        }
        objects.extend(doc.objects);
    }
    let n = pages.len();
    let mut merged = assemble(objects, pages, next_id);
    merged.compress();
    save(&mut merged, out, false)?;
    Ok(n)
}

/// Every page of `source` as its own PDF in `dir`: "name - 1.pdf", "name - 2.pdf"... Returns the files written.
pub fn split(source: &Path, dir: &Path, cancelled: &dyn Fn() -> bool, progress: &dyn Fn(u32, u32, &str)) -> Result<Vec<PathBuf>> {
    let doc = open(source)?;
    let stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "PDF".into());
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let mut written = Vec::new();
    for (number, id) in pages {
        if cancelled() {
            break;
        }
        progress(number - 1, total, &format!("{stem} - {number}"));
        let page = standalone_page(&doc, id)?;
        let mut one = assemble(doc.objects.clone(), vec![(id, page)], doc.max_id + 1);
        let out = free_path(dir, &format!("{stem} - {number}"), "pdf");
        save(&mut one, &out, false)?;
        written.push(out);
    }
    Ok(written)
}

/// `source` with every page turned by `degrees` (a multiple of 90; positive is clockwise), at `out`.
pub fn rotate(source: &Path, out: &Path, degrees: i64) -> Result<()> {
    if degrees % 90 != 0 {
        bail!("not a multiple of 90");
    }
    let mut doc = open(source)?;
    for id in doc.get_pages().into_values() {
        let now = inherited(&doc, id, b"Rotate").and_then(|o| o.as_i64().ok()).unwrap_or(0);
        doc.get_dictionary_mut(id)?.set("Rotate", (now + degrees).rem_euclid(360));
    }
    save(&mut doc, out, false)
}

/// `source` written again as small as lopdf can make it without touching what it shows: every stream deflated at the highest
/// level, objects nobody uses dropped, objects packed into object streams. Returns the sizes before and after; when that is not
/// smaller, nothing is kept (`None`).
pub fn compress(source: &Path, out: &Path) -> Result<Option<(u64, u64)>> {
    let before = std::fs::metadata(source)?.len();
    let mut doc = open(source)?;
    doc.compress();
    doc.prune_objects();
    save(&mut doc, out, true)?;
    let after = std::fs::metadata(out)?.len();
    if after >= before {
        let _ = std::fs::remove_file(out);
        return Ok(None);
    }
    Ok(Some((before, after)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use lopdf::{Dictionary, Document, Object, Stream};

    use super::{compress, free_path, merge, rotate, split};

    /// A PDF of `pages` pages, each with its number written on it.
    fn sample(path: &Path, pages: u32) {
        let mut doc = Document::with_version("1.5");
        let tree_id = doc.new_object_id();
        let mut kids = Vec::new();
        for n in 1..=pages {
            let content = doc.add_object(Stream::new(Dictionary::new(), format!("BT /F1 24 Tf 100 700 Td (Page {n} {}) Tj ET", "x".repeat(400)).into_bytes()));
            let mut page = Dictionary::new();
            page.set("Type", "Page");
            page.set("Parent", Object::Reference(tree_id));
            page.set("Contents", Object::Reference(content));
            kids.push(Object::Reference(doc.add_object(Object::Dictionary(page))));
        }
        let mut tree = Dictionary::new();
        tree.set("Type", "Pages");
        tree.set("Count", pages as i64);
        tree.set("Kids", kids);
        tree.set("MediaBox", Object::Array(vec![Object::Integer(0), Object::Integer(0), Object::Integer(595), Object::Integer(842)]));
        tree.set("Rotate", Object::Integer(90));
        doc.objects.insert(tree_id, Object::Dictionary(tree));
        let mut catalog = Dictionary::new();
        catalog.set("Type", "Catalog");
        catalog.set("Pages", Object::Reference(tree_id));
        let catalog_id = doc.add_object(Object::Dictionary(catalog));
        doc.trailer.set("Root", Object::Reference(catalog_id));
        doc.save(path).unwrap();
    }

    fn page_texts(path: &Path) -> Vec<String> {
        let doc = Document::load(path).unwrap();
        doc.get_pages()
            .into_values()
            .map(|id| {
                let content = doc.get_page_content(id);
                String::from_utf8_lossy(&content).split('(').nth(1).unwrap_or("").split(' ').take(2).collect::<Vec<_>>().join(" ")
            })
            .collect()
    }

    #[test]
    fn merge_split_rotate_and_compress_keep_the_pages() {
        let dir = std::env::temp_dir().join(format!("dsx-pdf-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.pdf"), dir.join("b.pdf"));
        sample(&a, 2);
        sample(&b, 3);

        let merged = free_path(&dir, "merged", "pdf");
        assert_eq!(merge(&[a.clone(), b.clone()], &merged, &|| false, &|_, _, _| {}).unwrap(), 5);
        assert_eq!(page_texts(&merged), ["Page 1", "Page 2", "Page 1", "Page 2", "Page 3"]);
        // (the inherited turn and page size came along)
        let doc = Document::load(&merged).unwrap();
        let first = doc.get_dictionary(doc.get_pages()[&1]).unwrap();
        assert_eq!(first.get(b"Rotate").unwrap().as_i64().unwrap(), 90);
        assert!(first.get(b"MediaBox").is_ok());

        let parts = split(&b, &dir, &|| false, &|_, _, _| {}).unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(page_texts(&parts[2]), ["Page 3"]);
        assert_eq!(parts[0].file_name().unwrap(), "b - 1.pdf");

        let turned = dir.join("turned.pdf");
        rotate(&a, &turned, 90).unwrap();
        let doc = Document::load(&turned).unwrap();
        assert!(doc.get_pages().into_values().all(|id| doc.get_dictionary(id).unwrap().get(b"Rotate").unwrap().as_i64().unwrap() == 180));

        let small = dir.join("small.pdf");
        let (before, after) = compress(&a, &small).unwrap().expect("the uncompressed text streams shrink");
        assert!(after < before);
        assert_eq!(page_texts(&small), ["Page 1", "Page 2"]);

        // the sources were not changed, and no name was taken twice
        assert_eq!(page_texts(&a), ["Page 1", "Page 2"]);
        assert_eq!(free_path(&dir, "a", "pdf").file_name().unwrap(), "a (2).pdf");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
