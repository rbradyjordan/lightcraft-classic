//! LightCraft Classic: the pixels under Lightroom's White Balance Selector loupe.
//!
//! While the selector is in the hand Lightroom shows a magnified grid of the pixels round its tip and their RGB in
//! percent. The loupe on screen is a texture with no copy in memory, so the pixels come from the photo's view render
//! kept in the render cache (what the loupe shows, cropped), else its rendered thumbnail, else (approximate: before
//! any develop settings) its decoded source.

use lightcraft_catalog::PhotoId;
use lightcraft_raster::Rgba8;

use crate::Session;
use crate::media::{SourceLevel, SourceRef};

/// What the selector's loupe shows: `n`×`n` pixels round the point, row by row, and the centre pixel's red, green and
/// blue in percent (Lightroom's Melissa RGB: ProPhoto primaries with the sRGB curve).
#[derive(Clone, Debug, PartialEq)]
pub struct Probe {
    pub n: usize,
    pub rgb: Vec<[u8; 3]>,
    pub pct: [f32; 3],
    /// read from the undeveloped source: only roughly what is on screen
    pub approximate: bool,
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// sRGB (8-bit, encoded) to Melissa RGB in percent: linear sRGB → linear ProPhoto (Bradford D65 → D50), then the sRGB
/// tone curve, as Lightroom reads out its percentages.
pub fn melissa_percent(c: [u8; 3]) -> [f32; 3] {
    const M: [[f32; 3]; 3] = [[0.529_345_9, 0.330_072_8, 0.140_581_3], [0.098_374_4, 0.873_461, 0.028_164_6], [0.016_883_2, 0.117_672_5, 0.865_444_3]];
    let l = c.map(|v| srgb_to_linear(v as f32 / 255.0));
    let mut out = [0.0f32; 3];
    for (i, row) in M.iter().enumerate() {
        out[i] = (linear_to_srgb(row[0] * l[0] + row[1] * l[1] + row[2] * l[2]) * 1000.0).round() / 10.0;
    }
    out
}

fn sample(img: &Rgba8, nx: f64, ny: f64, n: usize) -> (Vec<[u8; 3]>, [u8; 3]) {
    let cx = (nx.clamp(0.0, 1.0) * img.width as f64).floor().min(img.width.saturating_sub(1) as f64) as isize;
    let cy = (ny.clamp(0.0, 1.0) * img.height as f64).floor().min(img.height.saturating_sub(1) as f64) as isize;
    let h = (n / 2) as isize;
    let mut cells = Vec::with_capacity(n * n);
    for dy in -h..=h {
        for dx in -h..=h {
            let p = img.get_clamped(cx + dx, cy + dy);
            cells.push([p[0], p[1], p[2]]);
        }
    }
    let p = img.get_clamped(cx, cy);
    (cells, [p[0], p[1], p[2]])
}

/// Width and height of `src` once turned by `o`.
fn oriented_size(src: &lightcraft_raster::Rgb32f, o: lightcraft_geom::Orientation) -> (usize, usize) {
    use lightcraft_geom::Orientation::*;
    if matches!(o, Transpose | Rotate90 | Transverse | Rotate270) { (src.height, src.width) } else { (src.width, src.height) }
}

/// The pixel at (`x`, `y`) of `src` as turned by `o` (clamped to the edges), read from `src` itself: the same mapping
/// as `Raster::oriented`, for one pixel.
fn oriented_get(src: &lightcraft_raster::Rgb32f, o: lightcraft_geom::Orientation, x: isize, y: isize) -> [f32; 3] {
    use lightcraft_geom::Orientation::*;
    let (w, h) = (src.width, src.height);
    if w == 0 || h == 0 {
        return [0.0; 3];
    }
    let (ow, oh) = oriented_size(src, o);
    let (x, y) = (x.clamp(0, ow as isize - 1) as usize, y.clamp(0, oh as isize - 1) as usize);
    let (sx, sy) = match o {
        Normal => (x, y),
        FlipH => (w - 1 - x, y),
        Rotate180 => (w - 1 - x, h - 1 - y),
        FlipV => (x, h - 1 - y),
        Transpose => (y, x),
        Rotate90 => (y, h - 1 - x),
        Transverse => (w - 1 - y, h - 1 - x),
        Rotate270 => (w - 1 - y, x),
    };
    src.get(sx, sy)
}

impl Session {
    /// The pixels round the point (`nx`, `ny`: fractions of the photo as it is shown, cropped) of photo `id`, `n` a
    /// side (odd). `decode`: read the undeveloped source when neither a render nor a decoded source is kept in memory
    /// (slow the first time: not on a UI thread). `None` when nothing of the photo can be read.
    pub fn classic_probe(&mut self, id: PhotoId, nx: f64, ny: f64, n: usize, decode: bool) -> Option<Probe> {
        let n = (n | 1).clamp(1, 15);
        let p = self.catalog.photo(id)?.clone();
        // the view render the loupe shows, kept in memory (or on disk) for these settings
        let key = self.view_keys(&p, true).0;
        let cache = self.media.rendered.clone();
        let rendered = cache.get_at(cache.generation(), key).or_else(|| {
            // its rendered thumbnail, at the largest size kept
            let job = self.thumb_job(id, 1024)?;
            let (c, k) = job.cache.as_ref()?;
            c.get_at(job.cache_generation, *k)
        });
        if let Some(img) = rendered.filter(|i| i.width > 0 && i.height > 0) {
            let (rgb, c) = sample(&img, nx, ny, n);
            return Some(Probe { n, rgb, pct: melissa_percent(c), approximate: false });
        }
        // the decoded source, before the develop settings and the crop (only the pixels read are converted): one the
        // renders left in memory (the loupe's preview-level source, else the thumbnail's), else decoded when asked
        let kept = [SourceLevel::Preview, SourceLevel::Thumb].into_iter().find_map(|level| match self.media.source_ref(&p, level) {
            SourceRef::Loaded(d) => Some(d.image.clone()),
            SourceRef::Fit { from, .. } => Some(from.image.clone()),
            _ => None,
        });
        let src = match kept {
            Some(src) => src,
            None if decode => self.source_now(id, SourceLevel::Thumb).ok()?,
            None => return None,
        };
        // read the n×n block straight from the unrotated source, the point mapped through the orientation: never a
        // copy of the whole image (this runs on every pointer move with the selector)
        let enc = |c: [f32; 3]| c.map(|v| (linear_to_srgb(v) * 255.0).round() as u8);
        let at = |x: isize, y: isize| enc(oriented_get(&src, p.develop.orientation, x, y));
        let (ow, oh) = oriented_size(&src, p.develop.orientation);
        let (cx, cy) = ((nx.clamp(0.0, 1.0) * ow as f64) as isize, (ny.clamp(0.0, 1.0) * oh as f64) as isize);
        let h = (n / 2) as isize;
        let mut rgb = Vec::with_capacity(n * n);
        for dy in -h..=h {
            for dx in -h..=h {
                rgb.push(at(cx + dx, cy + dy));
            }
        }
        let c = at(cx, cy);
        Some(Probe { n, rgb, pct: melissa_percent(c), approximate: true })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_pixel_mapping_matches_the_turned_image() {
        use lightcraft_geom::Orientation::*;
        let mut src = lightcraft_raster::Rgb32f::new(5, 3);
        for (i, p) in src.data.iter_mut().enumerate() {
            *p = [i as f32, 0.0, 0.0];
        }
        for o in [Normal, FlipH, Rotate180, FlipV, Transpose, Rotate90, Transverse, Rotate270] {
            let turned = src.oriented(o);
            assert_eq!(oriented_size(&src, o), (turned.width, turned.height), "{o:?}");
            for y in -1..turned.height as isize + 1 {
                for x in -1..turned.width as isize + 1 {
                    assert_eq!(oriented_get(&src, o, x, y), turned.get_clamped(x, y), "{o:?} {x},{y}");
                }
            }
        }
    }

    #[test]
    fn white_and_grey_read_the_same_in_every_channel() {
        assert_eq!(melissa_percent([255, 255, 255]), [100.0, 100.0, 100.0]);
        let g = melissa_percent([128, 128, 128]);
        assert!((g[0] - g[1]).abs() < 0.2 && (g[1] - g[2]).abs() < 0.2, "{g:?}");
        let r = melissa_percent([255, 0, 0]);
        assert!(r[0] > r[1] && r[0] > r[2], "{r:?}");
    }
}
