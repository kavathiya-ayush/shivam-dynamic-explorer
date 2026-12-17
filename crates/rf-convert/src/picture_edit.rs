//! The picture tools of the converter (Filee's "resize, crop, rotate, compress, merge", for the converter of our own, 2026-12-17):
//! a decoded picture turned, flipped, cropped to a ratio around its middle and brought to a size; written to fit a number of bytes;
//! several pictures joined into one. Pure Rust on 8-bit RGBA, the `image` crate's own resizing: what decodes the file and where the
//! result goes is the caller's (`rf_win::convert`).

use anyhow::{Context, ensure};

use crate::{Picture, PictureFormat, PictureOptions, encode_picture};

/// What is done to a picture, in this order: turned, flipped, cropped to `ratio`, brought to `size`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Edit {
    /// Degrees clockwise: 0, 90, 180 or 270 (anything else is 0).
    pub turn: u16,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Width to height ("16:9"): the largest such part of the picture, around its middle.
    pub ratio: Option<(u32, u32)>,
    /// Both sides: exactly this size, cropped around the middle to its ratio first (a post for a site). Height 0: the longest side
    /// at most this, the picture's own ratio (never made bigger).
    pub size: Option<(u32, u32)>,
}

/// A decoded picture that owns its pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Rgba {
    fn image(self) -> anyhow::Result<image::RgbaImage> {
        image::RgbaImage::from_raw(self.width, self.height, self.data).context("the picture's data does not fit its size")
    }

    fn of(img: image::RgbaImage) -> Rgba {
        Rgba { width: img.width(), height: img.height(), data: img.into_raw() }
    }

    pub fn picture(&self) -> Picture<'_> {
        Picture { width: self.width, height: self.height, rgba: &self.data }
    }
}

/// The part of a `w` x `h` picture of ratio `rw`:`rh`, as large as fits, around the middle: (left, top, width, height).
pub fn crop_box(w: u32, h: u32, rw: u32, rh: u32) -> (u32, u32, u32, u32) {
    if rw == 0 || rh == 0 || w == 0 || h == 0 {
        return (0, 0, w, h);
    }
    // the widest part of the full height, or the full width and a lower part
    let wide = (h as u64 * rw as u64 / rh as u64) as u32;
    let (cw, ch) = if wide <= w { (wide.max(1), h) } else { (w, ((w as u64 * rh as u64 / rw as u64) as u32).max(1)) };
    ((w - cw) / 2, (h - ch) / 2, cw, ch)
}

/// `picture` with `edit` done to it.
pub fn apply(picture: Rgba, edit: &Edit) -> anyhow::Result<Rgba> {
    use image::imageops;
    ensure!(picture.width > 0 && picture.height > 0, "the picture is empty");
    let mut img = picture.image()?;
    img = match edit.turn {
        90 => imageops::rotate90(&img),
        180 => imageops::rotate180(&img),
        270 => imageops::rotate270(&img),
        _ => img,
    };
    if edit.flip_h {
        imageops::flip_horizontal_in_place(&mut img);
    }
    if edit.flip_v {
        imageops::flip_vertical_in_place(&mut img);
    }
    // an exact size crops to its own ratio, unless a ratio was asked for
    let ratio = edit.ratio.or(edit.size.filter(|&(w, h)| w > 0 && h > 0));
    if let Some((rw, rh)) = ratio {
        let (x, y, cw, ch) = crop_box(img.width(), img.height(), rw, rh);
        if (cw, ch) != img.dimensions() {
            img = imageops::crop_imm(&img, x, y, cw, ch).to_image();
        }
    }
    match edit.size {
        Some((w, h)) if w > 0 && h > 0 && (w, h) != img.dimensions() => img = imageops::resize(&img, w, h, imageops::FilterType::CatmullRom),
        Some((long, 0)) if long > 0 && img.width().max(img.height()) > long => {
            let (w, h) = crate::fitted(img.width(), img.height(), long);
            img = imageops::resize(&img, w, h, imageops::FilterType::CatmullRom);
        }
        _ => {}
    }
    Ok(Rgba::of(img))
}

/// `picture` written as `format` in at most `max_bytes`: the highest quality that fits (lossy formats), then smaller and smaller
/// sides until it fits. Gives the bytes, or an error when even a small picture is too large (a very small target).
pub fn encode_within(picture: Picture<'_>, format: PictureFormat, options: &PictureOptions, max_bytes: u64) -> anyhow::Result<Vec<u8>> {
    // (below this a photo is mostly blocks; making it smaller keeps more of it)
    const LOWEST: u8 = 30;
    let mut long = picture.width.max(picture.height);
    for _ in 0..12 {
        let at = |quality: u8| encode_picture(picture, format, &PictureOptions { quality, max_side: Some(long), ..*options });
        if format.lossy() {
            let top = options.quality.clamp(LOWEST, 100);
            let best = at(top)?;
            if best.len() as u64 <= max_bytes {
                return Ok(best);
            }
            // the highest quality between LOWEST and top that fits
            let (mut lo, mut hi, mut found) = (LOWEST, top - 1, None);
            while lo <= hi {
                let mid = lo + (hi - lo) / 2;
                let bytes = at(mid)?;
                if bytes.len() as u64 <= max_bytes {
                    found = Some(bytes);
                    lo = mid + 1;
                } else if mid == LOWEST {
                    break;
                } else {
                    hi = mid - 1;
                }
            }
            if let Some(bytes) = found {
                return Ok(bytes);
            }
        } else {
            let bytes = at(options.quality)?;
            if bytes.len() as u64 <= max_bytes {
                return Ok(bytes);
            }
        }
        if long <= 64 {
            break;
        }
        long = (long as u64 * 4 / 5) as u32;
    }
    anyhow::bail!("the picture does not fit in {} KB", max_bytes.div_ceil(1024))
}

/// How [`join`] lays pictures out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    /// Side by side, all as high as the lowest.
    Across,
    /// One under the other, all as wide as the narrowest.
    Down,
}

/// The longest side a joined picture may have (the formats and the memory both).
pub const JOIN_MAX_SIDE: u32 = 16_384;

/// The size each of `sizes` gets in a [`join`], and the whole: the pictures brought to a common height (across) or width (down),
/// the smallest one's so none is made bigger, then all of it smaller if the whole is longer than [`JOIN_MAX_SIDE`].
pub fn join_layout(sizes: &[(u32, u32)], join: Join, gap: u32) -> (Vec<(u32, u32)>, (u32, u32)) {
    let side = |&(w, h): &(u32, u32)| if join == Join::Across { h } else { w };
    let Some(common) = sizes.iter().map(side).min().filter(|&c| c > 0) else { return (Vec::new(), (0, 0)) };
    let scaled = |common: u32| -> Vec<(u32, u32)> {
        sizes
            .iter()
            .map(|&(w, h)| match join {
                Join::Across => (((w as u64 * common as u64) / h.max(1) as u64).max(1) as u32, common),
                Join::Down => (common, ((h as u64 * common as u64) / w.max(1) as u64).max(1) as u32),
            })
            .collect()
    };
    let total = |v: &[(u32, u32)]| -> u64 {
        let gaps = gap as u64 * v.len().saturating_sub(1) as u64;
        gaps + v.iter().map(|&(w, h)| if join == Join::Across { w as u64 } else { h as u64 }).sum::<u64>()
    };
    let mut common = common.min(JOIN_MAX_SIDE);
    let mut each = scaled(common);
    let length = total(&each);
    if length > JOIN_MAX_SIDE as u64 {
        common = ((common as u64 * JOIN_MAX_SIDE as u64 / length) as u32).max(1);
        each = scaled(common);
    }
    let length = total(&each) as u32;
    let whole = if join == Join::Across { (length, common) } else { (common, length) };
    (each, whole)
}

/// `pictures` as one: side by side or one under the other, `gap` pixels of `background` between them.
pub fn join(pictures: Vec<Rgba>, join: Join, gap: u32, background: [u8; 4]) -> anyhow::Result<Rgba> {
    use image::imageops;
    ensure!(pictures.len() >= 2, "two pictures or more are joined");
    let sizes: Vec<(u32, u32)> = pictures.iter().map(|p| (p.width, p.height)).collect();
    let (each, (w, h)) = join_layout(&sizes, join, gap);
    ensure!(w > 0 && h > 0, "a picture is empty");
    let mut out = image::RgbaImage::from_pixel(w, h, image::Rgba(background));
    let mut at = 0i64;
    for (p, &(pw, ph)) in pictures.into_iter().zip(&each) {
        let img = p.image()?;
        let img = if img.dimensions() == (pw, ph) { img } else { imageops::resize(&img, pw, ph, imageops::FilterType::CatmullRom) };
        let (x, y) = if join == Join::Across { (at, 0) } else { (0, at) };
        imageops::replace(&mut out, &img, x, y);
        at += gap as i64 + if join == Join::Across { pw as i64 } else { ph as i64 };
    }
    Ok(Rgba::of(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: [u8; 4]) -> Rgba {
        Rgba { width: w, height: h, data: c.repeat((w * h) as usize) }
    }

    #[test]
    fn the_crop_is_the_largest_part_of_the_ratio_around_the_middle() {
        assert_eq!(crop_box(4000, 3000, 1, 1), (500, 0, 3000, 3000));
        assert_eq!(crop_box(1920, 1080, 9, 16), (656, 0, 607, 1080));
        assert_eq!(crop_box(1000, 1000, 16, 9), (0, 219, 1000, 562));
        assert_eq!(crop_box(800, 600, 4, 3), (0, 0, 800, 600));
        assert_eq!(crop_box(800, 600, 0, 3), (0, 0, 800, 600), "no ratio, no crop");
    }

    #[test]
    fn turning_swaps_the_sides_and_flipping_mirrors() {
        let mut p = solid(3, 2, [0, 0, 0, 255]);
        p.data[0..4].copy_from_slice(&[255, 0, 0, 255]); // top left red
        let turned = apply(p.clone(), &Edit { turn: 90, ..Default::default() }).unwrap();
        assert_eq!((turned.width, turned.height), (2, 3));
        // top left goes to top right when turned clockwise
        assert_eq!(&turned.data[4..8], &[255, 0, 0, 255]);
        let flipped = apply(p, &Edit { flip_h: true, ..Default::default() }).unwrap();
        assert_eq!(&flipped.data[8..12], &[255, 0, 0, 255], "top left goes to top right");
    }

    #[test]
    fn an_exact_size_crops_to_its_ratio_and_a_longest_side_never_grows() {
        let p = solid(400, 300, [9, 9, 9, 255]);
        let post = apply(p.clone(), &Edit { size: Some((100, 100)), ..Default::default() }).unwrap();
        assert_eq!((post.width, post.height), (100, 100));
        let story = apply(p.clone(), &Edit { size: Some((90, 160)), ..Default::default() }).unwrap();
        assert_eq!((story.width, story.height), (90, 160));
        let small = apply(p.clone(), &Edit { size: Some((200, 0)), ..Default::default() }).unwrap();
        assert_eq!((small.width, small.height), (200, 150));
        let same = apply(p, &Edit { size: Some((2000, 0)), ..Default::default() }).unwrap();
        assert_eq!((same.width, same.height), (400, 300));
    }

    #[test]
    fn a_target_size_is_met_by_quality_then_by_size() {
        // noise compresses badly: a real test of the search
        let (w, h) = (300u32, 200u32);
        let mut seed = 7u32;
        let data: Vec<u8> = (0..w * h * 4)
            .map(|i| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                if i % 4 == 3 { 255 } else { (seed >> 16) as u8 }
            })
            .collect();
        let p = Rgba { width: w, height: h, data };
        let opts = PictureOptions::default();
        let big = encode_picture(p.picture(), PictureFormat::Jpeg, &opts).unwrap().len() as u64;
        for target in [big / 2, big / 8] {
            let bytes = encode_within(p.picture(), PictureFormat::Jpeg, &opts, target).unwrap();
            assert!(bytes.len() as u64 <= target, "{} > {target}", bytes.len());
        }
        // a lossless format only gets smaller sides
        let png = encode_within(p.picture(), PictureFormat::Png, &opts, 40_000).unwrap();
        assert!(png.len() <= 40_000);
        assert!(encode_within(p.picture(), PictureFormat::Png, &opts, 10).is_err());
    }

    #[test]
    fn joined_pictures_share_the_smallest_side_and_stay_inside_the_limit() {
        let (each, whole) = join_layout(&[(400, 200), (100, 100)], Join::Across, 10);
        assert_eq!(each, vec![(200, 100), (100, 100)]);
        assert_eq!(whole, (310, 100));
        let (each, whole) = join_layout(&[(400, 200), (100, 100)], Join::Down, 0);
        assert_eq!(each, vec![(100, 50), (100, 100)]);
        assert_eq!(whole, (100, 150));
        let (_, whole) = join_layout(&[(10_000, 5_000), (10_000, 5_000)], Join::Across, 0);
        assert!(whole.0 <= JOIN_MAX_SIDE, "{whole:?}");
        let joined = join(vec![solid(4, 2, [255, 0, 0, 255]), solid(2, 2, [0, 0, 255, 255])], Join::Across, 1, [0, 0, 0, 0]).unwrap();
        assert_eq!((joined.width, joined.height), (7, 2));
        assert_eq!(&joined.data[(4 * 4)..(4 * 4 + 4)], &[0, 0, 0, 0], "the gap");
        assert_eq!(&joined.data[(6 * 4)..(6 * 4 + 4)], &[0, 0, 255, 255]);
    }
}
