//! Exports look like the photo on screen: a default sRGB JPEG export, shrunk to the loupe's size, against the loupe's
//! own render of the same photo (tone, dynamic range, saturation), and each colour space's file read back through its
//! embedded profile.
//!
//! The real-photo measurement is ignored by default: `LCC_MATCH_RAWS="/a.RAF|/b.RAF" LCC_MATCH_OUT=/scratch/dir
//! cargo test --release -p lightcraft-engine --lib export_match -- --ignored --nocapture`.

use serde_json::json;

use crate::Session;
use crate::export::{ExportOptions, export_photo};
use lightcraft_raster::Rgba8;

/// What a picture holds, measured as a viewer shows it (sRGB): per-channel means (codes), luminance percentiles
/// (linear Y, 0..1), clipped and crushed shares, mean CIELAB chroma.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stats {
    pub mean: [f64; 3],
    pub y_lo: f64,
    pub y_hi: f64,
    pub clipped: f64,
    pub crushed: f64,
    pub chroma: f64,
}

pub(crate) fn lab(p: [u8; 4]) -> [f32; 3] {
    lightcraft_color::perceptual::srgb_to_cielab([p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0))
}

pub(crate) fn stats(img: &Rgba8) -> Stats {
    let n = img.data.len().max(1) as f64;
    let mut mean = [0.0; 3];
    let mut ys: Vec<f32> = Vec::with_capacity(img.data.len());
    let (mut clipped, mut crushed, mut chroma) = (0usize, 0usize, 0.0f64);
    for p in &img.data {
        for c in 0..3 {
            mean[c] += f64::from(p[c]);
        }
        let lin = [p[0], p[1], p[2]].map(lightcraft_color::transfer::decode_srgb8);
        ys.push(0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]);
        if p[..3].iter().any(|v| *v >= 254) {
            clipped += 1;
        }
        if p[..3].iter().all(|v| *v <= 2) {
            crushed += 1;
        }
        let l = lab(*p);
        chroma += f64::from(l[1].hypot(l[2]));
    }
    ys.sort_by(f32::total_cmp);
    let at = |q: f64| f64::from(ys[((ys.len() - 1) as f64 * q).round() as usize]);
    Stats {
        mean: mean.map(|m| m / n),
        y_lo: at(0.005),
        y_hi: at(0.995),
        clipped: clipped as f64 / n,
        crushed: crushed as f64 / n,
        chroma: chroma / n,
    }
}

/// CIEDE2000 between two CIELAB colours.
pub(crate) fn de2000(a: [f32; 3], b: [f32; 3]) -> f64 {
    let (l1, a1, b1) = (f64::from(a[0]), f64::from(a[1]), f64::from(a[2]));
    let (l2, a2, b2) = (f64::from(b[0]), f64::from(b[1]), f64::from(b[2]));
    let c1 = a1.hypot(b1);
    let c2 = a2.hypot(b2);
    let cm = (c1 + c2) / 2.0;
    let g = 0.5 * (1.0 - (cm.powi(7) / (cm.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
    let hp = |b: f64, a: f64| if b == 0.0 && a == 0.0 { 0.0 } else { b.atan2(a).to_degrees().rem_euclid(360.0) };
    let (h1p, h2p) = (hp(b1, a1p), hp(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dh = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let dhh = 2.0 * (c1p * c2p).sqrt() * (dh.to_radians() / 2.0).sin();
    let lm = (l1 + l2) / 2.0;
    let cmp = (c1p + c2p) / 2.0;
    let hm = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (hm - 30.0).to_radians().cos() + 0.24 * (2.0 * hm).to_radians().cos() + 0.32 * (3.0 * hm + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hm - 63.0).to_radians().cos();
    let dtheta = 30.0 * (-((hm - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cmp.powi(7) / (cmp.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lm - 50.0).powi(2) / (20.0 + (lm - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cmp;
    let sh = 1.0 + 0.015 * cmp * t;
    let rt = -(2.0 * dtheta).to_radians().sin() * rc;
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dhh / sh).powi(2) + rt * (dc / sc) * (dhh / sh)).sqrt()
}

/// `img` shrunk to fit `w × h` in linear light (Lanczos), as 8-bit sRGB.
pub(crate) fn fit_srgb(img: &Rgba8, w: usize, h: usize) -> Rgba8 {
    use lightcraft_color::transfer::{decode_srgb8, encode_srgb8};
    let f = lightcraft_raster::Image {
        width: img.width,
        height: img.height,
        data: img.data.iter().map(|p| [decode_srgb8(p[0]), decode_srgb8(p[1]), decode_srgb8(p[2])]).collect::<Vec<[f32; 3]>>(),
    };
    let s = lightcraft_raster::resample::fit(&f, w, h, lightcraft_raster::resample::Filter::Lanczos3);
    Rgba8 {
        width: s.width,
        height: s.height,
        data: s.data.iter().map(|p| [encode_srgb8(p[0]), encode_srgb8(p[1]), encode_srgb8(p[2]), 255]).collect(),
    }
}

/// `k × k` block means (sRGB codes averaged in linear light): compares tone and colour without the pixel-level detail
/// two resamplings leave different.
pub(crate) fn blocks(img: &Rgba8, k: usize) -> Rgba8 {
    use lightcraft_color::transfer::{decode_srgb8, encode_srgb8};
    let (w, h) = (img.width / k, img.height / k);
    let mut out = Rgba8::new(w.max(1), h.max(1));
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f32; 3];
            for dy in 0..k {
                for dx in 0..k {
                    let p = img.data[(y * k + dy) * img.width + x * k + dx];
                    for c in 0..3 {
                        acc[c] += decode_srgb8(p[c]);
                    }
                }
            }
            let n = (k * k) as f32;
            out.data[y * w + x] = [encode_srgb8(acc[0] / n), encode_srgb8(acc[1] / n), encode_srgb8(acc[2] / n), 255];
        }
    }
    out
}

/// The top-left `w × h` of `img`.
pub(crate) fn cut(img: &Rgba8, w: usize, h: usize) -> Rgba8 {
    let mut out = Rgba8::new(w, h);
    for y in 0..h {
        out.data[y * w..(y + 1) * w].copy_from_slice(&img.data[y * img.width..y * img.width + w]);
    }
    out
}

/// Mean and 95th percentile CIEDE2000 between two pictures (a size apart by a rounded row at most: the common part),
/// compared in 4 × 4 blocks.
pub(crate) fn delta_e(a: &Rgba8, b: &Rgba8) -> (f64, f64) {
    let (w, h) = (a.width.min(b.width), a.height.min(b.height));
    assert!(a.width.abs_diff(b.width) <= 1 && a.height.abs_diff(b.height) <= 1, "compared pictures differ in size");
    let (a, b) = (blocks(&cut(a, w, h), 4), blocks(&cut(b, w, h), 4));
    let mut d: Vec<f64> = a.data.iter().zip(&b.data).map(|(p, q)| de2000(lab(*p), lab(*q))).collect();
    d.sort_by(f64::total_cmp);
    let mean = d.iter().sum::<f64>() / d.len().max(1) as f64;
    (mean, d[((d.len() - 1) as f64 * 0.95) as usize])
}

pub(crate) fn decode_srgb8(bytes: &[u8]) -> Rgba8 {
    lightcraft_codecs::decode(bytes, lightcraft_codecs::DecodeOptions::default()).expect("the export decodes").to_srgb8()
}

/// Mean L* change from `a` to `b` where `a` is dark (L* < 25), mid, light (L* > 75), and the ratio of their mean
/// chroma, in 4 × 4 blocks.
pub(crate) fn bands(a: &Rgba8, b: &Rgba8) -> [f64; 4] {
    let (w, h) = (a.width.min(b.width), a.height.min(b.height));
    let (a, b) = (blocks(&cut(a, w, h), 4), blocks(&cut(b, w, h), 4));
    let mut acc = [(0.0f64, 0usize); 3];
    let (mut ca, mut cb) = (0.0f64, 0.0f64);
    for (p, q) in a.data.iter().zip(&b.data) {
        let (x, y) = (lab(*p), lab(*q));
        let band = if x[0] < 25.0 {
            0
        } else if x[0] > 75.0 {
            2
        } else {
            1
        };
        acc[band].0 += f64::from(y[0] - x[0]);
        acc[band].1 += 1;
        ca += f64::from(x[1].hypot(x[2]));
        cb += f64::from(y[1].hypot(y[2]));
    }
    let m = |(s, n): (f64, usize)| if n == 0 { 0.0 } else { s / n as f64 };
    [m(acc[0]), m(acc[1]), m(acc[2]), cb / ca.max(1e-9)]
}

/// CIELAB (D65) of a linear RGB colour whose primaries `to_xyz` describes.
pub(crate) fn lab_linear(rgb: [f32; 3], to_xyz: &lightcraft_color::Mat3) -> [f32; 3] {
    let xyz = to_xyz.apply_f32(rgb);
    let white = lightcraft_color::D65.to_xyz();
    let (e, k) = ((6.0f32 / 29.0).powi(3), 3.0 * (6.0f32 / 29.0).powi(2));
    let f = |t: f32| if t > e { t.cbrt() } else { t / k + 4.0 / 29.0 };
    let [fx, fy, fz] = [f(xyz[0] / white[0] as f32), f(xyz[1] / white[1] as f32), f(xyz[2] / white[2] as f32)];
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Mean CIELAB chroma of 8-bit pixels encoded with the sRGB curve in the primaries `to_xyz` describes.
pub(crate) fn chroma_in(img: &Rgba8, to_xyz: &lightcraft_color::Mat3) -> f64 {
    let n = img.data.len().max(1) as f64;
    img.data
        .iter()
        .map(|p| {
            let l = lab_linear([p[0], p[1], p[2]].map(lightcraft_color::transfer::decode_srgb8), to_xyz);
            f64::from(l[1].hypot(l[2]))
        })
        .sum::<f64>()
        / n
}

/// A picture as CIELAB (D65) pixels.
pub(crate) struct LabImage {
    pub width: usize,
    pub height: usize,
    pub lab: Vec<[f32; 3]>,
}

/// `bytes` (an image file with its profile) as CIELAB, read by our own decoder.
pub(crate) fn lab_ours(bytes: &[u8]) -> LabImage {
    let d = lightcraft_codecs::decode(bytes, lightcraft_codecs::DecodeOptions::default()).unwrap();
    let w = d.to_working();
    let m = lightcraft_color::REC2020.to_xyz();
    LabImage { width: w.width, height: w.height, lab: w.data.iter().map(|p| lab_linear(*p, &m)).collect() }
}

/// `bytes` converted by macOS ColorSync (`sips --matchTo`) to Display P3 and read back as CIELAB: what a
/// colour-managed viewer makes of the file and its embedded profile, independently of our own profile code.
#[cfg(target_os = "macos")]
pub(crate) fn lab_colorsync(bytes: &[u8], ext: &str, dir: &std::path::Path) -> LabImage {
    let (src, dst) = (dir.join(format!("cs-in.{ext}")), dir.join("cs-out.tif"));
    std::fs::write(&src, bytes).unwrap();
    let st = std::process::Command::new("sips")
        .args(["-s", "format", "tiff", "-m", "/System/Library/ColorSync/Profiles/Display P3.icc"])
        .arg(&src)
        .arg("--out")
        .arg(&dst)
        .output()
        .unwrap();
    assert!(st.status.success(), "sips: {}", String::from_utf8_lossy(&st.stderr));
    let out = std::fs::read(&dst).unwrap();
    let d = lightcraft_codecs::decode(&out, lightcraft_codecs::DecodeOptions::default()).unwrap();
    assert_eq!(d.space.named, Some(lightcraft_codecs::NamedSpace::DisplayP3), "ColorSync wrote Display P3");
    // the linear Display P3 samples, read with the P3 primaries (not through our profile code)
    let m = lightcraft_color::DISPLAY_P3.to_xyz();
    LabImage { width: d.image.width, height: d.image.height, lab: d.image.data.iter().map(|p| lab_linear(*p, &m)).collect() }
}

/// Mean and 95th percentile CIEDE2000 and the chroma ratio (b over a) of two CIELAB pictures of about the same size,
/// in 4 × 4 block means.
pub(crate) fn delta_e_lab(a: &LabImage, b: &LabImage) -> (f64, f64, f64) {
    let (w, h) = (a.width.min(b.width) / 4, a.height.min(b.height) / 4);
    let block = |img: &LabImage, x: usize, y: usize| {
        let mut acc = [0.0f32; 3];
        for dy in 0..4 {
            for dx in 0..4 {
                let p = img.lab[(y * 4 + dy) * img.width + x * 4 + dx];
                for c in 0..3 {
                    acc[c] += p[c] / 16.0;
                }
            }
        }
        acc
    };
    let mut d = Vec::with_capacity(w * h);
    let (mut ca, mut cb) = (0.0f64, 0.0f64);
    for y in 0..h {
        for x in 0..w {
            let (p, q) = (block(a, x, y), block(b, x, y));
            d.push(de2000(p, q));
            ca += f64::from(p[1].hypot(p[2]));
            cb += f64::from(q[1].hypot(q[2]));
        }
    }
    d.sort_by(f64::total_cmp);
    (d.iter().sum::<f64>() / d.len().max(1) as f64, d[((d.len() - 1) as f64 * 0.95) as usize], cb / ca.max(1e-9))
}

fn show(label: &str, s: &Stats) {
    eprintln!(
        "  {label:<34} mean {:6.1} {:6.1} {:6.1}  Y0.5% {:.4} Y99.5% {:.4}  clip {:5.2}% crush {:5.2}%  C* {:5.2}",
        s.mean[0],
        s.mean[1],
        s.mean[2],
        s.y_lo,
        s.y_hi,
        100.0 * s.clipped,
        100.0 * s.crushed,
        s.chroma
    );
}

/// Typical edits: the light and presence sliders most edits touch.
const TYPICAL: &[(&str, f64)] = &[
    ("light.exposure", 0.3),
    ("light.contrast", 10.0),
    ("light.highlights", -60.0),
    ("light.shadows", 45.0),
    ("light.whites", 15.0),
    ("light.blacks", -15.0),
    ("color.vibrance", 20.0),
    ("color.saturation", 5.0),
    ("effects.clarity", 10.0),
    ("effects.dehaze", 5.0),
];

/// Strong recovery: what an edit for dynamic range does.
const STRONG: &[(&str, f64)] = &[
    ("light.highlights", -100.0),
    ("light.shadows", 100.0),
    ("light.whites", -30.0),
    ("light.blacks", 30.0),
    ("effects.clarity", 40.0),
    ("effects.texture", 30.0),
    ("effects.dehaze", 20.0),
    ("color.vibrance", 30.0),
];

fn render_preview(s: &mut Session, id: lightcraft_catalog::PhotoId, edge: usize, gpu: bool) -> (Rgba8, Option<String>) {
    lightcraft_gpu::set_enabled(gpu);
    let r = s.render_job(id, edge, edge, false, true).expect("a render job").run();
    let fallback = r.gpu_fallback.clone();
    (r.rendered.expect("the preview renders").image, fallback)
}

fn export(s: &mut Session, id: lightcraft_catalog::PhotoId, o: serde_json::Value, gpu: bool) -> Vec<u8> {
    lightcraft_gpu::set_enabled(gpu);
    let e = export_photo(s, id, &ExportOptions::from_json(&o), 1).expect("the export");
    e.bytes
}

#[test]
#[ignore = "real photos: set LCC_MATCH_RAWS and LCC_MATCH_OUT"]
fn real_photo_exports_match_the_preview() {
    let Ok(list) = std::env::var("LCC_MATCH_RAWS") else { return };
    let out = std::path::PathBuf::from(std::env::var("LCC_MATCH_OUT").expect("LCC_MATCH_OUT"));
    std::fs::create_dir_all(&out).unwrap();
    let edge = 1600;
    for path in list.split('|').filter(|p| !p.is_empty()) {
        let name = std::path::Path::new(path).file_stem().unwrap().to_string_lossy().to_string();
        let edits = std::env::var("LCC_MATCH_EDITS").unwrap_or_else(|_| "default,typical,hdr".into());
        for (edit, sliders) in [("default", &[][..]), ("typical", TYPICAL), ("hdr", TYPICAL), ("strong", STRONG)] {
            if !edits.split(',').any(|e| e == edit) {
                continue;
            }
            let mut s = Session::new().with_fs();
            s.execute("library.import", &json!({"paths": [path]})).unwrap();
            let id = s.catalog.photos().next().unwrap().id;
            s.execute("library.select", &json!({"ids": [id.0]})).unwrap();
            if edit == "hdr" {
                s.execute("develop.hdr", &json!({"enabled": true})).unwrap();
            }
            for (c, v) in sliders {
                s.execute("develop.set", &json!({"control": c, "value": v})).unwrap();
            }
            eprintln!("{name} ({edit})");
            let t = std::time::Instant::now();
            let (gpu, fb) = render_preview(&mut s, id, edge, true);
            eprintln!("  preview GPU {}x{} in {:?} fallback {fb:?}", gpu.width, gpu.height, t.elapsed());
            let (cpu, _) = render_preview(&mut s, id, edge, false);
            let (w, h) = (gpu.width, gpu.height);
            show("preview GPU", &stats(&gpu));
            show("preview CPU", &stats(&cpu));
            let (m, p) = delta_e(&gpu, &cpu);
            eprintln!("    dE00 CPU vs GPU preview: mean {m:.2} p95 {p:.2}");
            let tag = format!("{name}-{edit}");
            let png = |img: &Rgba8, f: &str| {
                let e = lightcraft_codecs::EncodeImage::rgba8(img);
                let b = lightcraft_codecs::encode::encode_png_with(&e, &Default::default(), Default::default()).unwrap();
                std::fs::write(out.join(f), b).unwrap();
            };
            png(&gpu, &format!("{tag}-preview-gpu.png"));
            if edit == "default" {
                let raw = std::fs::read(path).unwrap();
                if let Some(cam) = crate::files::embedded_preview_srgb(&raw, edge) {
                    let cam = if cam.width > w || cam.height > h { fit_srgb(&cam, w, h) } else { cam };
                    show(&format!("camera JPEG ({}x{})", cam.width, cam.height), &stats(&cam));
                    if cam.width.abs_diff(w) <= 1 && cam.height.abs_diff(h) <= 1 {
                        let (m, p) = delta_e(&gpu, &cam);
                        let b = bands(&gpu, &cam);
                        eprintln!(
                            "    dE00 camera JPEG vs GPU preview: mean {m:.2} p95 {p:.2}  dL* shadows {:+.2} mids {:+.2} highlights {:+.2}  C* ratio {:.3}",
                            b[0], b[1], b[2], b[3]
                        );
                    }
                    png(&cam, &format!("{tag}-camera.png"));
                }
            }
            // a wide-gamut (Display P3) screen: the loupe renders into its primaries
            let p3 = std::sync::Arc::new(
                crate::display::Display::from_bytes("p3.icc", &lightcraft_codecs::icc::write_named(lightcraft_codecs::NamedSpace::DisplayP3))
                    .unwrap(),
            );
            lightcraft_gpu::set_enabled(true);
            let on_p3 = s.render_job(id, edge, edge, false, true).unwrap().with_display(Some(p3)).run().rendered.unwrap().image;
            let p3_xyz = lightcraft_color::DISPLAY_P3.to_xyz();
            let srgb_xyz = lightcraft_color::SRGB.to_xyz();
            eprintln!("  preview on a P3 screen: C* {:.2} (the sRGB preview's {:.2})", chroma_in(&on_p3, &p3_xyz), chroma_in(&gpu, &srgb_xyz));
            #[cfg(target_os = "macos")]
            let edge_export = export(&mut s, id, json!({"longEdge": edge}), true);
            #[cfg(target_os = "macos")]
            let export_cs = lab_colorsync(&edge_export, "jpg", &out);
            #[cfg(target_os = "macos")]
            for screen in std::env::var("LCC_MATCH_SCREENS").unwrap_or_default().split('|').filter(|p| !p.is_empty()) {
                let icc = std::fs::read(screen).unwrap();
                let Ok(d) = crate::display::Display::from_bytes(screen, &icc) else {
                    eprintln!("  screen {screen}: not usable");
                    continue;
                };
                let shown =
                    s.render_job(id, edge, edge, false, true).unwrap().with_display(Some(std::sync::Arc::new(d))).run().rendered.unwrap().image;
                // the device values the window draws, tagged with the screen's profile: ColorSync says what they look like
                let e = lightcraft_codecs::EncodeImage::rgba8(&shown);
                let meta = lightcraft_codecs::EncodeMeta { icc: Some(&icc), ..Default::default() };
                let b = lightcraft_codecs::encode::encode_png_with(&e, &meta, Default::default()).unwrap();
                let on_screen = lab_colorsync(&b, "png", &out);
                let srgb_preview = {
                    let e = lightcraft_codecs::EncodeImage::rgba8(&gpu);
                    let p = lightcraft_codecs::icc::write_named(lightcraft_codecs::NamedSpace::Srgb);
                    let meta = lightcraft_codecs::EncodeMeta { icc: Some(&p), ..Default::default() };
                    lab_colorsync(&lightcraft_codecs::encode::encode_png_with(&e, &meta, Default::default()).unwrap(), "png", &out)
                };
                let name = std::path::Path::new(screen).file_name().unwrap().to_string_lossy();
                let (m, p, c) = delta_e_lab(&srgb_preview, &on_screen);
                eprintln!("  screen {name}: loupe vs sRGB preview dE00 mean {m:.2} p95 {p:.2} C* ratio {c:.3}");
                let (m, p, c) = delta_e_lab(&on_screen, &export_cs);
                eprintln!("    sRGB export (ColorSync) vs the loupe on it: dE00 mean {m:.2} p95 {p:.2} C* ratio {c:.3}");
            }
            for (label, opts, gpu_on, file) in [
                ("export JPEG full GPU", json!({}), true, "full-gpu.jpg"),
                ("export JPEG full CPU", json!({}), false, "full-cpu.jpg"),
                ("export JPEG at preview size", json!({"longEdge": edge}), true, "edge.jpg"),
                ("export JPEG HDR gain map", json!({"longEdge": edge, "hdr": true}), true, "gainmap.jpg"),
                ("export TIFF16 sRGB", json!({"format": "tiff", "bitDepth": 16, "longEdge": edge}), true, "srgb16.tif"),
                ("export JPEG Display P3", json!({"colorSpace": "displayP3", "longEdge": edge}), true, "p3.jpg"),
                (
                    "export TIFF16 Adobe RGB",
                    json!({"format": "tiff", "bitDepth": 16, "colorSpace": "adobeRgb", "longEdge": edge}),
                    true,
                    "adobe16.tif",
                ),
                (
                    "export TIFF16 ProPhoto",
                    json!({"format": "tiff", "bitDepth": 16, "colorSpace": "proPhoto", "longEdge": edge}),
                    true,
                    "prophoto16.tif",
                ),
            ] {
                let t = std::time::Instant::now();
                let bytes = export(&mut s, id, opts, gpu_on);
                let ms = t.elapsed().as_millis();
                let full = decode_srgb8(&bytes);
                if label.contains("P3") {
                    // the file's own values, read as Display P3, as a colour-managed viewer on a P3 screen shows them
                    let d = lightcraft_codecs::decode(&bytes, lightcraft_codecs::DecodeOptions::default()).unwrap();
                    let enc = Rgba8 {
                        width: d.image.width,
                        height: d.image.height,
                        data: d
                            .image
                            .data
                            .iter()
                            .map(|q| {
                                let e = q.map(lightcraft_color::transfer::encode_srgb8);
                                [e[0], e[1], e[2], 255]
                            })
                            .collect(),
                    };
                    eprintln!("    P3 file read as P3: C* {:.2} (icc {} bytes)", chroma_in(&enc, &p3_xyz), d.icc.as_ref().map_or(0, Vec::len));
                }
                let img = if full.width > w || full.height > h { fit_srgb(&full, w, h) } else { full.clone() };
                show(&format!("{label} ({}x{}, {ms} ms)", full.width, full.height), &stats(&img));
                if img.width.abs_diff(w) <= 1 && img.height.abs_diff(h) <= 1 {
                    let (m, p) = delta_e(&gpu, &img);
                    let b = bands(&gpu, &img);
                    eprintln!(
                        "    dE00 vs GPU preview: mean {m:.2} p95 {p:.2}  dL* shadows {:+.2} mids {:+.2} highlights {:+.2}  C* ratio {:.3}",
                        b[0], b[1], b[2], b[3]
                    );
                }
                #[cfg(target_os = "macos")]
                if !label.contains("full") {
                    let ext = if file.ends_with("tif") { "tif" } else { "jpg" };
                    let (m, p, c) = delta_e_lab(&lab_ours(&bytes), &lab_colorsync(&bytes, ext, &out));
                    eprintln!("    ColorSync vs our reading of the file: dE00 mean {m:.2} p95 {p:.2} C* ratio {c:.3}");
                }
                // the small files are kept for a colour-managed reader to check (sips); the full-size JPEGs too
                std::fs::write(out.join(format!("{tag}-{file}")), &bytes).unwrap();
            }
        }
    }
}

/// A synthetic Bayer raw (RGGB, 14-bit, white 16000 over black 256) with the range and colours exports have to keep:
/// the top half a neutral ramp from 9 stops under white to 1.5 over it (clipped sensor highlights at the right), the
/// bottom half six saturated patches, each a vertical ramp up to near white. `noise`: deterministic noise of that
/// share of white per sample, as a real sensor's.
fn synthetic_scene(noise: f32) -> Vec<u8> {
    let (w, h) = (960usize, 640usize);
    // camera RGB of a neutral (the DNG's as-shot neutral) and of the patches
    let neutral = [0.5f32, 1.0, 0.7];
    let patches: [[f32; 3]; 6] = [[1.0, 0.18, 0.08], [0.12, 1.0, 0.15], [0.06, 0.25, 1.0], [0.08, 1.0, 1.0], [1.0, 0.2, 0.9], [1.0, 1.0, 0.1]];
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut gauss = move || {
        // sum of four uniforms: close enough to a normal for sensor noise
        let mut s = 0.0f32;
        for _ in 0..4 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            s += (seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
        }
        s * 1.732
    };
    let mut data = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let cam = if y < h / 2 {
                let ev = -9.0 + 10.5 * x as f32 / (w - 1) as f32;
                neutral.map(|c| c * ev.exp2())
            } else {
                let p = patches[x * patches.len() / w];
                let l = 0.04 + 0.5 * (y - h / 2) as f32 / (h / 2 - 1) as f32;
                p.map(|c| c * l)
            };
            let v = cam[[[0, 1], [1, 2]][y % 2][x % 2]] + noise * gauss();
            // (a sensor saturates: every sample of a clipped highlight reads the white level)
            data.push((256.0 + v * 15744.0).clamp(0.0, 16000.0) as u16);
        }
    }
    super::xmp::synthetic_dng_of(w, h, "RGGB", data, None, Default::default())
}

/// What a default export of the synthetic scene shows against the loupe's render: (mean, p95 ΔE00, preview stats,
/// export stats, chroma ratio export/preview), with the export's decoded profile origin and name.
fn synthetic_match(noise: f32, sliders: &[(&str, f64)], opts: serde_json::Value) -> (f64, f64, Stats, Stats, f64, lightcraft_codecs::SourceSpace) {
    // a folder per call: tests run at once (and the noise measurement's noise-free case) would remove each other's raw
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("lcc-export-match-{}-{call}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("scene-{}.dng", sliders.len()));
    std::fs::write(&path, synthetic_scene(noise)).unwrap();
    let mut s = Session::new().with_fs();
    s.execute("library.import", &json!({"paths": [path.to_string_lossy()]})).unwrap();
    let id = s.catalog.photos().next().unwrap().id;
    s.execute("library.select", &json!({"ids": [id.0]})).unwrap();
    for (c, v) in sliders {
        s.execute("develop.set", &json!({"control": c, "value": v})).unwrap();
    }
    // the loupe's render (a binned preview level of the mosaic), and the export of the full demosaiced raw
    let preview = s.render_job(id, 320, 320, false, true).expect("a render job").run().rendered.expect("the preview renders").image;
    let bytes = export_photo(&mut s, id, &ExportOptions::from_json(&opts), 1).expect("the export").bytes;
    let _ = std::fs::remove_dir_all(&dir);
    let d = lightcraft_codecs::decode(&bytes, lightcraft_codecs::DecodeOptions::default()).expect("the export decodes");
    let space = d.space.clone();
    let shown = fit_srgb(&d.to_srgb8(), preview.width, preview.height);
    let (m, p) = delta_e(&preview, &shown);
    let (a, b) = (stats(&preview), stats(&shown));
    (m, p, a, b, b.chroma / a.chroma, space)
}

/// The default export (sRGB JPEG) of a raw with deep shadows, clipped highlights and saturated colours looks like the
/// loupe: the same tone, range and saturation once shrunk to the loupe's size, tagged sRGB for colour-managed viewers.
/// The 16-bit TIFF and an edited photo too. (Measured on real raws by `real_photo_exports_match_the_preview`.)
#[test]
fn synthetic_raw_export_matches_the_preview() {
    for (label, sliders, opts) in [
        ("default JPEG", &[][..], json!({})),
        ("default TIFF 16", &[][..], json!({"format": "tiff", "bitDepth": 16})),
        ("edited JPEG", TYPICAL, json!({})),
    ] {
        let (m, p, a, b, chroma, space) = synthetic_match(0.0, sliders, opts);
        eprintln!("{label}: dE00 mean {m:.2} p95 {p:.2} chroma x{chroma:.3}");
        show("  preview", &a);
        show("  export", &b);
        assert_eq!(space.named, Some(lightcraft_codecs::NamedSpace::Srgb), "{label}: the export is sRGB");
        assert!(
            matches!(space.origin, lightcraft_codecs::SpaceOrigin::IccMatrixTrc | lightcraft_codecs::SpaceOrigin::Container),
            "{label}: the export carries its profile ({:?})",
            space.origin
        );
        assert!(m < 1.0 && p < 3.0, "{label}: the export looks like the loupe (dE00 mean {m:.2}, p95 {p:.2})");
        assert!((0.98..=1.02).contains(&chroma), "{label}: the export keeps the saturation (chroma x{chroma:.3})");
        assert!((a.y_lo - b.y_lo).abs() < 0.002 && (a.y_hi - b.y_hi).abs() < 0.02, "{label}: the export keeps the range ({a:?} → {b:?})");
        assert!((a.clipped - b.clipped).abs() < 0.02 && (a.crushed - b.crushed).abs() < 0.01, "{label}: as much clipped and crushed ({a:?} → {b:?})");
    }
}

/// A wide-gamut export keeps at least the sRGB export's saturation (read through its own embedded profile).
#[test]
fn synthetic_raw_p3_export_is_at_least_as_saturated() {
    let dir = std::env::temp_dir().join(format!("lcc-export-p3-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("scene.dng");
    std::fs::write(&path, synthetic_scene(0.0)).unwrap();
    let mut s = Session::new().with_fs();
    s.execute("library.import", &json!({"paths": [path.to_string_lossy()]})).unwrap();
    let id = s.catalog.photos().next().unwrap().id;
    let file = |s: &mut Session, o: serde_json::Value| export_photo(s, id, &ExportOptions::from_json(&o), 1).expect("the export").bytes;
    let srgb = lab_ours(&file(&mut s, json!({"format": "tiff", "bitDepth": 16})));
    let p3 = lab_ours(&file(&mut s, json!({"format": "tiff", "bitDepth": 16, "colorSpace": "p3"})));
    let _ = std::fs::remove_dir_all(&dir);
    let (m, _, chroma) = delta_e_lab(&srgb, &p3);
    eprintln!("P3 vs sRGB export: dE00 mean {m:.2} chroma x{chroma:.3}");
    assert!(chroma >= 0.999, "the P3 export is at least as saturated as the sRGB one (x{chroma:.3})");
}

/// How much sensor noise alone moves an export away from the loupe (no assertion: a measurement for the report).
#[test]
#[ignore]
fn synthetic_noise_measurement() {
    for noise in [0.0f32, 0.005, 0.01, 0.02] {
        let (m, p, a, b, chroma, _) = synthetic_match(noise, &[], json!({}));
        eprintln!("noise {noise}: dE00 mean {m:.2} p95 {p:.2} chroma x{chroma:.3}");
        show("  preview", &a);
        show("  export", &b);
    }
}
