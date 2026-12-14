//! Ignored: renders Lens Blur over local photos with their depth maps, for measuring by eye and by script. Nothing
//! here runs without `LB_DIR`; the photos stay on the computer that runs it.
//!
//! `LB_DIR/data/<name>.rgb` (8-bit sRGB), `<name>.size` (`w h`), `<name>.depth` (384² little-endian f32, 0 far ..
//! 1 near, as the app stores it) and, when Vision found one, `<name>.subj` (1024² bytes of subject coverage over the
//! photo stretched to a square). Writes `LB_DIR/out/<name>_<LB_TAG>.rgb` and prints the timings.
//! `LB_NAMES` (comma separated), `LB_AMOUNT` (50), `LB_BOOST` (0), `LB_BOKEH` (circle), `LB_SCALE` (1: the photo's
//! own size; 3: three times it, for export timings), `LB_RUNS` (3), `LB_RANGE_<name>` (a focal range by hand, `a,b,c,d`).

use super::*;
use lightcraft_color::transfer::{decode_srgb8, encode_srgb8};
use lightcraft_develop::SegMask;
use std::path::PathBuf;

fn env_f(k: &str, d: f64) -> f64 {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

/// The subject's range as the app finds it (`classic_scene::subject_range_in`).
fn subject_range(depth: &[f32], side: usize, cov: &[u8], cside: usize) -> Option<[f64; 2]> {
    let scale = DepthScale::of(depth);
    let mut us = Vec::new();
    for y in 0..side {
        let cy = (y * cside + cside / 2) / side;
        for x in 0..side {
            let cx = (x * cside + cside / 2) / side;
            if cov[cy.min(cside - 1) * cside + cx.min(cside - 1)] >= 128 {
                us.push(scale.u(depth[y * side + x]));
            }
        }
    }
    if us.len() * 500 < depth.len() {
        return None;
    }
    subject_range_of(us)
}

#[test]
#[ignore = "reads local photos named by LB_DIR"]
fn render_lens_blur_photos() {
    let Some(dir) = std::env::var_os("LB_DIR").map(PathBuf::from) else { return };
    let tag = std::env::var("LB_TAG").unwrap_or_else(|_| "run".into());
    let names = std::env::var("LB_NAMES").unwrap_or_default();
    let scale = env_f("LB_SCALE", 1.0).max(0.1);
    let runs = env_f("LB_RUNS", 3.0).max(1.0) as usize;
    std::fs::create_dir_all(dir.join("out")).unwrap();
    for name in names.split(',').filter(|n| !n.is_empty()) {
        let data = dir.join("data");
        let size = std::fs::read_to_string(data.join(format!("{name}.size"))).unwrap();
        let mut it = size.split_whitespace().map(|v| v.parse::<usize>().unwrap());
        let (w0, h0) = (it.next().unwrap(), it.next().unwrap());
        let rgb = std::fs::read(data.join(format!("{name}.rgb"))).unwrap();
        let src = Rgb32f::from_fn(w0, h0, |x, y| {
            let i = (y * w0 + x) * 3;
            [decode_srgb8(rgb[i]), decode_srgb8(rgb[i + 1]), decode_srgb8(rgb[i + 2])]
        });
        let (w, h) = (((w0 as f64) * scale).round() as usize, ((h0 as f64) * scale).round() as usize);
        let img = if (w, h) == (w0, h0) {
            src
        } else {
            Rgb32f::from_fn(w, h, |x, y| src.sample_bilinear((x as f32 + 0.5) / scale as f32, (y as f32 + 0.5) / scale as f32))
        };
        let raw = std::fs::read(data.join(format!("{name}.depth"))).unwrap();
        let depth: Vec<f32> = raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        let side = (depth.len() as f64).sqrt() as usize;
        let mut s = DevelopSettings::default();
        s.lens_blur.enabled = true;
        s.lens_blur.amount = env_f("LB_AMOUNT", 50.0);
        s.lens_blur.boost = env_f("LB_BOOST", 0.0);
        s.lens_blur.bokeh = match std::env::var("LB_BOKEH").as_deref() {
            Ok("bubble") => Bokeh::Bubble,
            Ok("blade") => Bokeh::Blade,
            Ok("ring") => Bokeh::Ring,
            Ok("anamorphic") => Bokeh::Anamorphic,
            _ => Bokeh::Circle,
        };
        let mask = SegMask::from_depth(side, &depth);
        let stored = mask.depth().unwrap();
        s.lens_blur.depth = Some(mask);
        let subj = std::fs::read(data.join(format!("{name}.subj"))).ok();
        let range = match &subj {
            Some(c) => subject_range(&stored, side, c, (c.len() as f64).sqrt() as usize),
            None => estimated_subject_range(&img, &stored, side),
        };
        s.lens_blur.subject_range = range;
        // LB_RANGE: a focal range set by hand (`a,b,c,d` on the 0..100 depth scale)
        if let Ok(r) = std::env::var(format!("LB_RANGE_{name}")) {
            let v: Vec<f64> = r.split(',').filter_map(|v| v.parse().ok()).collect();
            if v.len() == 4 {
                s.lens_blur.focus_range = Some([v[0], v[1], v[2], v[3]]);
            }
        }
        let frame = Frame::new(w, h, &s, true);
        let px_per_long = w.max(h) as f64;
        let mut times = Vec::new();
        let mut out = img.clone();
        for _ in 0..runs {
            let t = std::time::Instant::now();
            let est = subject_estimate(&img, &s, None);
            out = img.clone();
            apply_with(&mut out, &s, &frame, px_per_long, None, est.as_ref());
            times.push(t.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(f64::total_cmp);
        // the circle of confusion the depth path blurs by (before the brushes), for looking at
        if let Some(f) = subject_estimate(&img, &s, None).and_then(|e| e.depth_focus.clone())
            && let Some(mut coc) = depth_coc(&s, &frame, w, h, &f)
        {
            fit_to_photo(&mut coc, &img, px_per_long / side as f64, (0, 0));
            let g: Vec<u8> = coc.iter().map(|c| (c / DEPTH_GAIN * 255.0).round().clamp(0.0, 255.0) as u8).collect();
            std::fs::write(dir.join("out").join(format!("{name}_{tag}.coc")), g).unwrap();
        }
        let bytes: Vec<u8> = out.data.iter().flat_map(|p| p.map(encode_srgb8)).collect();
        std::fs::write(dir.join("out").join(format!("{name}_{tag}.rgb")), bytes).unwrap();
        std::fs::write(dir.join("out").join(format!("{name}_{tag}.size")), format!("{w} {h}\n")).unwrap();
        println!(
            "LB {name} {tag} {w}x{h} amount {} boost {} range {:?} radius {:.1}px median {:.1} ms (min {:.1}, max {:.1})",
            s.lens_blur.amount,
            s.lens_blur.boost,
            range,
            radius_px(&s, px_per_long),
            times[times.len() / 2],
            times[0],
            times[times.len() - 1]
        );
    }
}

/// Edge width (10 %..90 % of the plateau, as a share of the radius), flatness (the profile at 0.7 radius over the
/// middle's) and plateau (the disc's mean inside half its radius) of the disc a light of radius `lr` (value `v`, on
/// `bg`) at the middle of a `n × n` image spreads into with blur radius `r`, every pixel fully out of focus.
pub(super) fn disc_profile(n: usize, r: f32, lr: f32, v: f32, bg: f32, boost: f32, exposure: f32) -> (f32, f32, f32, f32) {
    let c = n as f32 / 2.0;
    let mut img = Rgb32f::from_fn(n, n, |x, y| {
        let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
        if d <= lr { [v; 3] } else { [bg; 3] }
    });
    let before: f64 = img.data.iter().map(|p| f64::from(p[1])).sum();
    let coc = vec![1.0f32; n * n];
    blur(&mut img, &coc, r, boost, exposure, (0, 0), &BokehShape::CIRCLE);
    let after: f64 = img.data.iter().map(|p| f64::from(p[1])).sum();
    let bins = (r * 2.0) as usize;
    let (mut sum, mut cnt) = (vec![0f64; bins], vec![0f64; bins]);
    for y in 0..n {
        for x in 0..n {
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
            let b = d as usize;
            if b < bins {
                sum[b] += f64::from(img.get(x, y)[1] - bg);
                cnt[b] += 1.0;
            }
        }
    }
    let prof: Vec<f32> = sum.iter().zip(&cnt).map(|(s, c)| if *c > 0.0 { (s / c) as f32 } else { 0.0 }).collect();
    let half = (r * 0.5) as usize;
    let plateau = prof[..half].iter().sum::<f32>() / half as f32;
    let last_above = |t: f32| prof.iter().rposition(|p| *p >= t * plateau).unwrap_or(0) as f32;
    let width = (last_above(0.1) - last_above(0.9)) / r;
    let flat = prof[(0.7 * r) as usize] / prof[..(0.2 * r).max(1.0) as usize].iter().sum::<f32>().max(1e-9) * (0.2 * r).max(1.0).floor();
    (width, flat, plateau + bg, (after / before) as f32)
}

/// Stripes behind a flat subject disc of radius `sr`, the circle of confusion rising from 0 at its edge to 1 over
/// `band` pixels (a depth map's soft edge): the stripes' contrast (max − min over a period) at distances `ds` outside
/// the subject's edge, and the mean there less the background's mean (bleed of the subject's brightness).
pub(super) fn edge_profile(n: usize, sr: f32, band: f32, r: f32, subject: f32, ds: &[f32]) -> Vec<(f32, f32, f32)> {
    let c = n as f32 / 2.0;
    let dist = |x: usize, y: usize| ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
    let mut img = Rgb32f::from_fn(n, n, |x, y| if dist(x, y) < sr { [subject; 3] } else if y % 4 < 2 { [0.6; 3] } else { [0.1; 3] });
    let coc: Vec<f32> = (0..n * n).map(|i| smooth(sr, sr + band, dist(i % n, i / n))).collect();
    blur(&mut img, &coc, r, 0.0, 0.0, (0, 0), &BokehShape::CIRCLE);
    ds.iter()
        .map(|d| {
            // along the four diagonals' neighbourhood: columns at the middle row's left and right, rows above / below
            let x = (c - sr - d) as usize;
            let col: Vec<f32> = (n / 2 - 8..n / 2 + 8).map(|y| img.get(x, y)[1]).collect();
            let (lo, hi) = col.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
            let mean = col.iter().sum::<f32>() / col.len() as f32;
            (*d, hi - lo, mean - 0.35)
        })
        .collect()
}

#[test]
#[ignore = "prints measurements"]
fn measure_lens_blur_synthetic() {
    for (r, lr) in [(40.0, 1.0), (40.0, 3.0), (70.0, 4.0), (20.0, 2.0)] {
        for boost in [0.0, 0.5, 1.0] {
            let (wd, flat, plateau, energy) = disc_profile(400, r, lr, 1.0, 0.02, boost, 0.0);
            println!("disc r {r} light {lr} boost {boost}: edge width {:.3} r, flatness {flat:.2}, disc value {plateau:.3}, energy {energy:.3}", wd);
        }
    }
    // a large bright wall: its brightness after the blur, far from its edge, against before
    for boost in [0.0, 0.5, 1.0] {
        let n = 300;
        let mut img = Rgb32f::from_fn(n, n, |x, _| if x < n / 2 { [0.9, 0.8, 0.5] } else { [0.05; 3] });
        let coc = vec![1.0f32; n * n];
        blur(&mut img, &coc, 30.0, boost, 0.0, (0, 0), &BokehShape::CIRCLE);
        let m: f32 = (100..200).map(|y| img.get(50, y)[0]).sum::<f32>() / 100.0;
        let e: f32 = (100..200).map(|y| img.get(n / 2 + 5, y)[0]).sum::<f32>() / 100.0;
        println!("bright wall boost {boost}: inside {:.3} (was 0.9), 5 px past its edge {:.3}", m, e);
    }
    for band in [4.0, 16.0, 32.0] {
        let p = edge_profile(400, 80.0, band, 40.0, 1.0, &[2.0, 6.0, 10.0, 16.0, 24.0, 40.0, 70.0]);
        println!("edge band {band}: {}", p.iter().map(|(d, c, b)| format!("d{d}: contrast {c:.3} bleed {b:+.3}")).collect::<Vec<_>>().join(" | "));
    }
}

/// A layered scene with a known answer: a sharp subject (a disc of radius `sr` in the middle of a `w × h` photo) in
/// front of a textured background, with a depth map (`side` square, as the app stores it) of that, softened by a
/// Gaussian of `soft` cells (a depth model's soft edges). Rendered through [`apply_with`] (the depth path, its edge
/// fitting included) at Blur Amount 100, against the answer: the subject as it is over the background blurred by a
/// disc of the background's full size, the subject left out of it. Returns the mean absolute error (display-encoded)
/// in bands by distance outside the subject's edge (`bands`, pixels; negative: inside).
pub(super) fn halo_profile(w: usize, h: usize, sr: f32, side: usize, soft: f32, bands: &[(f32, f32)]) -> (Vec<f32>, f64) {
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let dist = |x: f32, y: f32| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - sr;
    // background: crisp stripes and blobs of light and dark (a busy background a halo would show on)
    let bgv = |x: usize, y: usize| {
        let s = if (x / 3 + y / 7) % 2 == 0 { 0.55 } else { 0.06 };
        let t = ((x as f32 * 0.11).sin() * (y as f32 * 0.07).cos() * 0.5 + 0.5) * 0.3;
        [s + t, s * 0.8 + t, s * 0.6 + t * 0.5]
    };
    let subj = |x: usize, y: usize| {
        let v = 0.25 + 0.15 * (((x / 2 + y / 2) % 2) as f32);
        [v * 1.1, v * 0.8, v * 0.7]
    };
    let img = Rgb32f::from_fn(w, h, |x, y| if dist(x as f32 + 0.5, y as f32 + 0.5) < 0.0 { subj(x, y) } else { bgv(x, y) });
    // the depth map over the photo stretched to a square: 1 (near) on the subject, 0 behind, softened
    let mut depth: Vec<f32> = (0..side * side)
        .map(|i| {
            let (x, y) = (((i % side) as f32 + 0.5) / side as f32 * w as f32, ((i / side) as f32 + 0.5) / side as f32 * h as f32);
            if dist(x, y) < 0.0 { 1.0 } else { 0.0 }
        })
        .collect();
    if soft > 0.0 {
        let k = (soft * 3.0).ceil() as isize;
        let wts: Vec<f32> = (-k..=k).map(|d| (-(d * d) as f32 / (2.0 * soft * soft)).exp()).collect();
        let tot: f32 = wts.iter().sum();
        for pass in 0..2 {
            let src = depth.clone();
            for y in 0..side {
                for x in 0..side {
                    let mut a = 0.0;
                    for (j, wt) in wts.iter().enumerate() {
                        let d = j as isize - k;
                        let (xx, yy) = if pass == 0 { ((x as isize + d).clamp(0, side as isize - 1) as usize, y) } else { (x, (y as isize + d).clamp(0, side as isize - 1) as usize) };
                        a += wt * src[yy * side + xx];
                    }
                    depth[y * side + x] = a / tot;
                }
            }
        }
    }
    let mut s = DevelopSettings::default();
    s.lens_blur.enabled = true;
    s.lens_blur.amount = 100.0;
    let mask = SegMask::from_depth(side, &depth);
    s.lens_blur.depth = Some(mask);
    // in focus: the subject's depths; the background a full ramp beyond
    s.lens_blur.focus_range = Some([-10.0, 0.0, 15.0, 25.0]);
    let frame = Frame::new(w, h, &s, true);
    let px_per_long = w.max(h) as f64;
    let est = subject_estimate(&img, &s, None);
    let mut out = img.clone();
    let t = std::time::Instant::now();
    apply_with(&mut out, &s, &frame, px_per_long, None, est.as_ref());
    let ms = t.elapsed().as_secs_f64() * 1e3;
    // the answer: the background's full disc, the subject left out of it (row prefix sums per channel and weight)
    let rad = radius_px(&s, px_per_long) * DEPTH_GAIN;
    let keep: Vec<f32> = (0..w * h).map(|i| if dist((i % w) as f32 + 0.5, (i / w) as f32 + 0.5) < 0.0 { 0.0 } else { 1.0 }).collect();
    let mut pre = vec![[0f64; 4]; (w + 1) * h];
    for y in 0..h {
        for x in 0..w {
            let p = img.get(x, y);
            let k = f64::from(keep[y * w + x]);
            let a = pre[y * (w + 1) + x];
            pre[y * (w + 1) + x + 1] = [a[0] + k * f64::from(p[0]), a[1] + k * f64::from(p[1]), a[2] + k * f64::from(p[2]), a[3] + k];
        }
    }
    let n = rad.ceil() as isize;
    let enc = |v: f32| lightcraft_color::transfer::linear_to_srgb(v.clamp(0.0, 1.0));
    let mut sums = vec![(0f64, 0usize); bands.len()];
    for y in 0..h {
        for x in 0..w {
            let d = dist(x as f32 + 0.5, y as f32 + 0.5);
            let Some(b) = bands.iter().position(|(lo, hi)| d >= *lo && d < *hi) else { continue };
            let want = if d < 0.0 {
                img.get(x, y)
            } else {
                let mut acc = [0f64; 4];
                for dy in -n..=n {
                    let yy = y as isize + dy;
                    if yy < 0 || yy >= h as isize {
                        continue;
                    }
                    let q = rad * rad - (dy * dy) as f32;
                    if q < 0.0 {
                        continue;
                    }
                    let hw = q.sqrt() as isize;
                    let (a, bb) = ((x as isize - hw).max(0) as usize, ((x as isize + hw + 1).min(w as isize)) as usize);
                    let (pa, pb) = (pre[yy as usize * (w + 1) + a], pre[yy as usize * (w + 1) + bb]);
                    for c in 0..4 {
                        acc[c] += pb[c] - pa[c];
                    }
                }
                std::array::from_fn(|c| (acc[c] / acc[3].max(1e-9)) as f32)
            };
            let got = out.get(x, y);
            let e = (0..3).map(|c| (enc(got[c]) - enc(want[c])).abs()).sum::<f32>() / 3.0;
            sums[b].0 += f64::from(e);
            sums[b].1 += 1;
        }
    }
    (sums.iter().map(|(s, n)| (*s / (*n).max(1) as f64) as f32).collect(), ms)
}

#[test]
#[ignore = "prints measurements"]
fn measure_lens_blur_halo() {
    let bands = [(-8.0, -2.0), (0.0, 3.0), (3.0, 8.0), (8.0, 16.0), (16.0, 32.0), (60.0, 120.0)];
    for (w, h, sr) in [(768usize, 512usize, 110.0f32), (1536, 1024, 220.0)] {
        for soft in [0.0, 1.0, 2.0] {
            let (e, ms) = halo_profile(w, h, sr, 384, soft, &bands);
            println!(
                "halo {w}x{h} depth soft {soft} cells: {} ({ms:.0} ms)",
                bands.iter().zip(&e).map(|((a, b), v)| format!("[{a},{b}) {v:.4}")).collect::<Vec<_>>().join("  ")
            );
        }
    }
}
