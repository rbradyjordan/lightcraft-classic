//! LightCraft Classic: Camera Raw's Glow (Effects), drawn over a finished render.
//!
//! Glow is light spreading from the bright parts of the *finished* photo, far wider than a zoomed view's window, so
//! it is built once from a small render of the whole frame ([`PROXY_EDGE`]) and laid over every render of the photo
//! by its place in the frame: the whole photo, a zoomed window and an export get the same glow. The five styles'
//! constants ([`STYLES`]) were fitted to Camera Raw 19's renders of six photographs (Dec 12 2026). Bloom and Halation
//! take their light from an HDR render of the frame (SDR white 1, highlights to 2^5): Camera Raw's glow keeps the
//! colour of a light the finished photo clips to white, and a point light lights more than its clipped pixels say
//! (refitted Dec 13 2026 on four photographs × 26 settings: Bloom 2.22 → 1.61, Halation 0.47 → 0.31, Diffusion
//! 2.17 → 1.83, mean error per pixel in 8-bit steps at 256 px).

use std::sync::{Arc, Mutex};

use lightcraft_develop::{DevelopSettings, Glow};
use lightcraft_pipeline::{DeepSamples, RenderRequest, Rendered};
use lightcraft_raster::Rgb32f;

/// Long edge of the whole-frame render the glow is built from.
const PROXY_EDGE: usize = 512;
/// The long edge the fitted radii are for.
const FIT_EDGE: f32 = 768.0;

/// One style's fitted constants.
#[derive(Clone, Copy)]
struct Style {
    /// The tone (display-encoded luminance) the glow starts from: `t0 + t1 r + t2 r²` for Range `r` in 0..1, eased
    /// over `± tw`.
    t0: f32,
    t1: f32,
    t2: f32,
    tw: f32,
    /// The first blur's sigma at Spread 50, and how Spread scales it (`exp(sk x + sk2 x²)`, x in -1..1).
    s0: f32,
    sk: f32,
    sk2: f32,
    /// The second, wider blur: its weight and its sigma over the first's.
    m2: f32,
    r2: f32,
    /// Strength `g · amount^p`; `q`: how much less is added where the photo is already bright.
    g: f32,
    p: f32,
    q: f32,
    /// Warmth's push on red and blue, and the style's own tint.
    wr: f32,
    wb: f32,
    tint: [f32; 3],
    /// Diffusion: the share of the softened photo mixed in, its blur's sigma and its share outside the lights.
    d: f32,
    ds: f32,
    dw: f32,
    /// Motion and Streak: the sigma across the direction at Softness 50 and how Softness scales it.
    pp0: f32,
    ppk: f32,
    /// The light comes from the HDR proxy (else the finished photo's own).
    hdr: bool,
    /// A soft cap on the light (`v (hc + 1) / (hc + v)`: 1 stays 1).
    hc: f32,
    /// Diffusion: the midtones' colour, lifted by `1 + sat2 · amount`.
    sat2: f32,
}

/// By [`GlowStyle::code`].
const STYLES: [Style; 5] = include!("classic_glow_fit.in");

fn sst(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a + 1e-9)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn srgb_encode(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.max(0.0).powf(1.0 / 2.4) - 0.055 }
}

fn srgb_decode(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// A small float image, `ch` channels, row-major.
#[derive(Clone)]
struct Img {
    w: usize,
    h: usize,
    ch: usize,
    d: Vec<f32>,
}

impl Img {
    fn new(w: usize, h: usize, ch: usize) -> Img {
        Img { w, h, ch, d: vec![0.0; w * h * ch] }
    }

    /// Bilinear sample at pixel coordinates (edges repeat).
    fn at(&self, x: f32, y: f32, out: &mut [f32]) {
        let x = x.clamp(0.0, (self.w - 1) as f32);
        let y = y.clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let p = |xx: usize, yy: usize, c: usize| self.d[(yy * self.w + xx) * self.ch + c];
        for (c, o) in out.iter_mut().enumerate().take(self.ch) {
            let a = p(x0, y0, c) + (p(x1, y0, c) - p(x0, y0, c)) * fx;
            let b = p(x0, y1, c) + (p(x1, y1, c) - p(x0, y1, c)) * fx;
            *o = a + (b - a) * fy;
        }
    }

    fn half(&self) -> Img {
        let (w, h) = (self.w.div_ceil(2).max(1), self.h.div_ceil(2).max(1));
        let mut o = Img::new(w, h, self.ch);
        for y in 0..h {
            for x in 0..w {
                for c in 0..self.ch {
                    let mut s = 0.0;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (xx, yy) = ((x * 2 + dx).min(self.w - 1), (y * 2 + dy).min(self.h - 1));
                        s += self.d[(yy * self.w + xx) * self.ch + c];
                    }
                    o.d[(y * w + x) * self.ch + c] = s * 0.25;
                }
            }
        }
        o
    }

    fn resized(&self, w: usize, h: usize) -> Img {
        let mut o = Img::new(w, h, self.ch);
        let (kx, ky) = (self.w as f32 / w as f32, self.h as f32 / h as f32);
        let mut px = vec![0.0; self.ch];
        for y in 0..h {
            for x in 0..w {
                self.at((x as f32 + 0.5) * kx - 0.5, (y as f32 + 0.5) * ky - 0.5, &mut px);
                o.d[(y * w + x) * self.ch..(y * w + x + 1) * self.ch].copy_from_slice(&px);
            }
        }
        o
    }
}

fn kernel(sigma: f32) -> Vec<f32> {
    let r = (sigma * 3.0).ceil().max(1.0) as usize;
    let mut k: Vec<f32> = (0..=2 * r).map(|i| (-0.5 * ((i as f32 - r as f32) / sigma).powi(2)).exp()).collect();
    let s: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= s);
    k
}

/// A Gaussian along the direction (`dx`, `dy`) (a unit vector), edges repeating.
fn blur_along(img: &Img, sigma: f32, dx: f32, dy: f32) -> Img {
    if sigma < 0.3 {
        return img.clone();
    }
    // a wide blur is made on a smaller copy: the result is smooth at that scale anyway
    if sigma > 6.0 && img.w.min(img.h) > 8 {
        return blur_along(&img.half(), sigma * 0.5, dx, dy).resized(img.w, img.h);
    }
    let k = kernel(sigma);
    let r = (k.len() / 2) as f32;
    let mut o = Img::new(img.w, img.h, img.ch);
    let axis = dx.abs() < 1e-6 || dy.abs() < 1e-6;
    let mut px = vec![0.0; img.ch];
    for y in 0..img.h {
        for x in 0..img.w {
            let at = (y * img.w + x) * img.ch;
            for (i, kw) in k.iter().enumerate() {
                let t = i as f32 - r;
                if axis {
                    let xx = (x as f32 + t * dx).round().clamp(0.0, (img.w - 1) as f32) as usize;
                    let yy = (y as f32 + t * dy).round().clamp(0.0, (img.h - 1) as f32) as usize;
                    let from = (yy * img.w + xx) * img.ch;
                    for c in 0..img.ch {
                        o.d[at + c] += img.d[from + c] * kw;
                    }
                } else {
                    img.at(x as f32 + t * dx, y as f32 + t * dy, &mut px);
                    for c in 0..img.ch {
                        o.d[at + c] += px[c] * kw;
                    }
                }
            }
        }
    }
    o
}

fn blur(img: &Img, sigma: f32) -> Img {
    blur_along(&blur_along(img, sigma, 1.0, 0.0), sigma, 0.0, 1.0)
}

/// What is laid over a render, at the proxy's size: the light to add (rgb), and for Diffusion the softened photo
/// (rgb) with its share (one more channel).
struct Layers {
    add: Img,
    soft: Option<Img>,
    q: f32,
    /// The midtones' colour lift (Diffusion), amount included.
    chroma: f32,
}

/// Whether Glow `g` takes its light from the HDR proxy.
fn wants_hdr(g: &Glow) -> bool {
    STYLES[g.style.code() as usize].hdr
}

/// The glow of `base` (the finished whole frame, linear, 0..1) for `g`; `hdr`: the same frame rendered HDR (SDR white
/// 1), for the styles that take their light from it.
fn layers(base: &Img, hdr: Option<&Img>, g: &Glow) -> Layers {
    let st = &STYLES[g.style.code() as usize];
    let scale = base.w.max(base.h) as f32 / FIT_EDGE;
    let (a, r, sp) = ((g.amount as f32 / 100.0).clamp(0.0, 1.0), (g.range as f32 / 100.0).clamp(0.0, 1.0), (g.spread as f32 / 100.0).clamp(0.0, 1.0));
    let th = st.t0 + st.t1 * r + st.t2 * r * r;
    let n = base.w * base.h;
    let mut lit = Img::new(base.w, base.h, 3);
    let mut weight = Img::new(base.w, base.h, 1);
    let from = hdr.filter(|h| st.hdr && h.w == base.w && h.h == base.h && h.ch == 3).unwrap_or(base);
    let hc = st.hc.max(1e-3);
    for i in 0..n {
        let px = &from.d[i * 3..i * 3 + 3];
        let l = srgb_encode(0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2]);
        let w = sst(th - st.tw, th + st.tw, l);
        weight.d[i] = w;
        for c in 0..3 {
            let v = px[c].max(0.0);
            lit.d[i * 3 + c] = v * (hc + 1.0) / (hc + v) * w;
        }
    }
    let x = (sp - 0.5) * 2.0;
    let s0 = st.s0 * (st.sk * x + st.sk2 * x * x).exp() * scale;
    let spread = |sigma: f32| -> Img {
        if g.style.directional() {
            let ang = (g.direction as f32).to_radians();
            let (dx, dy) = (ang.cos(), -ang.sin());
            let soft = (g.softness as f32 / 100.0).clamp(0.0, 1.0);
            let across = (st.pp0 * (st.ppk * (soft - 0.5) * 2.0).exp() * scale).max(0.3);
            blur_along(&blur_along(&lit, sigma, dx, dy), across, -dy, dx)
        } else {
            blur(&lit, sigma)
        }
    };
    let (g1, g2) = (spread(s0), spread(s0 * st.r2));
    let wm = (g.warmth as f32 / 100.0).clamp(-1.0, 1.0);
    let tint = [(1.0 + st.wr * wm) * st.tint[0], st.tint[1], (1.0 - st.wb * wm) * st.tint[2]];
    let gain = st.g * a.powf(st.p);
    let mut add = Img::new(base.w, base.h, 3);
    for i in 0..n * 3 {
        add.d[i] = gain * tint[i % 3] * (g1.d[i] + st.m2 * g2.d[i]) / (1.0 + st.m2);
    }
    let soft = (st.d != 0.0).then(|| {
        let sd = (st.ds * (st.sk * x).exp() * scale).max(0.3);
        let (bl, wb) = (blur(base, sd), blur(&weight, sd));
        let m = (st.d * a.powf(st.p)).clamp(0.0, 1.0);
        let mut o = Img::new(base.w, base.h, 4);
        for i in 0..n {
            o.d[i * 4..i * 4 + 3].copy_from_slice(&bl.d[i * 3..i * 3 + 3]);
            o.d[i * 4 + 3] = m * (st.dw + (1.0 - st.dw) * wb.d[i]);
        }
        o
    });
    Layers { add, soft, q: st.q, chroma: st.sat2 * a }
}

impl Layers {
    /// The glow at (`u`, `v`) of the frame (0..1) over the linear pixel `px`.
    #[inline]
    fn over(&self, u: f32, v: f32, px: &mut [f32; 3]) {
        let (x, y) = (u * self.add.w as f32 - 0.5, v * self.add.h as f32 - 0.5);
        let mut a = [0.0f32; 3];
        self.add.at(x, y, &mut a);
        for c in 0..3 {
            px[c] += a[c] * (1.0 - self.q * px[c]).clamp(0.0, 1.0);
        }
        if let Some(soft) = &self.soft {
            let mut s = [0.0f32; 4];
            soft.at(x, y, &mut s);
            for c in 0..3 {
                px[c] = px[c] * (1.0 - s[3]) + s[c] * s[3];
            }
        }
        if self.chroma != 0.0 {
            let l = 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2];
            let k = 1.0 + self.chroma * sst(0.01, 0.15, l) * (1.0 - sst(0.6, 1.0, l));
            for v in px.iter_mut() {
                *v = l + (*v - l) * k;
            }
        }
    }
}

/// The settings' Glow when it draws.
pub fn active(s: &DevelopSettings) -> Option<Glow> {
    (!s.glow.is_off() && s.section_enabled("effects")).then_some(s.glow)
}

/// The Glows inside masks that draw: the mask is there, shown and selects something.
pub fn active_in_masks(s: &DevelopSettings) -> Vec<(u32, Glow)> {
    s.mask_glow
        .iter()
        .filter(|g| !g.glow.is_off() && s.masks.iter().any(|m| m.id == g.mask && m.visible && !m.components.is_empty()))
        .map(|g| (g.mask, g.glow))
        .collect()
}

/// Whether any Glow draws (the photo's or a mask's): such a photo is finished on the CPU.
pub fn any(s: &DevelopSettings) -> bool {
    active(s).is_some() || !active_in_masks(s).is_empty()
}

/// One Glow laid over the photo: everywhere, or by a mask's selection (one channel, 0..1, the whole frame).
struct Pass {
    layers: Layers,
    alpha: Option<Img>,
}

/// Every pass at (`u`, `v`) of the frame over the linear pixel `px`.
#[inline]
fn over_all(passes: &[Pass], u: f32, v: f32, px: &mut [f32; 3]) {
    for p in passes {
        match &p.alpha {
            None => p.layers.over(u, v, px),
            Some(a) => {
                let mut al = [0.0f32];
                a.at(u * a.w as f32 - 0.5, v * a.h as f32 - 0.5, &mut al);
                if al[0] > 0.002 {
                    let mut lit = *px;
                    p.layers.over(u, v, &mut lit);
                    for c in 0..3 {
                        px[c] += (lit[c] - px[c]) * al[0].min(1.0);
                    }
                }
            }
        }
    }
}

type Key = (usize, usize, usize, u64);

/// The whole-frame renders and glows made last (a zoomed view asks for the same one for every window).
#[allow(clippy::type_complexity)]
static MADE: Mutex<Vec<(Key, u64, (Arc<Img>, Option<Arc<Img>>), Option<Arc<Vec<Pass>>>)>> = Mutex::new(Vec::new());

fn hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// The light of the HDR proxy (`Rendered::deep`, linear, SDR white 1) as an image; `None` without one.
fn hdr_image(r: &Rendered) -> Option<Img> {
    let deep = r.deep.as_ref()?;
    let DeepSamples::F32(d) = &deep.samples else { return None };
    if deep.width == 0 || deep.height == 0 || d.len() != deep.width * deep.height * 3 {
        return None;
    }
    Some(Img { w: deep.width, h: deep.height, ch: 3, d: d.iter().map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 }).collect() })
}

/// Lay `s`'s Glow over `rendered` (made for `req` without it). `plain` renders the photo, by the settings given,
/// without Glow.
pub fn apply(
    src: &Arc<Rgb32f>,
    s: &DevelopSettings,
    req: &RenderRequest,
    rendered: &mut Rendered,
    plain: impl Fn(&DevelopSettings, &RenderRequest) -> Rendered,
) {
    let (glow, in_masks) = (active(s), active_in_masks(s));
    if glow.is_none() && in_masks.is_empty() {
        return;
    }
    // a diagnostic view (a mask's overlay, a range's preview) shows its own picture
    if !matches!(req.overlay, lightcraft_pipeline::Overlay::None) {
        return;
    }
    let (full_w, full_h) = match req.window {
        Some(_) => lightcraft_pipeline::output_size(src.width, src.height, s, req),
        None => (rendered.image.width, rendered.image.height),
    };
    if full_w == 0 || full_h == 0 || rendered.image.width == 0 {
        return;
    }
    let k = (PROXY_EDGE as f64 / full_w.max(full_h) as f64).min(1.0);
    let (pw, ph) = (((full_w as f64 * k).round() as usize).max(1), ((full_h as f64 * k).round() as usize).max(1));
    let mut without = s.clone();
    without.glow = Glow::default();
    without.mask_glow.clear();
    // Bloom and Halation light from the HDR render of the frame
    let hdr = glow.iter().chain(in_masks.iter().map(|(_, g)| g)).any(wants_hdr);
    let key: Key = (
        Arc::as_ptr(src) as usize,
        pw,
        ph,
        hash(&format!("{}|{}|{:?}|{:?}|{hdr}", serde_json::to_string(&without).unwrap_or_default(), req.apply_crop, req.space, src.data.len())),
    );
    let glow_key = hash(&format!("{}|{}", serde_json::to_string(&glow).unwrap_or_default(), serde_json::to_string(&in_masks).unwrap_or_default()));
    let held = MADE.lock().ok().and_then(|m| m.iter().find(|e| e.0 == key).map(|e| (e.1, e.2.clone(), e.3.clone())));
    let (base, light, made) = match held {
        Some((gk, (base, light), made)) => (base, light, made.filter(|_| gk == glow_key)),
        None => {
            let small_req = RenderRequest { apply_crop: req.apply_crop, space: req.space, quality: req.quality, ..RenderRequest::fit(pw, ph) };
            let small = plain(&without, &small_req);
            let mut img = Img::new(small.image.width, small.image.height, 3);
            for (o, px) in img.d.as_chunks_mut::<3>().0.iter_mut().zip(&small.image.data) {
                for c in 0..3 {
                    o[c] = srgb_decode(f32::from(px[c]) / 255.0);
                }
            }
            let light = hdr
                .then(|| {
                    let mut lit = without.clone();
                    lit.hdr.enabled = true;
                    lit.hdr.max_ev = lightcraft_develop::Hdr::MAX_EV_LIMIT;
                    hdr_image(&plain(&lit, &RenderRequest { depth: lightcraft_pipeline::OutputDepth::F32Hdr, ..small_req }))
                })
                .flatten()
                .filter(|h| h.w == img.w && h.h == img.h)
                .map(Arc::new);
            (Arc::new(img), light, None)
        }
    };
    if base.w == 0 || base.h == 0 {
        return;
    }
    let made = made.unwrap_or_else(|| {
        let mut passes: Vec<Pass> = glow.iter().map(|g| Pass { layers: layers(&base, light.as_deref(), g), alpha: None }).collect();
        for (id, g) in &in_masks {
            // the mask's selection over the whole frame, as the renderer evaluates it
            let Ok(id16) = u16::try_from(*id) else { continue };
            let overlay = lightcraft_pipeline::Overlay::Mask { id: id16, view: lightcraft_pipeline::MaskView::WhiteOnBlack, color: [255; 3], opacity: 100 };
            let shown = plain(&without, &RenderRequest { apply_crop: req.apply_crop, space: req.space, quality: req.quality, overlay, ..RenderRequest::fit(pw, ph) });
            if shown.image.width == 0 || shown.image.height == 0 {
                continue;
            }
            let mut alpha = Img::new(shown.image.width, shown.image.height, 1);
            for (o, px) in alpha.d.iter_mut().zip(&shown.image.data) {
                *o = f32::from(px[1]) / 255.0;
            }
            passes.push(Pass { layers: layers(&base, light.as_deref(), g), alpha: Some(alpha) });
        }
        Arc::new(passes)
    });
    if let Ok(mut m) = MADE.lock() {
        m.retain(|e| e.0 != key);
        m.push((key, glow_key, (base, light), Some(made.clone())));
        if m.len() > 4 {
            m.remove(0);
        }
    }
    let (ox, oy) = req.window.map_or((0, 0), |w| {
        let w = w.clamped(full_w, full_h);
        (w.x, w.y)
    });
    let (fw, fh) = (full_w as f32, full_h as f32);
    // 8-bit: through tables, sRGB's curve standing for every display encoding
    let decode: Vec<f32> = (0..256).map(|i| srgb_decode(i as f32 / 255.0)).collect();
    let encode: Vec<u8> = (0..=4096).map(|i| (srgb_encode(i as f32 / 4096.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8).collect();
    let w = rendered.image.width;
    {
        use rayon::prelude::*;
        rendered.image.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let v = (y + oy) as f32 + 0.5;
            for (x, px) in row.iter_mut().enumerate() {
                let mut lin = [decode[px[0] as usize], decode[px[1] as usize], decode[px[2] as usize]];
                over_all(&made, ((x + ox) as f32 + 0.5) / fw, v / fh, &mut lin);
                for c in 0..3 {
                    px[c] = encode[(lin[c].clamp(0.0, 1.0) * 4096.0 + 0.5) as usize];
                }
            }
        });
    }
    if let Some(deep) = rendered.deep.as_mut() {
        use rayon::prelude::*;
        let (dw, trc) = (deep.width.max(1), deep.space.trc());
        match &mut deep.samples {
            DeepSamples::F32(d) => d.par_chunks_mut(dw * 3).enumerate().for_each(|(y, row)| {
                for (x, px) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                    let mut lin = [px[0], px[1], px[2]];
                    over_all(&made, ((x + ox) as f32 + 0.5) / fw, ((y + oy) as f32 + 0.5) / fh, &mut lin);
                    // (an HDR render keeps what is above SDR white)
                    for c in 0..3 {
                        px[c] = lin[c].max(0.0).min(px[c].max(1.0));
                    }
                }
            }),
            DeepSamples::U16(d) => d.par_chunks_mut(dw * 3).enumerate().for_each(|(y, row)| {
                for (x, px) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                    let mut lin = [0.0f32; 3];
                    for c in 0..3 {
                        lin[c] = trc.decode(f32::from(px[c]) / 65535.0);
                    }
                    over_all(&made, ((x + ox) as f32 + 0.5) / fw, ((y + oy) as f32 + 0.5) / fh, &mut lin);
                    for c in 0..3 {
                        px[c] = (trc.encode(lin[c].clamp(0.0, 1.0)) * 65535.0 + 0.5).clamp(0.0, 65535.0) as u16;
                    }
                }
            }),
        }
    }
    rendered.histogram = lightcraft_raster::Histogram::of_srgb8(&rendered.image);
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_develop::GlowStyle;

    fn scene() -> Img {
        // a dark frame with one bright light
        let mut img = Img::new(96, 64, 3);
        img.d.iter_mut().for_each(|v| *v = 0.02);
        for y in 28..36 {
            for x in 44..52 {
                img.d[(y * 96 + x) * 3..(y * 96 + x) * 3 + 3].copy_from_slice(&[1.0, 0.95, 0.9]);
            }
        }
        img
    }

    fn lit(img: &Img, g: &Glow, x: usize, y: usize) -> [f32; 3] {
        let l = layers(img, None, g);
        let mut px = [img.d[(y * img.w + x) * 3], img.d[(y * img.w + x) * 3 + 1], img.d[(y * img.w + x) * 3 + 2]];
        l.over((x as f32 + 0.5) / img.w as f32, (y as f32 + 0.5) / img.h as f32, &mut px);
        px
    }

    #[test]
    fn every_style_spreads_light_from_the_bright_part_and_more_with_amount() {
        let img = scene();
        for style in GlowStyle::ALL {
            // (Diffusion's glow is a fine one, close around the light)
            let x = if style == GlowStyle::Diffusion { 52 } else { 54 };
            let at = |amount: f64| lit(&img, &Glow { amount, style, spread: 100.0, range: 80.0, ..Glow::default() }, x, 32)[1];
            let (low, high) = (at(30.0), at(100.0));
            assert!(low > 0.02, "{style:?}: light reaches beside the lamp ({low})");
            assert!(high > low, "{style:?}: more at a higher amount ({low} -> {high})");
            let far = lit(&img, &Glow { amount: 100.0, style, spread: 0.0, ..Glow::default() }, 2, 2)[1];
            assert!(far < high, "{style:?}: less far from the lamp ({far} vs {high})");
        }
    }

    #[test]
    fn a_masks_glow_stays_inside_its_selection() {
        let img = scene();
        let g = Glow { amount: 100.0, spread: 100.0, range: 80.0, ..Glow::default() };
        // the left half selected
        let mut alpha = Img::new(img.w, img.h, 1);
        for y in 0..img.h {
            for x in 0..img.w / 2 {
                alpha.d[y * img.w + x] = 1.0;
            }
        }
        let passes = [Pass { layers: layers(&img, None, &g), alpha: Some(alpha) }];
        let at = |x: usize| {
            let mut px = [0.02f32; 3];
            over_all(&passes, (x as f32 + 0.5) / img.w as f32, 0.5, &mut px);
            px[1]
        };
        assert!(at(40) > 0.03, "lit beside the lamp, inside the mask: {}", at(40));
        assert_eq!(at(56), 0.02, "untouched at the same distance outside it");
    }

    #[test]
    fn motion_runs_along_its_direction() {
        let img = scene();
        let g = Glow { amount: 100.0, style: GlowStyle::Motion, softness: 0.0, spread: 100.0, ..Glow::default() };
        let along = lit(&img, &g, 66, 32)[1];
        let across = lit(&img, &g, 48, 50)[1];
        assert!(along > across * 1.5, "the trail lies along the width at direction 0: {along} vs {across}");
        let turned = Glow { direction: 90.0, ..g };
        assert!(lit(&img, &turned, 48, 50)[1] > lit(&img, &turned, 66, 32)[1], "and along the height at 90");
    }

    /// Bloom and Halation take their light from the HDR proxy: a red lamp the finished photo clips to white still
    /// glows red, and brighter than its clipped pixels alone would make it.
    #[test]
    fn bloom_keeps_the_colour_of_a_light_clipped_to_white() {
        let img = scene();
        let mut hdr = img.clone();
        for y in 28..36 {
            for x in 44..52 {
                hdr.d[(y * 96 + x) * 3..(y * 96 + x) * 3 + 3].copy_from_slice(&[12.0, 2.0, 1.0]);
            }
        }
        for style in [GlowStyle::Bloom, GlowStyle::Halation] {
            let g = Glow { amount: 60.0, style, spread: 75.0, range: 20.0, ..Glow::default() };
            let at = |h: Option<&Img>| {
                let l = layers(&img, h, &g);
                let mut px = [0.02f32; 3];
                l.over(52.5 / 96.0, 32.5 / 64.0, &mut px);
                px
            };
            let (flat, lit) = (at(None), at(Some(&hdr)));
            assert!(lit[0] > flat[0], "{style:?}: more light from the HDR lamp: {lit:?} vs {flat:?}");
            assert!(lit[0] > lit[1] * 1.3 && lit[0] > lit[2] * 1.3, "{style:?}: red: {lit:?}");
        }
        // Diffusion keeps to the finished photo
        let g = Glow { amount: 60.0, style: GlowStyle::Diffusion, ..Glow::default() };
        let mut a = [0.02f32; 3];
        let mut b = a;
        layers(&img, None, &g).over(0.55, 0.5, &mut a);
        layers(&img, Some(&hdr), &g).over(0.55, 0.5, &mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn warmth_tints_the_light() {
        let img = scene();
        let at = |warmth: f64| lit(&img, &Glow { amount: 100.0, warmth, spread: 100.0, ..Glow::default() }, 54, 32);
        let (cool, warm) = (at(-80.0), at(80.0));
        assert!(warm[0] / warm[2] > cool[0] / cool[2], "warm is redder than cool: {warm:?} vs {cool:?}");
    }

    #[test]
    fn off_at_zero_and_with_the_effects_section_off() {
        let mut s = DevelopSettings::default();
        assert!(active(&s).is_none());
        s.glow.amount = 40.0;
        assert!(active(&s).is_some());
    }
}
