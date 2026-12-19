//! The image compressor (the owner, 2026-12-19, after the features of DS Compression; written anew here, none of its code): a picture
//! written again smaller, next to the original and never over it. A level picks the quality; a target size ("under 500 KB") finds
//! the best quality that fits, and makes the picture smaller on its sides only when even the lowest quality does not fit.

use anyhow::Context;

use crate::{Metadata, Picture, PictureFormat, PictureOptions, encode_picture_with};

/// How hard a picture is compressed when no target size is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// The smallest file that still looks good on a phone.
    Smallest,
    /// Clearly smaller, hard to tell from the original.
    Balanced,
    /// Smaller, and as close to the original as compressing allows.
    Best,
}

impl Level {
    pub fn quality(self) -> u8 {
        match self {
            Level::Smallest => 60,
            Level::Balanced => 75,
            Level::Best => 85,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CompressOptions {
    pub level: Level,
    /// The format of the result; `None`: the source's own where that is one we write well, else JPEG ([`format_for`]).
    pub format: Option<PictureFormat>,
    /// The longest side of the result; a smaller picture is left its size.
    pub max_side: Option<u32>,
    /// The most bytes the result may have; the quality (and, when it must, the size) is found to fit.
    pub target_bytes: Option<u64>,
    pub metadata: Metadata,
    /// The box the result must fit in, width and height (0: no limit that way), the picture's sides kept in proportion; asked
    /// for by "Custom size" (the owner, 2026-12-19). A smaller picture is left its size.
    pub fit: Option<(u32, u32)>,
}

impl Default for CompressOptions {
    fn default() -> Self {
        Self { level: Level::Balanced, format: None, max_side: None, target_bytes: None, metadata: Metadata::Remove, fit: None }
    }
}

/// The lowest and highest quality a target size is looked for between (below 30 a photo shows its blocks; above 92 it only grows).
const MIN_QUALITY: u8 = 30;
const MAX_QUALITY: u8 = 92;
/// A picture is never made smaller than this on its longest side to reach a target size.
const MIN_SIDE: u32 = 640;

/// The format a compressed copy of a file with extension `ext` is written in.
pub fn format_for(ext: &str, asked: Option<PictureFormat>) -> PictureFormat {
    if let Some(f) = asked {
        return f;
    }
    match ext.to_ascii_lowercase().as_str() {
        "png" => PictureFormat::Png,
        "webp" => PictureFormat::Webp,
        "avif" => PictureFormat::Avif,
        // (JPEG, and what phones and websites cannot all open or what is big by nature: HEIC, camera RAW, TIFF, BMP)
        _ => PictureFormat::Jpeg,
    }
}

/// The compressed copy was not smaller than the original, so none was kept.
#[derive(Debug)]
pub struct AlreadySmall;

impl std::fmt::Display for AlreadySmall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("already as small as it gets")
    }
}

impl std::error::Error for AlreadySmall {}

/// `picture` made at most `side` on its longest side (as it is when it is smaller).
fn sized(picture: Picture<'_>, side: u32) -> anyhow::Result<Option<(u32, u32, Vec<u8>)>> {
    let long = picture.width.max(picture.height);
    if side >= long {
        return Ok(None);
    }
    let scale = |v: u32| ((v as u64 * side as u64 + long as u64 / 2) / long as u64).max(1) as u32;
    let (w, h) = (scale(picture.width), scale(picture.height));
    let src = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.to_vec()).context("the picture's data does not fit its size")?;
    Ok(Some((w, h, image::imageops::resize(&src, w, h, image::imageops::FilterType::CatmullRom).into_raw())))
}

/// The longest side a `width` x `height` picture has once it fits in `fit` (0 on a side: no limit there); `None` without a box.
pub fn fit_side(width: u32, height: u32, fit: Option<(u32, u32)>) -> Option<u32> {
    let (fw, fh) = fit?;
    let ratio = |limit: u32, have: u32| if limit == 0 || have == 0 { 1.0 } else { limit as f64 / have as f64 };
    let scale = ratio(fw, width).min(ratio(fh, height)).min(1.0);
    Some(((width.max(height) as f64 * scale).round() as u32).max(1))
}

/// A size the user typed: "500", "500 KB", "1.5 MB", "800k" (a bare number is kilobytes). `None` when it is no size.
pub fn parse_size(text: &str) -> Option<u64> {
    let t = text.trim().to_ascii_lowercase().replace(',', ".");
    let split = t.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let n: f64 = num.parse().ok().filter(|n: &f64| *n > 0.0)?;
    let mul = match unit.trim() {
        "" | "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "b" | "byte" | "bytes" => 1.0,
        _ => return None,
    };
    let bytes = (n * mul).round() as u64;
    (bytes >= 1024).then_some(bytes)
}

/// A box the user typed: "1920x1080", "1920 × 1080", "1920*1080", "1920" (width only), "x1080" (height only). `Some(None)` for
/// nothing typed (the size stays), `None` when it cannot be read.
pub fn parse_box(text: &str) -> Option<Option<(u32, u32)>> {
    let t = text.trim().to_ascii_lowercase().replace(['×', '*', 'X'], "x").replace("px", "");
    if t.is_empty() {
        return Some(None);
    }
    let side = |s: &str| -> Option<u32> {
        let s = s.trim();
        if s.is_empty() { Some(0) } else { s.parse::<u32>().ok().filter(|v| (16..=65_000).contains(v)) }
    };
    let (w, h) = match t.split_once('x') {
        Some((w, h)) => (side(w)?, side(h)?),
        None => (side(&t)?, 0),
    };
    (w > 0 || h > 0).then_some(Some((w, h)))
}

/// `picture` compressed as `format` by `options`; `exif` is the source's note made ready (`prepare_exif`), for the formats that hold one.
pub fn compress(picture: Picture<'_>, format: PictureFormat, options: &CompressOptions, exif: Option<&[u8]>) -> anyhow::Result<Vec<u8>> {
    picture.check()?;
    let long = picture.width.max(picture.height);
    let mut side = options.max_side.map_or(long, |m| m.clamp(1, long));
    if let Some(box_side) = fit_side(picture.width, picture.height, options.fit) {
        side = side.min(box_side);
    }
    let mut smallest: Option<Vec<u8>>;
    loop {
        // (made the size once, then encoded at as many qualities as it takes)
        let resized = sized(picture, side)?;
        let at = match &resized {
            Some((w, h, rgba)) => Picture { width: *w, height: *h, rgba },
            None => picture,
        };
        let encode = |quality: u8| {
            let o = PictureOptions { quality, max_side: None, metadata: options.metadata, first_frame_only: true, ..PictureOptions::default() };
            encode_picture_with(at, format, &o, exif)
        };
        let Some(target) = options.target_bytes else { return encode(options.level.quality()) };
        if !format.lossy() {
            // (PNG and the like have no quality: only the size can bring them under the target)
            let bytes = encode(100)?;
            if bytes.len() as u64 <= target {
                return Ok(bytes);
            }
            smallest = Some(bytes);
        } else {
            let lowest = encode(MIN_QUALITY)?;
            if lowest.len() as u64 <= target {
                // the highest quality that still fits, by halving: about six encodes
                let (mut lo, mut hi, mut best) = (MIN_QUALITY, MAX_QUALITY, lowest);
                while lo < hi {
                    let mid = (lo + hi).div_ceil(2);
                    let bytes = encode(mid)?;
                    if bytes.len() as u64 <= target {
                        lo = mid;
                        best = bytes;
                    } else {
                        hi = mid - 1;
                    }
                }
                return Ok(best);
            }
            smallest = Some(lowest);
        }
        if side <= MIN_SIDE.min(long) {
            // (as small as it may be made: the smallest there was, over the target)
            return smallest.context("nothing was encoded");
        }
        side = ((side as f32 * 0.8) as u32).max(MIN_SIDE.min(long));
    }
}

#[cfg(test)]
mod tests {
    use super::{CompressOptions, Level, compress, fit_side, format_for};

    #[test]
    fn typed_sizes_and_boxes_are_read() {
        use super::{parse_box, parse_size};
        assert_eq!(parse_size("500"), Some(500 * 1024));
        assert_eq!(parse_size(" 500 KB "), Some(500 * 1024));
        assert_eq!(parse_size("1.5 MB"), Some(1536 * 1024));
        assert_eq!(parse_size("2,5mb"), Some(2560 * 1024));
        assert_eq!(parse_size("800k"), Some(800 * 1024));
        assert_eq!(parse_size(""), None);
        assert_eq!(parse_size("abc"), None);
        assert_eq!(parse_size("0"), None);
        assert_eq!(parse_box(""), Some(None));
        assert_eq!(parse_box("1920x1080"), Some(Some((1920, 1080))));
        assert_eq!(parse_box("1920 × 1080"), Some(Some((1920, 1080))));
        assert_eq!(parse_box("1280"), Some(Some((1280, 0))));
        assert_eq!(parse_box("x720"), Some(Some((0, 720))));
        assert_eq!(parse_box("800px"), Some(Some((800, 0))));
        assert_eq!(parse_box("big"), None);
        assert_eq!(parse_box("5x5"), None);
    }

    #[test]
    fn a_box_keeps_the_sides_in_proportion() {
        assert_eq!(fit_side(4000, 2000, None), None);
        assert_eq!(fit_side(4000, 2000, Some((1000, 0))), Some(1000));
        assert_eq!(fit_side(4000, 2000, Some((0, 500))), Some(1000));
        assert_eq!(fit_side(4000, 2000, Some((1920, 1080))), Some(1920));
        assert_eq!(fit_side(2000, 4000, Some((1920, 1080))), Some(1080));
        // a picture smaller than the box keeps its size
        assert_eq!(fit_side(800, 600, Some((1920, 1080))), Some(800));
    }
    use crate::{Picture, PictureFormat};

    /// A noisy picture (noise compresses badly, as a photo does).
    fn noisy(w: u32, h: u32) -> Vec<u8> {
        let mut seed = 0x2545_f491u32;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for i in 0..w * h {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let base = ((i % w) * 255 / w) as u8;
            out.extend_from_slice(&[base, base.wrapping_add((seed & 0x3f) as u8), (seed >> 8) as u8 & 0x7f, 255]);
        }
        out
    }

    #[test]
    fn a_target_size_is_met_and_the_levels_order_the_sizes() {
        let rgba = noisy(1600, 1200);
        let picture = Picture { width: 1600, height: 1200, rgba: &rgba };
        let size = |level| compress(picture, PictureFormat::Jpeg, &CompressOptions { level, ..Default::default() }, None).unwrap().len();
        assert!(size(Level::Smallest) < size(Level::Balanced));
        assert!(size(Level::Balanced) < size(Level::Best));

        for target in [60_000u64, 150_000] {
            let bytes = compress(picture, PictureFormat::Jpeg, &CompressOptions { target_bytes: Some(target), ..Default::default() }, None).unwrap();
            assert!(bytes.len() as u64 <= target, "{} > {target}", bytes.len());
            assert!(image::load_from_memory(&bytes).is_ok());
        }
        // a longest side is kept to
        let small = compress(picture, PictureFormat::Jpeg, &CompressOptions { max_side: Some(800), ..Default::default() }, None).unwrap();
        let img = image::load_from_memory(&small).unwrap();
        assert_eq!((img.width(), img.height()), (800, 600));
    }

    #[test]
    fn the_result_keeps_a_format_we_write_well() {
        assert_eq!(format_for("JPG", None), PictureFormat::Jpeg);
        assert_eq!(format_for("png", None), PictureFormat::Png);
        assert_eq!(format_for("webp", None), PictureFormat::Webp);
        assert_eq!(format_for("heic", None), PictureFormat::Jpeg);
        assert_eq!(format_for("cr2", None), PictureFormat::Jpeg);
        assert_eq!(format_for("png", Some(PictureFormat::Webp)), PictureFormat::Webp);
    }
}
