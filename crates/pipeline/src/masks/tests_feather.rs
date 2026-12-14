//! Feather on masks that already exist: a Select Objects mask's Feather and a Radial Gradient's
//! Feather re-render the mask from the stored shape, so changing either later changes the whole
//! mask, not just what is added next. These check the result is the same at any output size (a
//! preview and an export draw the same edge), smooth (no steps from the model's coarse grid, no
//! ring past the edge), and the same in a zoomed view's window as in the whole frame.

use super::*;
use crate::PixelWindow;
use lightcraft_develop::{DevelopSettings, MaskComponent};

fn frame(w: usize, h: usize) -> Frame {
    Frame::new(w, h, &DevelopSettings::default(), true)
}

/// A model's segmentation on a `side²` grid: a disc of radius 0.25 (of the grid) in the middle,
/// its logits ±12 a cell inside and outside the contour (a confident model's crisp edge).
fn disc(side: usize) -> SegMask {
    let logits: Vec<f32> = (0..side * side)
        .map(|i| {
            let (x, y) = (((i % side) as f32 + 0.5) / side as f32, ((i / side) as f32 + 0.5) / side as f32);
            let r = ((x - 0.5).powi(2) + (y - 0.5).powi(2)).sqrt();
            (12.0 * (0.25 - r) * side as f32).clamp(-12.0, 12.0)
        })
        .collect();
    SegMask::from_logits(side, &logits)
}

fn object(feather: f64, edge: f64) -> MaskShape {
    MaskShape::Object { hint: vec![Point::new(0.5, 0.5)], exclude: vec![], seg: Some(disc(32)), detail: vec![], edge, rect: None, feather }
}

fn radial(feather: f64) -> MaskShape {
    MaskShape::Radial { center: Point::new(0.5, 0.5), rx: 0.3, ry: 0.2, angle: 0.0, feather, invert: false }
}

fn alpha(shape: &MaskShape, w: usize, h: usize) -> Plane {
    shape_alpha(shape, &frame(w, h), w, h, &Rgb32f::new(w, h), &Plane::new(w, h), 0.0, None)
}

/// Width (as a fraction of the long edge) of the 10 %..90 % transition along the middle row,
/// left of the centre.
fn edge_width(a: &Plane) -> f64 {
    let y = a.height / 2;
    let row: Vec<f32> = (0..a.width / 2).map(|x| a.get(x, y)).collect();
    let at = |level: f32| row.iter().position(|v| *v >= level).unwrap_or(row.len()) as f64;
    (at(0.9) - at(0.1)) / a.width.max(a.height) as f64
}

/// `a` box-averaged down by a whole factor `k`.
fn down(a: &Plane, k: usize) -> Plane {
    let (w, h) = (a.width / k, a.height / k);
    let mut out = Plane::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let mut s = 0.0;
            for dy in 0..k {
                for dx in 0..k {
                    s += a.get(x * k + dx, y * k + dy);
                }
            }
            out.data[y * w + x] = s / (k * k) as f32;
        }
    }
    out
}

fn max_diff(a: &Plane, b: &Plane) -> f32 {
    a.data.iter().zip(&b.data).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

// Given an existing Select Objects mask, raising its Feather widens its edge from the stored
// segmentation: a re-render with the new value, wider the higher it goes
#[test]
fn an_objects_feather_widens_its_existing_edge() {
    let widths: Vec<f64> = [0.0, 25.0, 50.0, 100.0].iter().map(|f| edge_width(&alpha(&object(*f, 0.0), 800, 600))).collect();
    assert!(widths.windows(2).all(|w| w[1] > w[0]), "wider with every step: {widths:?}");
    // Feather 100: a Gaussian of 2 % of the long edge, whose 10..90 % span is 2.56 σ
    assert!((widths[3] - 0.0512).abs() < 0.012, "Feather 100 spans ≈ 5 % of the long edge: {widths:?}");
}

// Given a feathered Select Objects mask or Radial Gradient, a small preview and a large export draw
// the same edge: the feather is a fraction of the photo, not a number of output pixels
#[test]
fn feather_is_the_same_at_any_output_size() {
    for (name, shape) in [
        ("object 30", object(30.0, 0.0)),
        ("object 100", object(100.0, 0.0)),
        ("radial 0", radial(0.0)),
        ("radial 50", radial(50.0)),
        ("radial 100", radial(100.0)),
    ] {
        let (small, big) = (alpha(&shape, 400, 300), alpha(&shape, 2400, 1800));
        let d = max_diff(&small, &down(&big, 6));
        // (a hard edge, Radial Feather 0, differs by how its anti-aliasing falls on the small grid)
        let ok = if name == "radial 0" { 0.5 } else { 0.03 };
        assert!(d <= ok, "{name}: preview vs export differ by {d:.4} (≤ {ok})");
        let (ws, wb) = (edge_width(&small), edge_width(&big));
        assert!((ws - wb).abs() <= 2.0 / 400.0, "{name}: edge {ws:.4} vs {wb:.4} of the long edge");
    }
}

// Given a feathered Select Objects mask from a coarse model grid, the feathered edge is round and
// even: no steps from the grid's cells along it, and no ring past the edge (it only falls off)
#[test]
fn a_feathered_object_edge_is_smooth_without_steps_or_a_halo() {
    let (w, h) = (1200, 1200);
    for f in [0.0, 50.0, 100.0] {
        let a = alpha(&object(f, 0.0), w, h);
        // along the circle where the edge is half way, the mask stays at the same level: a blocky
        // edge from the 32² grid would swing up and down from cell to cell
        let r = (0..w / 2).rev().find(|x| a.get(w / 2 + x, h / 2) >= 0.5).unwrap_or(0) as f64 + 0.5;
        let samples: Vec<f32> = (0..720)
            .map(|k| {
                let t = (k as f64 / 720.0) * std::f64::consts::TAU;
                let (x, y) = (w as f64 / 2.0 + r * t.cos(), h as f64 / 2.0 + r * t.sin());
                a.get((x as usize).min(w - 1), (y as usize).min(h - 1))
            })
            .collect();
        let (lo, hi) = samples.iter().fold((1.0f32, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(hi - lo < 0.12, "Feather {f}: the edge's level varies {lo:.3}..{hi:.3} along it");
        // from the centre outwards it only falls, to nothing: no bright ring outside
        let row: Vec<f32> = (w / 2..w).map(|x| a.get(x, h / 2)).collect();
        assert!(row.windows(2).all(|p| p[1] <= p[0] + 1e-4), "Feather {f}: rises again past the edge");
        assert!(row[row.len() - 1] < 1e-3 && row[0] > 0.999, "Feather {f}: full inside, nothing far out");
        // no banding or jumps: no step between neighbouring pixels steeper than the feather's
        // Gaussian (σ = Feather × 2 % of the long edge) is at its steepest, 1 / (σ √2π)
        if f > 0.0 {
            let sigma = f as f32 / 100.0 * 0.02 * w as f32;
            let steepest = 1.0 / (sigma * (std::f32::consts::TAU).sqrt());
            let step = row.windows(2).map(|p| (p[0] - p[1]).abs()).fold(0.0f32, f32::max);
            assert!(step <= 1.15 * steepest, "Feather {f}: a step of {step:.4} between neighbouring pixels (Gaussian: {steepest:.4})");
        }
    }
}

// Given a feathered Radial Gradient, its edge falls off smoothly at every Feather and the falloff
// gets wider with the value
#[test]
fn a_radial_gradients_feather_falls_off_smoothly() {
    let (w, h) = (2000, 1500);
    let mut last = 0.0;
    for f in [10.0, 50.0, 100.0] {
        let a = alpha(&radial(f), w, h);
        let width = edge_width(&a);
        assert!(width > last, "Feather {f}: wider than the lower value ({width:.4} vs {last:.4})");
        last = width;
        let row: Vec<f32> = (w / 2..w).map(|x| a.get(x, h / 2)).collect();
        assert!(row.windows(2).all(|p| p[1] <= p[0] + 1e-6), "Feather {f}: monotonic");
        // the falloff is a smoothstep over Feather % of the radius (0.3 of the long edge): no step
        // between neighbouring pixels steeper than its steepest, 1.5 / the band's width
        let band = f as f32 / 100.0 * 0.3 * w as f32;
        let step = row.windows(2).map(|p| (p[0] - p[1]).abs()).fold(0.0f32, f32::max);
        assert!(step <= 1.05 * 1.5 / band, "Feather {f}: a step of {step:.4} between neighbouring pixels");
    }
}

/// Largest difference (in codes of an 8-bit mask) between `visible` of the whole `fw × fh` alpha of
/// `shape` and the same pixels of the alpha evaluated on `win` alone.
fn window_error(shape: &MaskShape, fw: usize, fh: usize, visible: PixelWindow, win: PixelWindow) -> f32 {
    let full_frame = frame(fw, fh);
    let full = shape_alpha(shape, &full_frame, fw, fh, &Rgb32f::new(fw, fh), &Plane::new(fw, fh), 0.0, None);
    let wf = full_frame.window(fw, fh, win);
    let part = shape_alpha(shape, &wf, win.w, win.h, &Rgb32f::new(win.w, win.h), &Plane::new(win.w, win.h), 0.0, None);
    let mut worst = 0.0f32;
    for y in 0..visible.h {
        for x in 0..visible.w {
            let a = full.get(visible.x + x, visible.y + y);
            let b = part.get(visible.x - win.x + x, visible.y - win.y + y);
            worst = worst.max((a - b).abs());
        }
    }
    worst * 255.0
}

fn settings_with(shape: &MaskShape) -> DevelopSettings {
    let mut s = DevelopSettings::default();
    s.masks.push(Mask {
        id: 1,
        components: vec![MaskComponent { name: None, op: MaskOp::Add, invert: false, shape: shape.clone() }],
        ..Default::default()
    });
    s
}

// Given a zoomed view, the window the loupe asks for (the visible part plus the margin
// `region::margin_for` gives, 4.5 % of the frame's long edge at its tightest) is grown by how far a
// feathered selection's blur reads (`window_for_reads`), so its edge is drawn as in the whole frame.
// Before, Feather 100 with Edge 100 (σ 2.8 % of the long edge) read past that margin: 4 codes of
// an 8-bit mask view off at the visible edge.
#[test]
fn a_zoomed_window_draws_the_same_feathered_edge_as_the_whole_frame() {
    let (fw, fh) = (3000, 2250);
    let margin = (fw as f64 * 0.045) as usize;
    // the visible part straddles the object's left edge
    let visible = PixelWindow { x: 700, y: 800, w: 600, h: 600 };
    let asked = PixelWindow { x: visible.x - margin, y: visible.y - margin, w: visible.w + 2 * margin, h: visible.h + 2 * margin };
    for shape in [object(100.0, 0.0), object(100.0, 100.0), object(30.0, 60.0), radial(100.0)] {
        let s = settings_with(&shape);
        let grown = window_for_reads(&s, fw, fh, fw as f64, asked);
        let err = window_error(&shape, fw, fh, visible, grown);
        assert!(err <= 0.5, "{shape:?}: the window differs from the whole frame by {err:.2} codes");
    }
    // without the growth the strongest blur was off (what the loupe drew before)
    assert!(window_error(&object(100.0, 100.0), fw, fh, visible, asked) > 2.0);
    // a mask with nothing to blur leaves the window as asked
    for shape in [object(0.0, 0.0), object(0.0, -50.0), radial(100.0)] {
        assert_eq!(window_for_reads(&settings_with(&shape), fw, fh, fw as f64, asked), asked, "{shape:?}");
    }
    // nor does a hidden one
    let mut hidden = settings_with(&object(100.0, 100.0));
    hidden.masks[0].visible = false;
    assert_eq!(window_for_reads(&hidden, fw, fh, fw as f64, asked), asked);
}

// Given a whole render with a zoomed window, its pixels are the same as the whole frame's with a
// feathered Select Objects mask brightening the photo: the render grows its own window
#[test]
fn a_windowed_render_matches_the_whole_render_with_a_feathered_object() {
    use crate::{RenderRequest, SourceInfo, render};
    let (fw, fh) = (1800, 1200);
    let src = Rgb32f::from_fn(480, 320, |x, y| [0.1 + 0.3 * x as f32 / 480.0, 0.2, 0.1 + 0.3 * y as f32 / 320.0]);
    let mut s = settings_with(&object(100.0, 100.0));
    s.masks[0].adjust.exposure = 2.0;
    let req = RenderRequest::fit(fw, fh);
    let full = render(&src, &SourceInfo::default(), &s, &req).image;
    let margin = (fw as f64 * 0.045) as usize;
    let visible = PixelWindow { x: 420, y: 480, w: 360, h: 240 };
    let win = PixelWindow { x: visible.x - margin, y: visible.y - margin, w: visible.w + 2 * margin, h: visible.h + 2 * margin };
    let part = render(&src, &SourceInfo::default(), &s, &RenderRequest { window: Some(win), ..req }).image;
    assert_eq!((part.width, part.height), (win.w, win.h));
    let mut worst = 0u8;
    for y in 0..visible.h {
        for x in 0..visible.w {
            let (a, b) = (full.get(visible.x + x, visible.y + y), part.get(margin + x, margin + y));
            worst = (0..3).map(|k| a[k].abs_diff(b[k])).fold(worst, u8::max);
        }
    }
    assert!(worst <= 1, "the window is {worst} codes off the whole render");
}

// Given a Select Objects mask with Feather on a whole mask (with Refine Edges and the mask's
// Amount), the mask's evaluation keeps the feather: it reaches the alpha the adjustments use
#[test]
fn the_masks_alpha_carries_the_components_feather() {
    let (w, h) = (600, 450);
    let mask = |f: f64| Mask {
        id: 1,
        components: vec![MaskComponent { name: None, op: MaskOp::Add, invert: false, shape: object(f, 0.0) }],
        ..Default::default()
    };
    let eval = |f: f64| evaluate_one(&mask(f), &frame(w, h), w, h, &Rgb32f::new(w, h), &Plane::new(w, h), 0.0, None);
    let (hard, soft) = (eval(0.0), eval(100.0));
    assert!(edge_width(&soft) > 3.0 * edge_width(&hard), "{} vs {}", edge_width(&soft), edge_width(&hard));
}

/// Time to evaluate a Feather 100 Select Objects mask at a 2560 px preview, what one step of a
/// Feather drag costs (run with `--ignored --nocapture` to see it).
#[test]
#[ignore]
fn feather_drag_step_cost() {
    let (w, h) = (2560, 1707);
    let f = frame(w, h);
    let (img, l) = (Rgb32f::new(w, h), Plane::new(w, h));
    for feather in [0.0, 50.0, 100.0] {
        let shape = object(feather, 0.0);
        let _ = shape_alpha(&shape, &f, w, h, &img, &l, 0.0, None);
        let t = std::time::Instant::now();
        for _ in 0..5 {
            let _ = shape_alpha(&shape, &f, w, h, &img, &l, 0.0, None);
        }
        println!("object feather {feather}: {:.1} ms per evaluation at {w}×{h}", t.elapsed().as_secs_f64() * 1000.0 / 5.0);
    }
}

// Given a brush mask, each stroke keeps the Feather it was painted with (Lightroom's brush: the
// Feather slider sets the next stroke's), and a stroke's feathered edge is the same at any size
#[test]
fn brush_strokes_keep_their_own_feather_at_any_size() {
    let stroke =
        |y: f64, feather: f64| BrushStroke { points: vec![Point::new(0.2, y), Point::new(0.8, y)], size: 0.04, feather, ..Default::default() };
    // (Feather 0 is a hard step with no anti-aliasing: a preview's pixel on the edge is all in or
    // all out where an export's 6 × 6 pixels are part covered, so only its feathered values compare)
    for f in [90.0, 50.0, 25.0] {
        let one = MaskShape::Brush { strokes: vec![stroke(0.5, f)] };
        let d = max_diff(&alpha(&one, 400, 300), &down(&alpha(&one, 2400, 1800), 6));
        assert!(d <= 0.03, "Feather {f}: preview vs export differ by {d:.3}");
    }
    let soft_then_hard = MaskShape::Brush { strokes: vec![stroke(0.3, 90.0), stroke(0.7, 0.0)] };
    let big = alpha(&soft_then_hard, 2400, 1800);
    // across each stroke (a column through its middle): the soft one ramps over most of its
    // radius, the hard one over a pixel or two
    let ramp = |a: &Plane, y_mid: f64| {
        let (x, cy) = (a.width / 2, (y_mid * a.height as f64) as usize);
        (0..cy).rev().take_while(|y| a.get(x, *y) > 0.05).filter(|y| a.get(x, *y) < 0.95).count() as f64 / a.width as f64
    };
    let (soft, hard) = (ramp(&big, 0.3), ramp(&big, 0.7));
    assert!(soft > 0.025 && hard < 0.003, "soft stroke ramps over {soft:.4}, hard over {hard:.4} of the width");
}
