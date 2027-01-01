//! Covers: fetched once, kept on disk, decoded to exactly the pixels shown.

use std::path::{Path, PathBuf};

use slint::{Rgba8Pixel, SharedPixelBuffer};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

/// The cache is cut back to this at start.
const DISK_LIMIT: u64 = 48 << 20;

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// A picture as shown: where it is from, its size and corner radius in physical pixels.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub url: Box<str>,
    pub size: u16,
    pub radius: u16,
}

pub fn file(dir: &Path, url: &str) -> PathBuf {
    // FNV-1a: names only need to be stable and spread out
    let hash = url.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    });
    dir.join(format!("{hash:016x}"))
}

/// Drops the oldest files over the limit.
pub fn trim(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), e.path()))
        })
        .collect();
    files.sort_unstable_by_key(|f| std::cmp::Reverse(f.0));
    let mut total = 0;
    for (_, len, path) in files {
        total += len;
        if total > DISK_LIMIT {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Decodes a JPEG into a square with rounded corners.
pub fn decode(jpeg: &[u8], size: u16, radius: u16) -> Option<Pixels> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    decoder.decode_headers().ok()?;
    let info = decoder.info()?;
    let (w, h) = (info.width as usize, info.height as usize);
    if w == 0 || h == 0 {
        return None;
    }
    // Some are megabytes large. Mapped, they are gone at once when done with; allocators keep
    // such blocks for later.
    let mut rgb = memmap2::MmapMut::map_anon(w * h * 3).ok()?;
    decoder.decode_into(&mut rgb).ok()?;
    Some(square(&rgb, w, h, size, radius))
}

/// Scales the middle of a picture by averaging the area under each pixel.
pub fn square(rgb: &[u8], w: usize, h: usize, size: u16, radius: u16) -> Pixels {
    let side = w.min(h);
    let (left, top) = ((w - side) / 2, (h - side) / 2);
    let n = size as usize;
    let mut out = Pixels::new(size as u32, size as u32);
    // Weights in 1/256 of a source pixel: where each target pixel starts
    let edge = |i: usize| i * side * 256 / n;
    for (y, row) in out.make_mut_slice().chunks_mut(n).enumerate() {
        let (y0, y1) = (edge(y), edge(y + 1).max(edge(y) + 1));
        for (x, pixel) in row.iter_mut().enumerate() {
            let (x0, x1) = (edge(x), edge(x + 1).max(edge(x) + 1));
            let (mut sum, mut weight) = ([0u64; 3], 0u64);
            for sy in y0 / 256..y1.div_ceil(256).min(side) {
                let wy = (y1.min((sy + 1) * 256) - y0.max(sy * 256)) as u64;
                let line = &rgb[((sy + top) * w + left) * 3..];
                for sx in x0 / 256..x1.div_ceil(256).min(side) {
                    let weigh = wy * (x1.min((sx + 1) * 256) - x0.max(sx * 256)) as u64;
                    for (s, v) in sum.iter_mut().zip(&line[sx * 3..sx * 3 + 3]) {
                        *s += *v as u64 * weigh;
                    }
                    weight += weigh;
                }
            }
            let a = coverage(x, y, n, radius as f32);
            // Premultiplied, as the renderer wants it
            let c = sum.map(|s| ((s / weight.max(1)) as f32 * a).round() as u8);
            *pixel = Rgba8Pixel::new(c[0], c[1], c[2], (a * 255.0).round() as u8);
        }
    }
    out
}

/// How much of a pixel lies inside the rounded square.
fn coverage(x: usize, y: usize, n: usize, r: f32) -> f32 {
    let inset = |i: usize| {
        let c = i as f32 + 0.5;
        (r - c).max(c - (n as f32 - r)).max(0.0)
    };
    let (dx, dy) = (inset(x), inset(y));
    if dx == 0.0 || dy == 0.0 {
        return 1.0;
    }
    (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_averages_and_rounds_corners() {
        // left half black, right half white
        let rgb: Vec<u8> = (0..64 * 64)
            .flat_map(|i| [if i % 64 < 32 { 0 } else { 255 }; 3])
            .collect();
        let out = square(&rgb, 64, 64, 16, 8);
        let at = |x: usize, y: usize| out.as_slice()[y * 16 + x];
        assert_eq!(at(0, 0).a, 0);
        assert_eq!((at(3, 8).r, at(3, 8).a), (0, 255));
        assert_eq!((at(12, 8).r, at(12, 8).a), (255, 255));
        assert_eq!(square(&rgb, 64, 64, 1, 0).as_slice()[0].r, 127);
    }

    #[test]
    fn small_and_wide_pictures_work() {
        let out = square(&[10; 3 * 8], 4, 2, 9, 0);
        assert!(
            out.as_slice()
                .iter()
                .all(|p| *p == Rgba8Pixel::new(10, 10, 10, 255))
        );
    }

    #[test]
    fn nonsense_is_refused() {
        assert!(decode(b"not a jpeg", 10, 0).is_none());
    }
}
