//! Similar photos (the owner, 2026-12-19): pictures that look the same though their bytes differ (a burst of shots, a resized or
//! re-saved copy, the same photo sent through a messenger). Each picture gets a 64-bit "difference hash" of a tiny grey version of
//! itself; two pictures whose hashes differ in only a few bits look alike. Pure arithmetic here: the decoding is the caller's.

/// The difference hash of a `width` x `height` picture in BGRA or RGBA (4 bytes a pixel): the picture made 9 x 8 grey by averaging,
/// then a bit for each pixel brighter than its right neighbour.
pub fn dhash(width: u32, height: u32, pixels: &[u8]) -> Option<u64> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || pixels.len() < w * h * 4 {
        return None;
    }
    let mut grey = [[0f32; 9]; 8];
    for (gy, row) in grey.iter_mut().enumerate() {
        let (y0, y1) = (gy * h / 8, ((gy + 1) * h / 8).max(gy * h / 8 + 1).min(h));
        for (gx, cell) in row.iter_mut().enumerate() {
            let (x0, x1) = (gx * w / 9, ((gx + 1) * w / 9).max(gx * w / 9 + 1).min(w));
            let (mut sum, mut n) = (0f32, 0f32);
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * w + x) * 4;
                    // (the same weights for B, G, R in either order: green counts most, and it is in the middle)
                    sum += 0.25 * pixels[i] as f32 + 0.5 * pixels[i + 1] as f32 + 0.25 * pixels[i + 2] as f32;
                    n += 1.;
                }
            }
            *cell = if n > 0. { sum / n } else { 0. };
        }
    }
    let mut hash = 0u64;
    for row in &grey {
        for x in 0..8 {
            hash = (hash << 1) | (row[x] > row[x + 1]) as u64;
        }
    }
    Some(hash)
}

/// How many bits two hashes differ in.
pub fn distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Pictures that look alike, as groups of indexes into `hashes` (only groups of two or more), each in the order given. Two pictures
/// are alike at `max` bits or fewer apart, and alike-of-alike join one group.
pub fn groups(hashes: &[u64], max: u32) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..hashes.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for i in 0..hashes.len() {
        for j in i + 1..hashes.len() {
            if distance(hashes[i], hashes[j]) <= max {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                if a != b {
                    parent[b] = a;
                }
            }
        }
    }
    let mut by_root: std::collections::BTreeMap<usize, Vec<usize>> = std::collections::BTreeMap::new();
    for i in 0..hashes.len() {
        let r = root(&mut parent, i);
        by_root.entry(r).or_default().push(i);
    }
    by_root.into_values().filter(|g| g.len() > 1).collect()
}

/// The extensions looked at as photos.
pub fn is_photo(ext: &str) -> bool {
    matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "webp" | "heic" | "heif" | "avif" | "bmp" | "tif" | "tiff" | "gif")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32, flip: bool, shade: u8) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let base = ((x * 200 / w) as u8).wrapping_add((y * 40 / h) as u8);
                let g = if flip { 255 - base } else { base }.saturating_add(shade);
                v.extend_from_slice(&[g, g, g, 255]);
            }
        }
        v
    }

    #[test]
    fn a_resized_or_brighter_copy_looks_alike_and_a_different_one_does_not() {
        let a = dhash(400, 300, &gradient(400, 300, false, 0)).unwrap();
        let resized = dhash(120, 90, &gradient(120, 90, false, 0)).unwrap();
        let brighter = dhash(400, 300, &gradient(400, 300, false, 20)).unwrap();
        let other = dhash(400, 300, &gradient(400, 300, true, 0)).unwrap();
        assert!(distance(a, resized) <= 6, "{}", distance(a, resized));
        assert!(distance(a, brighter) <= 6, "{}", distance(a, brighter));
        assert!(distance(a, other) > 20, "{}", distance(a, other));
        assert_eq!(groups(&[a, other, resized, brighter], 6), vec![vec![0, 2, 3]]);
        assert_eq!(dhash(0, 10, &[]), None);
    }
}
