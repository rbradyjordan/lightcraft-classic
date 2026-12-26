//! (LightCraft Classic) Adobe lens profiles (`.lcp`, the Adobe Camera Model): the ones Camera Raw installs on the
//! owner's Mac, read in place as the app reads Camera Raw's camera profiles. Nothing of them is copied into the
//! repository or a packaged app.
//!
//! The model, as Camera Raw applies it (measured Dec 20 2026 on its own renders of eight Sony / Canon raws with
//! profile corrections on and off, the Tamron 28-75 A036 and the EF 16-35 II: within 0.1 to 0.3 px at 2400 px):
//! - a point of the corrected picture at `x, y` from the optical centre (`ImageXCenter` × width, `ImageYCenter` ×
//!   height, 0.5 when absent), in units of the focal length (`FocalLengthX` × the long edge; absent: the profile's
//!   focal length over 36 mm), is read from the uncorrected one at `(x, y)·(1 + k1 r² + k2 r⁴ + k3 r⁶)`;
//! - the corrected picture is then enlarged until no edge is left empty (2.3 % to 2.5 % on those lenses);
//! - the vignetting is `1 + a1 R² + a2 R⁴ + a3 R⁶` at the uncorrected point, with its own focal length and centre
//!   when the profile gives them (R in units 12 % longer, as fitted), and the correction divides by it;
//! - entries without distortion numbers (some only measure vignetting) give no distortion: distortion comes from the
//!   entries that have it, vignetting from those that have it.
//!
//! Entries are interpolated over focal length (linearly), aperture (in APEX, vignetting only) and focus distance (the
//! nearest, on a log scale; unknown: the farthest).

use lightcraft_develop::{EmbeddedLens, EmbeddedVignette, EmbeddedWarp, LensSource};
use lightcraft_geom::Point;

/// The header of one profile file: what it is chosen by.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LcpHeader {
    pub make: String,
    pub model: String,
    /// The lens as the camera names it in Exif (`stCamera:Lens`).
    pub lens: String,
    pub profile_name: String,
    /// Measured on raw data (`CameraRawProfile`), what Camera Raw uses for a raw.
    pub raw: bool,
    pub adobe: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Persp {
    /// Focal length over the long edge (`None`: the entry's focal length over 36 mm).
    fx: Option<f64>,
    cx: f64,
    cy: f64,
    k: [f64; 3],
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Vig {
    fx: Option<f64>,
    cx: Option<f64>,
    cy: Option<f64>,
    a: [f64; 3],
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    focal: f64,
    distance: f64,
    aperture: f64,
    persp: Persp,
    has_dist: bool,
    vig: Option<Vig>,
}

/// One profile file's entries.
#[derive(Clone, Debug, PartialEq)]
pub struct LcpProfile {
    pub header: LcpHeader,
    entries: Vec<Entry>,
}

/// A shot to correct: its focal length (mm), aperture (f-number), focus distance (m), and the raw's developed size
/// (px, unrotated).
#[derive(Clone, Copy, Debug)]
pub struct LcpShot {
    pub focal: f64,
    pub aperture: Option<f64>,
    pub distance: Option<f64>,
    pub width: f64,
    pub height: f64,
}

/// `stCamera:name`, as an attribute or as an element, within `s`.
fn field<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let attr = format!("stCamera:{name}=\"");
    if let Some(i) = s.find(&attr) {
        let rest = &s[i + attr.len()..];
        return rest.find('"').map(|e| rest[..e].trim());
    }
    let open = format!("<stCamera:{name}>");
    let i = s.find(&open)?;
    let rest = &s[i + open.len()..];
    rest.find('<').map(|e| rest[..e].trim())
}

fn num(s: &str, name: &str) -> Option<f64> {
    field(s, name).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite())
}

/// The block of element `stCamera:name` in `s`, and `s` without it.
fn take_block(s: &str, name: &str) -> (Option<String>, String) {
    let open = format!("<stCamera:{name}");
    let Some(i) = s.find(&open) else { return (None, s.to_string()) };
    let Some(gt) = s[i..].find('>').map(|g| i + g) else { return (None, s.to_string()) };
    if s.as_bytes()[gt - 1] == b'/' {
        return (Some(s[i..=gt].to_string()), format!("{}{}", &s[..i], &s[gt + 1..]));
    }
    let close = format!("</stCamera:{name}>");
    match s[gt..].find(&close).map(|c| gt + c + close.len()) {
        Some(end) => (Some(s[i..end].to_string()), format!("{}{}", &s[..i], &s[end..])),
        None => (None, s.to_string()),
    }
}

/// The header fields of a profile file's first entry (`text`: the file, or its first few kilobytes).
pub fn parse_header(text: &str) -> Option<LcpHeader> {
    let start = text.find("<rdf:li")?;
    let head = &text[start..];
    let head = &head[..head.find("PerspectiveModel").unwrap_or(head.len())];
    let s = |k: &str| field(head, k).unwrap_or_default().to_string();
    let lens = s("Lens");
    (!lens.is_empty()).then(|| LcpHeader {
        make: s("Make"),
        model: s("Model"),
        lens,
        profile_name: s("ProfileName"),
        raw: field(head, "CameraRawProfile").is_some_and(|v| v.eq_ignore_ascii_case("true")),
        adobe: field(head, "Author").is_some_and(|v| v.to_ascii_lowercase().contains("adobe")),
    })
}

/// A whole profile file.
pub fn parse(text: &str) -> Option<LcpProfile> {
    let header = parse_header(text)?;
    let mut entries = Vec::new();
    for li in text.split("<rdf:li").skip(1) {
        let li = &li[..li.find("</rdf:li>").unwrap_or(li.len())];
        let (Some(pm), head) = take_block(li, "PerspectiveModel") else { continue };
        let (vig, mut pm) = take_block(&pm, "VignetteModel");
        for c in ["ChromaticRedGreenModel", "ChromaticGreenModel", "ChromaticBlueGreenModel"] {
            pm = take_block(&pm, c).1;
        }
        let Some(focal) = num(&head, "FocalLength").filter(|f| *f > 0.0) else { continue };
        let k = [num(&pm, "RadialDistortParam1"), num(&pm, "RadialDistortParam2"), num(&pm, "RadialDistortParam3")];
        let vig = vig.as_deref().and_then(|v| {
            let a = [num(v, "VignetteModelParam1")?, num(v, "VignetteModelParam2").unwrap_or(0.0), num(v, "VignetteModelParam3").unwrap_or(0.0)];
            Some(Vig { fx: num(v, "FocalLengthX").filter(|f| *f > 0.0), cx: num(v, "ImageXCenter"), cy: num(v, "ImageYCenter"), a })
        });
        entries.push(Entry {
            focal,
            distance: num(&head, "FocusDistance").filter(|d| *d > 0.0).unwrap_or(10_000.0),
            aperture: num(&head, "ApertureValue").unwrap_or(0.0),
            persp: Persp {
                fx: num(&pm, "FocalLengthX").filter(|f| *f > 0.0),
                cx: num(&pm, "ImageXCenter").unwrap_or(0.5),
                cy: num(&pm, "ImageYCenter").unwrap_or(0.5),
                k: k.map(|v| v.unwrap_or(0.0)),
            },
            has_dist: k[0].is_some(),
            vig,
        });
    }
    (!entries.is_empty()).then_some(LcpProfile { header, entries })
}

/// See [`LcpProfile::correction`].
const VIGNETTE_UNIT: f64 = 1.12;

/// The two values of `xs` around `x` (equal at or past an end) and the weight of the upper one.
fn bracket(xs: &[f64], x: f64) -> (f64, f64, f64) {
    let lo = xs.iter().copied().filter(|v| *v <= x).fold(f64::NAN, f64::max);
    let hi = xs.iter().copied().filter(|v| *v >= x).fold(f64::NAN, f64::min);
    match (lo.is_nan(), hi.is_nan()) {
        (true, _) => (hi, hi, 0.0),
        (_, true) => (lo, lo, 0.0),
        _ if hi > lo => (lo, hi, (x - lo) / (hi - lo)),
        _ => (lo, lo, 0.0),
    }
}

fn distinct(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(f64::total_cmp);
    v.dedup();
    v
}

impl LcpProfile {
    /// The entries at focal length `f` passing `keep`, at the focus distance nearest `distance` (log scale) and, of
    /// those, the aperture nearest `av`.
    fn at(&self, f: f64, distance: f64, av: f64, keep: impl Fn(&Entry) -> bool) -> Option<&Entry> {
        let at_f: Vec<&Entry> = self.entries.iter().filter(|e| e.focal == f && keep(e)).collect();
        let near = |e: &&Entry| ((e.distance / distance).ln().abs(), (e.aperture - av).abs());
        at_f.into_iter().min_by(|a, b| near(a).partial_cmp(&near(b)).unwrap_or(std::cmp::Ordering::Equal))
    }

    /// Distortion parameters at the shot: (focal length over the long edge, centre, k).
    fn distortion(&self, shot: &LcpShot) -> Option<(f64, [f64; 2], [f64; 3])> {
        let focals = distinct(self.entries.iter().filter(|e| e.has_dist).map(|e| e.focal).collect());
        let (f0, f1, t) = bracket(&focals, shot.focal);
        let dist = shot.distance.unwrap_or(10_000.0);
        let one = |f: f64| {
            let e = self.at(f, dist, 0.0, |e| e.has_dist)?;
            Some((e.persp.fx.unwrap_or(f / 36.0), [e.persp.cx, e.persp.cy], e.persp.k))
        };
        let (a, b) = (one(f0)?, one(f1)?);
        let mix = |x: f64, y: f64| x + (y - x) * t;
        Some((mix(a.0, b.0), [mix(a.1[0], b.1[0]), mix(a.1[1], b.1[1])], std::array::from_fn(|i| mix(a.2[i], b.2[i]))))
    }

    /// Vignetting parameters at the shot: (focal length over the long edge, centre, a).
    fn vignetting(&self, shot: &LcpShot) -> Option<(f64, [f64; 2], [f64; 3])> {
        let focals = distinct(self.entries.iter().filter(|e| e.vig.is_some()).map(|e| e.focal).collect());
        let (f0, f1, t) = bracket(&focals, shot.focal);
        let dist = shot.distance.unwrap_or(10_000.0);
        let av = shot.aperture.filter(|n| *n > 0.0).map(|n| 2.0 * n.log2());
        let one = |f: f64| -> Option<(f64, [f64; 2], [f64; 3])> {
            let read = |e: &Entry| {
                let v = e.vig.expect("kept");
                (v.fx.or(e.persp.fx).unwrap_or(f / 36.0), [v.cx.unwrap_or(e.persp.cx), v.cy.unwrap_or(e.persp.cy)], v.a)
            };
            let Some(av) = av else { return self.at(f, dist, 0.0, |e| e.vig.is_some()).map(read) };
            let avs = distinct(self.entries.iter().filter(|e| e.focal == f && e.vig.is_some()).map(|e| e.aperture).collect());
            let (a0, a1, u) = bracket(&avs, av);
            let (p, q) = (read(self.at(f, dist, a0, |e| e.vig.is_some() && e.aperture == a0)?), read(self.at(f, dist, a1, |e| e.vig.is_some() && e.aperture == a1)?));
            let mix = |x: f64, y: f64| x + (y - x) * u;
            Some((mix(p.0, q.0), [mix(p.1[0], q.1[0]), mix(p.1[1], q.1[1])], std::array::from_fn(|i| mix(p.2[i], q.2[i]))))
        };
        let (a, b) = (one(f0)?, one(f1)?);
        let mix = |x: f64, y: f64| x + (y - x) * t;
        Some((mix(a.0, b.0), [mix(a.1[0], b.1[0]), mix(a.1[1], b.1[1])], std::array::from_fn(|i| mix(a.2[i], b.2[i]))))
    }

    /// The correction for `shot`, as the file-embedded corrections are expressed (unrotated image; the caller
    /// reorients it), or `None` when the profile has nothing for it.
    pub fn correction(&self, shot: &LcpShot) -> Option<EmbeddedLens> {
        let (w, h) = (shot.width, shot.height);
        if !(w >= 2.0 && h >= 2.0 && shot.focal.is_finite() && shot.focal > 0.0) {
            return None;
        }
        let long = w.max(h);
        // the farthest corner from `c` (px)
        let reach = |c: [f64; 2]| [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].iter().map(|&(x, y)| (x - c[0]).hypot(y - c[1])).fold(0.0, f64::max);
        let mut lens = EmbeddedLens { source: LensSource::Adobe, ..Default::default() };
        if let Some((fxn, c, k)) = self.distortion(shot).filter(|d| d.2.iter().any(|v| *v != 0.0)) {
            let fx = fxn * long;
            let c = [c[0] * w, c[1] * h];
            let rad = |r: f64| {
                let r2 = r * r;
                1.0 + r2 * (k[0] + r2 * (k[1] + r2 * k[2]))
            };
            let s = fill_scale(w, h, c, fx, &rad)?;
            let m = reach(c);
            // ratio at normalised radius r (r·m px from the centre): (1/s)·rad(r·m / (s·fx)), even powers of r
            let a2 = (m / (s * fx)).powi(2);
            let plane = [1.0 / s, k[0] * a2 / s, k[1] * a2 * a2 / s, k[2] * a2 * a2 * a2 / s, 0.0, 0.0];
            lens.warp = Some(EmbeddedWarp { planes: [plane; 3], center: Point::new(c[0] / w, c[1] / h), radius: m / long });
        }
        if let Some((fxn, c, a)) = self.vignetting(shot) {
            // Camera Raw corrects as if the vignetting radius were in units 12 % longer than the distortion's (fitted
            // Dec 20 2026 on its renders: the corners of both lenses within 0.6 L*; at 1.0 the Tamron's were 5 L* too bright)
            let fx = fxn * long * VIGNETTE_UNIT;
            let c = [c[0] * w, c[1] * h];
            let m = reach(c);
            let gain = |r: f64| {
                let r2 = (r * m / fx).powi(2);
                1.0 / (1.0 + r2 * (a[0] + r2 * (a[1] + r2 * a[2]))).max(0.05)
            };
            if let Some((k, err)) = crate::model::fit_gain5(gain)
                && err <= 0.01
            {
                lens.vignette = Some(EmbeddedVignette { k: k.into(), center: Point::new(c[0] / w, c[1] / h), radius: m / long });
            }
        }
        (lens.warp.is_some() || lens.vignette.is_some()).then_some(lens)
    }
}

/// How much Camera Raw enlarges a distortion-corrected picture: the least scale (about the frame's centre) at which
/// every point of the frame's edge reads from inside the uncorrected frame.
fn fill_scale(w: f64, h: f64, c: [f64; 2], fx: f64, rad: &dyn Fn(f64) -> f64) -> Option<f64> {
    const N: usize = 256;
    let edge = (0..=N).flat_map(|i| {
        let t = i as f64 / N as f64;
        [(t * w, 0.0), (t * w, h), (0.0, t * h), (w, t * h)]
    });
    let pts: Vec<(f64, f64)> = edge.collect();
    let outside = |s: f64| {
        pts.iter()
            .map(|&(u, v)| {
                let (x, y) = (((u - w / 2.0) / s + w / 2.0 - c[0]) / fx, ((v - h / 2.0) / s + h / 2.0 - c[1]) / fx);
                let k = rad(x.hypot(y));
                let (sx, sy) = (c[0] + x * k * fx, c[1] + y * k * fx);
                (-sx).max(sx - w).max(-sy).max(sy - h)
            })
            .fold(f64::NEG_INFINITY, f64::max)
    };
    let (mut lo, mut hi) = (0.5, 2.0);
    if outside(hi) > 0.0 {
        return None;
    }
    if outside(lo) <= 0.0 {
        return Some(lo);
    }
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if outside(mid) > 0.0 { lo = mid } else { hi = mid }
    }
    Some(hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATTRS: &str = r#"<x:xmpmeta><rdf:RDF><rdf:Description><photoshop:CameraProfiles><rdf:Seq>
     <rdf:li><rdf:Description stCamera:Author="Adobe (www.adobe.com)" stCamera:Make="SONY" stCamera:CameraRawProfile="True"
       stCamera:Lens="E 28-75mm F2.8-2.8" stCamera:ProfileName="Adobe (Test)" stCamera:FocalLength="75" stCamera:FocusDistance="10000" stCamera:ApertureValue="2.97">
      <stCamera:PerspectiveModel><rdf:Description stCamera:Version="2">
       <stCamera:VignetteModel stCamera:VignetteModelParam1="-0.6" stCamera:VignetteModelParam2="0.1" stCamera:VignetteModelParam3="0"/>
      </rdf:Description></stCamera:PerspectiveModel></rdf:Description></rdf:li>
     <rdf:li><rdf:Description stCamera:Make="SONY" stCamera:Lens="E 28-75mm F2.8-2.8" stCamera:FocalLength="75" stCamera:FocusDistance="10000" stCamera:ApertureValue="3.36">
      <stCamera:PerspectiveModel><rdf:Description stCamera:Version="2" stCamera:RadialDistortParam1="0.260464" stCamera:RadialDistortParam2="0.628304" stCamera:RadialDistortParam3="0.415351">
      </rdf:Description></stCamera:PerspectiveModel></rdf:Description></rdf:li>
    </rdf:Seq></photoshop:CameraProfiles></rdf:Description></rdf:RDF></x:xmpmeta>"#;

    const ELEMENTS: &str = r#"<rdf:Seq><rdf:li rdf:parseType="Resource">
      <stCamera:Author>Adobe Systems, Inc.</stCamera:Author><stCamera:Make>Canon</stCamera:Make><stCamera:Model>Canon EOS 5D Mark II</stCamera:Model>
      <stCamera:CameraRawProfile>True</stCamera:CameraRawProfile><stCamera:Lens>EF16-35mm f/2.8L II USM</stCamera:Lens>
      <stCamera:FocalLength>35</stCamera:FocalLength><stCamera:FocusDistance>10000</stCamera:FocusDistance><stCamera:ApertureValue>4.97</stCamera:ApertureValue>
      <stCamera:PerspectiveModel rdf:parseType="Resource"><stCamera:FocalLengthX>0.957931</stCamera:FocalLengthX>
       <stCamera:ImageXCenter>0.5</stCamera:ImageXCenter><stCamera:ImageYCenter>0.5</stCamera:ImageYCenter>
       <stCamera:RadialDistortParam1>0.009445</stCamera:RadialDistortParam1><stCamera:RadialDistortParam2>0.147738</stCamera:RadialDistortParam2>
       <stCamera:RadialDistortParam3>-0.027768</stCamera:RadialDistortParam3>
       <stCamera:ChromaticRedGreenModel rdf:parseType="Resource"><stCamera:RadialDistortParam1>9</stCamera:RadialDistortParam1></stCamera:ChromaticRedGreenModel>
      </stCamera:PerspectiveModel></rdf:li></rdf:Seq>"#;

    #[test]
    fn both_layouts_parse_and_distortion_comes_from_entries_that_have_it() {
        let p = parse(ATTRS).unwrap();
        assert_eq!((p.header.make.as_str(), p.header.lens.as_str(), p.header.raw, p.header.adobe), ("SONY", "E 28-75mm F2.8-2.8", true, true));
        let shot = LcpShot { focal: 75.0, aperture: Some(2.8), distance: None, width: 7008.0, height: 4672.0 };
        let (_, _, k) = p.distortion(&shot).unwrap();
        assert_eq!(k, [0.260464, 0.628304, 0.415351], "the vignetting-only entry gives no distortion");
        let e = parse(ELEMENTS).unwrap();
        assert_eq!(e.header.model, "Canon EOS 5D Mark II");
        assert_eq!(e.distortion(&shot).unwrap().2[0], 0.009445, "the colour-fringe model's numbers stay out");
    }

    #[test]
    fn camera_raw_enlarges_the_corrected_picture_until_no_edge_is_empty() {
        // measured on Camera Raw's renders: 1.0248 (Tamron at 75 mm), 1.0231 (EF 16-35 at 35 mm)
        let shot = LcpShot { focal: 75.0, aperture: Some(2.8), distance: None, width: 3600.0, height: 2400.0 };
        let w = parse(ATTRS).unwrap().correction(&shot).unwrap().warp.unwrap();
        assert!((1.0 / w.planes[0][0] - 1.0248).abs() < 0.0006, "{}", 1.0 / w.planes[0][0]);
        let w = parse(ELEMENTS).unwrap().correction(&LcpShot { focal: 35.0, ..shot }).unwrap().warp.unwrap();
        assert!((1.0 / w.planes[0][0] - 1.0232).abs() < 0.0006, "{}", 1.0 / w.planes[0][0]);
    }

    #[test]
    fn vignetting_brightens_the_corners_by_the_inverse_of_the_model() {
        let shot = LcpShot { focal: 75.0, aperture: Some(2.8), distance: None, width: 3600.0, height: 2400.0 };
        let v = parse(ATTRS).unwrap().correction(&shot).unwrap().vignette.unwrap();
        let k = v.k.coefficients();
        let gain = |r: f64| {
            let r2 = r * r;
            1.0 + r2 * (k[0] + r2 * (k[1] + r2 * (k[2] + r2 * (k[3] + r2 * k[4]))))
        };
        // the corner: R = (half diagonal) / (75 / 36 · long edge · VIGNETTE_UNIT)
        let r2 = ((1800.0f64).hypot(1200.0) / (75.0 / 36.0 * 3600.0 * VIGNETTE_UNIT)).powi(2);
        let want = 1.0 / (1.0 - 0.6 * r2 + 0.1 * r2 * r2);
        assert!((gain(1.0) - want).abs() < 0.005, "{} {want}", gain(1.0));
        assert!((gain(0.0) - 1.0).abs() < 1e-9);
    }
}
