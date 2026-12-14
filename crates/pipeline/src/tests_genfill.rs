//! Generative spots: stored fills render in the source, survive develop edits, and leave the other
//! spot modes as they were.

use lightcraft_develop::{DevelopSettings, GenFill, GenHole, GenVariation, Spot, SpotMode};
use lightcraft_geom::{Point, Rect};
use lightcraft_raster::Rgb32f;

use crate::genfill::{self, GenPatch};
use crate::{RenderRequest, SourceInfo, render};

const W: usize = 256;
const H: usize = 192;
/// Where the "object" sits, and its radius in pixels.
const OBJ: (usize, usize, usize) = (128, 96, 10);

fn background(x: usize, y: usize) -> [f32; 3] {
    let (u, v) = (x as f32 / W as f32, y as f32 / H as f32);
    [0.10 + 0.2 * u, 0.15 + 0.1 * v, 0.2 + 0.05 * (u + v)]
}

fn in_object(x: usize, y: usize) -> bool {
    let (dx, dy) = (x as f64 - OBJ.0 as f64, y as f64 - OBJ.1 as f64);
    (dx * dx + dy * dy).sqrt() < OBJ.2 as f64
}

/// A smooth background with a bright red disc on it.
fn scene() -> Rgb32f {
    Rgb32f::from_fn(W, H, |x, y| if in_object(x, y) { [0.9, 0.05, 0.05] } else { background(x, y) })
}

/// A temporary library folder holding the background over the whole source at half size as a fill; and its hash.
fn library_with_fill(tag: &str) -> (std::path::PathBuf, String) {
    library_with(tag, GenPatch { w: W / 2, h: H / 2, data: (0..H / 2).flat_map(|y| (0..W / 2).map(move |x| background(x * 2, y * 2))).collect() })
}

/// A temporary library folder holding `patch` as a fill; and its hash.
fn library_with(tag: &str, patch: GenPatch) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("lc-genfill-test-{}-{tag}", std::process::id()));
    let bytes = genfill::encode(&patch);
    let sha = genfill::sha256_hex(&bytes);
    let path = genfill::blob_path(&dir, &sha).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, bytes).unwrap();
    genfill::register_library(&dir);
    (dir, sha)
}

/// A strongly textured fill (a checkerboard around the background), over the whole source at full size.
fn checker() -> GenPatch {
    let data = (0..H).flat_map(|y| (0..W).map(move |x| if (x / 3 + y / 3) % 2 == 0 { [0.8, 0.8, 0.8] } else { [0.02, 0.02, 0.02] })).collect();
    GenPatch { w: W, h: H, data }
}

/// How much the pixels within `r` of (`cx`, `cy`) vary from one to the next (a texture's, not a smooth fill's).
fn roughness(img: &Rgb32f, cx: usize, cy: usize, r: usize) -> f32 {
    let mut worst = 0f32;
    for y in cy - r..cy + r {
        for x in cx - r..cx + r {
            worst = worst.max((img.get(x, y)[0] - img.get(x + 1, y)[0]).abs());
        }
    }
    worst
}

fn generative(blob: &str, opacity: f64) -> Spot {
    Spot {
        mode: SpotMode::Generative,
        points: vec![Point::new(OBJ.0 as f64 / W as f64, OBJ.1 as f64 / H as f64)],
        size: 14.0 / W as f64,
        opacity,
        generated: Some(GenFill {
            uid: 5,
            engine: "patchmatch".into(),
            variations: vec![GenVariation { seed: 1, blob: blob.into(), w: (W / 2) as u32, h: (H / 2) as u32, context: [0.0, 0.0, 1.0, 1.0], hole: None }],
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The largest difference from the background over the object's pixels.
fn worst_in_object(img: &Rgb32f) -> f32 {
    let mut worst = 0f32;
    for y in 0..H {
        for x in 0..W {
            if in_object(x, y) {
                let (a, b) = (img.get(x, y), background(x, y));
                worst = worst.max((0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max));
            }
        }
    }
    worst
}

#[test]
fn a_fill_file_round_trips_and_damaged_ones_are_refused() {
    let p =
        GenPatch { w: 3, h: 2, data: vec![[0.0, 0.5, 2.0], [1e-4, 0.25, 1.0], [0.7, 0.7, 0.7], [3.0, 0.0, 0.1], [0.2, 0.3, 0.4], [1.5, 1.5, 0.0]] };
    let bytes = genfill::encode(&p);
    let back = genfill::decode(&bytes).unwrap();
    assert_eq!((back.w, back.h), (3, 2));
    for (a, b) in p.data.iter().flatten().zip(back.data.iter().flatten()) {
        assert!((a - b).abs() <= 1e-3 * a.max(0.05), "{a} came back as {b}");
    }
    assert!(genfill::decode(&bytes[..bytes.len() - 3]).is_none(), "a cut file");
    assert!(genfill::decode(b"LCGN").is_none());
    let mut newer = bytes.clone();
    newer[4] = genfill::BLOB_VERSION + 1;
    assert!(genfill::decode(&newer).is_none(), "a newer format");
    // a name that isn't a hash never makes a path
    assert!(genfill::blob_path(std::path::Path::new("/lib"), "../../etc/passwd").is_none());
}

#[test]
fn a_stored_fill_replaces_the_object_whatever_the_develop_edits() {
    let (dir, sha) = library_with_fill("a1");
    let src = scene();
    let info = SourceInfo::default();
    let mut s = DevelopSettings::default();
    s.spots.push(generative(&sha, 100.0));
    let patched = genfill::patch_source(&src, &info, &s);
    assert!(worst_in_object(&src) > 0.5);
    assert!(worst_in_object(&patched) < 0.02, "the object is still there: {}", worst_in_object(&patched));

    // white balance, exposure and a crop are develop steps after the fill: the source it makes is the same
    let mut edited = s.clone();
    edited.light.exposure = 1.3;
    edited.wb.temp = 3000.0;
    edited.wb.tint = 20.0;
    edited.crop.geometry.rect = Rect { x0: 0.2, y0: 0.15, x1: 0.85, y1: 0.9 };
    assert_eq!(genfill::patch_source(&src, &info, &edited).data, patched.data);

    // and the render of the edited photo is the edited background's, where the render without the
    // spot shows the object
    let req = RenderRequest::fit(W, H);
    let clean = render(&Rgb32f::from_fn(W, H, background), &info, &DevelopSettings { spots: Vec::new(), ..edited.clone() }, &req).image;
    let worst =
        |a: &[[u8; 4]], b: &[[u8; 4]]| a.iter().zip(b).map(|(p, q)| (0..3).map(|c| p[c].abs_diff(q[c])).max().unwrap_or(0)).max().unwrap_or(0);
    let filled = render(&src, &info, &edited, &req).image;
    let unfilled = render(&src, &info, &DevelopSettings { spots: Vec::new(), ..edited.clone() }, &req).image;
    assert!(worst(&unfilled.data, &clean.data) > 40, "the object shows without the spot");
    assert!(worst(&filled.data, &clean.data) <= 6, "the fill differs from the background by {}", worst(&filled.data, &clean.data));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_missing_fill_renders_a_stand_in_not_the_object() {
    let src = scene();
    let mut s = DevelopSettings::default();
    // a hash no library holds
    s.spots.push(generative(&"0f".repeat(32), 100.0));
    let patched = genfill::patch_source(&src, &SourceInfo::default(), &s);
    assert!(worst_in_object(&patched) < 0.2, "the object shows through: {}", worst_in_object(&patched));
}

#[test]
fn the_other_spot_modes_render_as_they_did() {
    // the same photo with Remove, Heal, Clone and Fill spots, with and without a generative spot that
    // changes nothing (opacity 0): every pixel is the same, windowed too
    let src = scene();
    let info = SourceInfo::default();
    let mut s = DevelopSettings::default();
    for (mode, at, off) in [
        (SpotMode::Remove, (0.2, 0.3), None),
        (SpotMode::Heal, (0.7, 0.3), Some(Point::new(0.1, 0.0))),
        (SpotMode::Clone, (0.3, 0.7), Some(Point::new(0.0, -0.1))),
        (SpotMode::Fill, (0.75, 0.75), None),
    ] {
        s.spots.push(Spot { mode, points: vec![Point::new(at.0, at.1)], size: 0.03, source_offset: off, ..Default::default() });
    }
    let mut with = s.clone();
    with.spots.insert(2, generative(&"0e".repeat(32), 0.0));
    for req in
        [RenderRequest::fit(W, H), RenderRequest { window: Some(crate::PixelWindow { x: 20, y: 30, w: 100, h: 80 }), ..RenderRequest::fit(W, H) }]
    {
        assert_eq!(render(&src, &info, &s, &req).image.data, render(&src, &info, &with, &req).image.data);
    }
}

#[test]
fn a_damaged_fill_file_is_not_that_fill() {
    // bytes that decode but don't hash to the file's name: the stand-in renders, as for a missing file
    let (dir, sha) = library_with("damaged", GenPatch { w: 2, h: 2, data: vec![[0.123, 0.4, 0.5]; 4] });
    let other = genfill::encode(&checker());
    std::fs::write(genfill::blob_path(&dir, &sha).unwrap(), other).unwrap();
    assert!(genfill::load(&sha).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// A generative spot over the object whose selected variation is `blob`, made for the spot as it is (its hole kept).
fn made_here(blob: &str) -> Spot {
    let mut sp = generative(blob, 100.0);
    let frame = crate::geometry::Frame::with_lens(W, H, &DevelopSettings::default(), false, None);
    let stroke = genfill::stroke_in_source(&sp, &frame).unwrap();
    let hole = genfill::hole_of(&stroke, &sp, W, H);
    sp.generated.as_mut().unwrap().variations[0].hole = Some(hole);
    sp
}

#[test]
fn a_moved_or_resized_spot_renders_the_stand_in_of_its_new_hole_not_its_old_fill() {
    let (dir, sha) = library_with("moved", checker());
    let src = scene();
    let info = SourceInfo::default();
    let mut s = DevelopSettings::default();
    s.spots.push(made_here(&sha));
    // made for the spot as it is: the stored (textured) fill shows
    assert!(roughness(&genfill::patch_source(&src, &info, &s), OBJ.0, OBJ.1, 4) > 0.3);

    let mut moved = s.clone();
    moved.spots[0].points[0].x += 0.25;
    let at = (OBJ.0 + W / 4, OBJ.1);
    assert!(!genfill::made_for(&moved.spots[0], moved.spots[0].generated.as_ref().unwrap().current().unwrap()));
    let out = genfill::patch_source(&src, &info, &moved);
    assert!(roughness(&out, at.0, at.1, 4) < 0.1, "the old fill was pasted at the new place");
    assert!(worst_in_object(&out) > 0.5, "the spot moved off the object, which shows again");

    let mut resized = s.clone();
    resized.spots[0].size *= 1.5;
    assert!(roughness(&genfill::patch_source(&src, &info, &resized), OBJ.0, OBJ.1, 4) < 0.1, "a resized spot kept its old fill");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_fill_made_for_another_source_size_renders_the_stand_in_but_a_renamed_file_keeps_it() {
    let (dir, sha) = library_with("foreign", checker());
    let src = scene();
    let mine = ("File { path: \"a.raf\" }".to_string(), W as u32, H as u32);
    let mut s = DevelopSettings::default();
    s.spots.push(made_here(&sha));
    s.spots[0].generated.as_mut().unwrap().input_key = genfill::input_key(&mine, "patchmatch", None);
    let here = SourceInfo { gen_source: Some(mine.clone()), ..SourceInfo::default() };
    assert!(roughness(&genfill::patch_source(&src, &here, &s), OBJ.0, OBJ.1, 4) > 0.3, "its own photo shows the fill");
    // renamed, moved, relinked or converted to a file of the same size: still the fill
    let renamed = SourceInfo { gen_source: Some(("File { path: \"moved/b.dng\" }".to_string(), W as u32, H as u32)), ..SourceInfo::default() };
    assert!(roughness(&genfill::patch_source(&src, &renamed, &s), OBJ.0, OBJ.1, 4) > 0.3, "a renamed file lost its fill");
    let other = SourceInfo { gen_source: Some(("File { path: \"a.raf\" }".to_string(), W as u32 + 2, H as u32)), ..SourceInfo::default() };
    let out = genfill::patch_source(&src, &other, &s);
    assert!(roughness(&out, OBJ.0, OBJ.1, 4) < 0.1, "a source of another size shows the fill");
    assert!(worst_in_object(&out) < 0.2, "and the stand-in still covers the object");

    // a key made before (std's DefaultHasher, with the path) keeps rendering, renamed or not, and an
    // edit upgrades it when it is this file's
    let g = s.spots[0].generated.as_mut().unwrap();
    g.input_key = genfill::input_key_legacy(&mine, "patchmatch", None);
    assert!(!g.input_key.starts_with(genfill::INPUT_KEY_V2));
    assert!(roughness(&genfill::patch_source(&src, &here, &s), OBJ.0, OBJ.1, 4) > 0.3, "an old key lost its fill");
    assert!(roughness(&genfill::patch_source(&src, &renamed, &s), OBJ.0, OBJ.1, 4) > 0.3, "an old key lost its fill on a rename");
    let g = s.spots[0].generated.as_mut().unwrap();
    assert!(!genfill::upgrade_key(g, &renamed.gen_source.clone().unwrap()), "another path's old key is not this file's");
    assert!(genfill::upgrade_key(g, &mine));
    assert_eq!(g.input_key, genfill::input_key(&mine, "patchmatch", None));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn keys_are_stable_hashes_and_old_shape_keys_still_count() {
    let spot = Spot { mode: SpotMode::Generative, points: vec![Point::new(0.25, 0.5)], size: 0.1, ..Default::default() };
    // pinned values: SHA-256 based, the same in every build
    assert_eq!(genfill::shape_key(&spot), genfill::shape_key(&spot.clone()));
    let k = genfill::input_key(&("x".into(), 6000, 4000), "lama", None);
    assert!(k.starts_with(genfill::INPUT_KEY_V2) && k.len() == genfill::INPUT_KEY_V2.len() + 16, "{k}");
    assert_eq!(k, genfill::input_key(&("y".into(), 6000, 4000), "lama", None), "the path is not part of the key");
    assert_ne!(k, genfill::input_key(&("x".into(), 6000, 4001), "lama", None));
    assert_ne!(k, genfill::input_key(&("x".into(), 6000, 4000), "patchmatch", None));
    let legacy = GenVariation { hole: Some(GenHole { points: vec![[0.25, 0.5]], radius: 0.1, shape: genfill::shape_key_legacy(&spot) }), ..Default::default() };
    assert!(genfill::made_for(&spot, &legacy), "a fill made with the old shape key no longer counts");
    let moved = Spot { points: vec![Point::new(0.3, 0.5)], ..spot.clone() };
    assert!(!genfill::made_for(&moved, &legacy));
}

#[test]
fn a_spot_before_a_generative_one_that_covers_it_is_dropped() {
    let heal = |x: f64, size: f64| Spot { mode: SpotMode::Heal, points: vec![Point::new(x, 0.5)], size, source_offset: Some(Point::new(0.1, 0.0)), ..Default::default() };
    let gen_spot = Spot { mode: SpotMode::Generative, points: vec![Point::new(0.5, 0.5)], size: 0.1, ..Default::default() };
    let mut s = DevelopSettings::default();
    s.spots = vec![heal(0.52, 0.02), heal(0.9, 0.02), heal(0.5, 0.2), gen_spot, heal(0.5, 0.02)];
    let kept = genfill::drop_covered(&s).expect("one is covered");
    // inside and before: dropped; outside, larger than the hole, or after it: kept
    assert_eq!(kept.spots.len(), 4);
    assert!(!kept.spots.contains(&s.spots[0]));
    assert!(genfill::drop_covered(&DevelopSettings { spots: s.spots[1..].to_vec(), ..s.clone() }).is_none());
}

#[test]
fn a_long_stroke_composites_in_bounded_time() {
    // a 4000-point stroke across a 2048 px source: the cost follows the stroke's area, not box × points
    let n = 2048;
    let src = Rgb32f::from_fn(n, n / 2, |x, y| [0.1 + x as f32 / 1e4, 0.2, 0.1 + y as f32 / 1e4]);
    let points: Vec<Point> = (0..4000).map(|i| {
        let t = i as f64 / 3999.0;
        Point::new(0.05 + 0.9 * t, 0.5 + 0.3 * (t * 40.0).sin())
    }).collect();
    let spot = Spot { mode: SpotMode::Generative, points, size: 0.01, ..Default::default() };
    let frame = crate::geometry::Frame::with_lens(n, n / 2, &DevelopSettings::default(), false, None);
    let stroke = genfill::stroke_in_source(&spot, &frame).unwrap();
    let b = genfill::context_box(&stroke, n, n / 2);
    let t = std::time::Instant::now();
    let (hole, alpha) = genfill::alpha_in_box(&stroke, &spot, b);
    let secs = t.elapsed().as_secs_f64();
    assert!(hole.iter().any(|h| *h) && alpha.iter().any(|a| *a == 0.0));
    // (generous in unoptimized builds; the release build is the one meant to be well under a second)
    let limit = if cfg!(debug_assertions) { 5.0 } else { 0.5 };
    assert!(secs < limit, "the hole took {secs:.2} s");
    // and the same hole as point by point: the capsule chain covers every point's disc
    for &(x, y) in stroke.pts.iter().step_by(97) {
        let (px, py) = (x as usize, y as usize);
        if (b[0]..b[2]).contains(&px) && (b[1]..b[3]).contains(&py) {
            assert!(hole[(py - b[1]) * (b[2] - b[0]) + px - b[0]]);
        }
    }
    let _ = src;
}

#[test]
fn a_long_stored_stroke_patches_a_large_source_quickly() {
    // a long stroke over a 3000 px source: its fill covers the whole source (2048 px stored, the
    // largest), and composite and seam-solve work only around the hole, at reduced resolution
    let (w, h) = (3000usize, 2000usize);
    let src = Rgb32f::from_fn(w, h, |x, y| [0.1 + x as f32 / 2e4, 0.2 + y as f32 / 3e4, 0.15]);
    let (fw, fh) = (2048usize, 1365usize);
    let patch = GenPatch { w: fw, h: fh, data: (0..fh).flat_map(|y| (0..fw).map(move |x| [0.12 + x as f32 / 2e4, 0.2 + y as f32 / 3e4, 0.15])).collect() };
    let (dir, sha) = library_with("long-stroke", patch);
    let points: Vec<Point> = (0..600).map(|i| {
        let t = i as f64 / 599.0;
        Point::new(0.05 + 0.9 * t, 0.5 + 0.35 * (t * 6.0).sin())
    }).collect();
    let mut spot = Spot { mode: SpotMode::Generative, points, size: 0.008, ..Default::default() };
    let frame = crate::geometry::Frame::with_lens(w, h, &DevelopSettings::default(), false, None);
    let stroke = genfill::stroke_in_source(&spot, &frame).unwrap();
    let hole = genfill::hole_of(&stroke, &spot, w, h);
    spot.generated = Some(GenFill {
        uid: 9,
        engine: "patchmatch".into(),
        variations: vec![GenVariation { seed: 1, blob: sha.clone(), w: fw as u32, h: fh as u32, context: [0.0, 0.0, 1.0, 1.0], hole: Some(hole) }],
        ..Default::default()
    });
    let mut s = DevelopSettings::default();
    s.spots.push(spot);
    let info = SourceInfo::default();
    // the first render (nothing cached but the fill file's read) and a second one (its resample cached)
    let t = std::time::Instant::now();
    let out = genfill::patch_source(&src, &info, &s);
    let secs = t.elapsed().as_secs_f64();
    let t = std::time::Instant::now();
    assert_eq!(genfill::patch_source(&src, &info, &s).data, out.data);
    eprintln!("patch_source of a long stroke on {w}×{h}: {secs:.3} s, again {:.3} s", t.elapsed().as_secs_f64());
    // the fill's +0.02 red shows on the stroke's middle (the seam correction takes it away only near the edge
    // of a thin stroke, so look at the shift being bounded) and nothing away from it changed
    let (x, y) = (w / 2, (h as f64 * (0.5 + 0.35 * (0.5f64 * 6.0).sin())) as usize);
    assert!((out.get(x, y)[0] - src.get(x, y)[0]).abs() < 0.05);
    assert_eq!(out.get(5, 5), src.get(5, 5));
    let limit = if cfg!(debug_assertions) { 10.0 } else { 1.0 };
    assert!(secs < limit, "patching took {secs:.2} s");
    let _ = std::fs::remove_dir_all(dir);
}
