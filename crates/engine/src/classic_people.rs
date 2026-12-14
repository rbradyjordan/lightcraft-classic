//! LightCraft Classic: Select People that finds every person of a photo and keeps people who touch apart.
//!
//! Over a whole photo, Vision's person instances stop at four and merge people who touch, and its person
//! segmentation misses most of a large group. The helper's `people` mode (`packaging/macos/vision/lcc-vision.swift`,
//! [`PeopleRaw`]) gives everything else Vision knows in one run: the faces (with the chin and which way is down),
//! the body poses, the whole frame's instances and segmentation, and for each face the person instance under it in
//! a crop around them (a crop finds the people the whole frame misses, but still merges people who touch).
//!
//! [`split`] turns that into one region per person: every face is a person (faces on a screen or a poster are
//! not), and so is an outline no face claims (someone seen from behind). Each person starts from their face, their
//! neck or skeleton and the part of their own crop instance no one else's covers, and the people grow at once over
//! everything Vision calls a person, along the picture's edges, each paying more outside their own instance; the
//! first to reach a pixel keeps it. [`PeopleSplit::coverage`] is one person's soft selection,
//! [`PeopleSplit::union`] everyone's (All People).

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use rayon::prelude::*;

/// The most people of one photo told apart.
pub const MAX_PEOPLE: usize = 16;
/// Long edge of the grid the split is worked out on.
const WORK: usize = 640;
/// A body joint counts from this confidence on.
const JOINT_MIN: f32 = 0.3;
/// What a step outside a person's own instance costs them, on top of the picture's edges.
const LAMBDA: f32 = 4.0;
/// How much a picture edge costs to cross.
const ALPHA: f32 = 6.0;

/// The body joints of a pose, in the helper's order (`poseJoints` in `lcc-vision.swift`).
pub const JOINTS: [&str; 19] = [
    "nose",
    "left eye",
    "right eye",
    "left ear",
    "right ear",
    "neck",
    "left shoulder",
    "right shoulder",
    "left elbow",
    "right elbow",
    "left wrist",
    "right wrist",
    "root",
    "left hip",
    "right hip",
    "left knee",
    "right knee",
    "left ankle",
    "right ankle",
];
const RIGHT_EAR: u8 = 4;
const NECK: u8 = 5;
const L_SHOULDER: u8 = 6;
const R_SHOULDER: u8 = 7;
const ROOT: u8 = 12;
const L_HIP: u8 = 13;
const R_HIP: u8 = 14;
const L_KNEE: u8 = 15;
const R_KNEE: u8 = 16;
/// The bones a person's skeleton seeds them along.
const BONES: [(u8, u8); 9] = [
    (NECK, L_SHOULDER),
    (NECK, R_SHOULDER),
    (NECK, ROOT),
    (ROOT, L_HIP),
    (ROOT, R_HIP),
    (L_HIP, L_KNEE),
    (R_HIP, R_KNEE),
    (L_SHOULDER, L_HIP),
    (R_SHOULDER, R_HIP),
];

/// A grey plane over a rectangle of the frame (top row first).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plane {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

/// One face the helper found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawFace {
    /// x, y, width, height in 0..1 of the frame, top-left origin
    pub rect: [f32; 4],
    pub conf: f32,
    /// the chin (0..1 of the frame) and which way is down from it (a unit vector in pixels); zero without landmarks
    pub chin: [f32; 2],
    pub down: [f32; 2],
    /// the face's roll, radians
    pub roll: f32,
    /// the crop instance under the face (0: none)
    pub label: u32,
    /// how many of the frame's faces are on that instance
    pub faces_on: u32,
    /// the crop: x0, y0, x1, y1 in 0..1 of the frame
    pub crop: [f32; 4],
    /// that instance's coverage over the crop
    pub mask: Plane,
}

/// One body joint: [`JOINTS`] index, where it is (0..1, top-left origin), and how sure Vision is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Joint {
    pub id: u8,
    pub x: f32,
    pub y: f32,
    pub conf: f32,
}

/// The helper's `people` report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeopleRaw {
    pub faces: Vec<RawFace>,
    pub poses: Vec<Vec<Joint>>,
    /// the side of the square grids below (the frame stretched to a square)
    pub side: usize,
    /// Vision's person instances over the whole frame
    pub insts: Vec<Vec<u8>>,
    /// Vision's person segmentation over the whole frame (zeros when it gave none)
    pub seg: Vec<u8>,
}

/// The report's magic and version.
const MAGIC: &[u8; 4] = b"LCPP";
const VERSION: u32 = 1;

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let end = self.at.checked_add(n).filter(|e| *e <= self.b.len()).ok_or("the people report is cut short")?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn u32(&mut self) -> Result<u32, String> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn count(&mut self, max: usize, what: &str) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n > max {
            return Err(format!("the people report has too many {what} ({n})"));
        }
        Ok(n)
    }
    fn f32(&mut self) -> Result<f32, String> {
        let v = f32::from_bits(self.u32()?);
        if v.is_finite() { Ok(v) } else { Err("the people report has a number that isn't".into()) }
    }
    fn f32s<const N: usize>(&mut self) -> Result<[f32; N], String> {
        let mut out = [0.0; N];
        for v in &mut out {
            *v = self.f32()?;
        }
        Ok(out)
    }
}

impl PeopleRaw {
    /// Read the helper's report: every count and length is checked against what is there.
    pub fn parse(b: &[u8]) -> Result<PeopleRaw, String> {
        let mut r = Reader { b, at: 0 };
        if r.take(4)? != MAGIC {
            return Err("not a people report".into());
        }
        let version = r.u32()?;
        if version != VERSION {
            return Err(format!("people report version {version} (this build reads {VERSION}): rebuild lcc-vision"));
        }
        let nf = r.count(512, "faces")?;
        let np = r.count(512, "poses")?;
        let ni = r.count(64, "people")?;
        let side = r.count(4096, "cells")?;
        if side == 0 {
            return Err("the people report has an empty grid".into());
        }
        let mut faces = Vec::with_capacity(nf);
        for _ in 0..nf {
            let rect = r.f32s::<4>()?;
            let conf = r.f32()?;
            let [cx, cy, dx, dy] = r.f32s::<4>()?;
            let roll = r.f32()?;
            let label = r.u32()?;
            let faces_on = r.u32()?;
            let crop = r.f32s::<4>()?;
            let mw = r.count(4096, "mask columns")?;
            let mh = r.count(4096, "mask rows")?;
            let data = r.take(mw * mh)?.to_vec();
            faces.push(RawFace { rect, conf, chin: [cx, cy], down: [dx, dy], roll, label, faces_on, crop, mask: Plane { w: mw, h: mh, data } });
        }
        let mut poses = Vec::with_capacity(np);
        for _ in 0..np {
            let n = r.count(JOINTS.len(), "joints")?;
            let mut joints = Vec::with_capacity(n);
            for _ in 0..n {
                let id = r.take(1)?[0];
                if usize::from(id) >= JOINTS.len() {
                    return Err(format!("the people report names joint {id}"));
                }
                let [x, y, conf] = r.f32s::<3>()?;
                joints.push(Joint { id, x, y, conf });
            }
            poses.push(joints);
        }
        let mut insts = Vec::with_capacity(ni);
        for _ in 0..ni {
            insts.push(r.take(side * side)?.to_vec());
        }
        let seg = r.take(side * side)?.to_vec();
        if r.at != b.len() {
            return Err("the people report runs on past its end".into());
        }
        Ok(PeopleRaw { faces, poses, side, insts, seg })
    }

    /// The report's bytes (the helper's layout), for tests and tools.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        let u = |b: &mut Vec<u8>, v: usize| b.extend_from_slice(&(v as u32).to_le_bytes());
        let f = |b: &mut Vec<u8>, v: f32| b.extend_from_slice(&v.to_bits().to_le_bytes());
        u(&mut b, VERSION as usize);
        u(&mut b, self.faces.len());
        u(&mut b, self.poses.len());
        u(&mut b, self.insts.len());
        u(&mut b, self.side);
        for x in &self.faces {
            for v in x.rect {
                f(&mut b, v);
            }
            f(&mut b, x.conf);
            for v in [x.chin[0], x.chin[1], x.down[0], x.down[1], x.roll] {
                f(&mut b, v);
            }
            u(&mut b, x.label as usize);
            u(&mut b, x.faces_on as usize);
            for v in x.crop {
                f(&mut b, v);
            }
            u(&mut b, x.mask.w);
            u(&mut b, x.mask.h);
            b.extend_from_slice(&x.mask.data);
        }
        for p in &self.poses {
            u(&mut b, p.len());
            for j in p {
                b.push(j.id);
                for v in [j.x, j.y, j.conf] {
                    f(&mut b, v);
                }
            }
        }
        for m in &self.insts {
            b.extend_from_slice(m);
        }
        b.extend_from_slice(&self.seg);
        b
    }
}

/// Bilinear sample of a `side × side` grid over the frame at `u, v` (0..1).
fn sample_square(data: &[u8], side: usize, u: f32, v: f32) -> f32 {
    if side == 0 || data.len() != side * side {
        return 0.0;
    }
    let (fx, fy) = ((u * side as f32 - 0.5).clamp(0.0, (side - 1) as f32), (v * side as f32 - 0.5).clamp(0.0, (side - 1) as f32));
    bilinear(data, side, side, fx, fy)
}

fn bilinear(data: &[u8], w: usize, h: usize, fx: f32, fy: f32) -> f32 {
    let (x0, y0) = (fx as usize, fy as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let p = |x: usize, y: usize| f32::from(data[y * w + x]);
    let top = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * tx;
    let bot = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * tx;
    (top + (bot - top) * ty) / 255.0
}

/// Bilinear sample of a face's crop mask at frame position `u, v` (0..1); 0 outside the crop.
fn sample_crop(f: &RawFace, u: f32, v: f32) -> f32 {
    let m = &f.mask;
    if m.w == 0 || m.h == 0 || m.data.len() != m.w * m.h {
        return 0.0;
    }
    let [x0, y0, x1, y1] = f.crop;
    if u < x0 || u >= x1 || v < y0 || v >= y1 || x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let fx = ((u - x0) / (x1 - x0) * m.w as f32 - 0.5).clamp(0.0, (m.w - 1) as f32);
    let fy = ((v - y0) / (y1 - y0) * m.h as f32 - 0.5).clamp(0.0, (m.h - 1) as f32);
    bilinear(&m.data, m.w, m.h, fx, fy)
}

fn in_crop(f: &RawFace, u: f32, v: f32) -> bool {
    let [x0, y0, x1, y1] = f.crop;
    f.mask.w > 0 && u >= x0 && u < x1 && v >= y0 && v < y1
}

/// Where a person's selection comes from at full resolution.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    /// the crop instance of face `i` of the report
    Crop(usize),
    /// whole-frame instance `i`
    Inst(usize),
    /// the whole frame's person segmentation
    Seg,
    /// a head no outline of Vision's holds: an ellipse round the face (centre x, y and radii, 0..1 of the frame)
    Head([f32; 4]),
}

/// One person told apart.
#[derive(Clone, Debug)]
pub struct SplitPerson {
    /// their picture in the People panel: x, y, width, height in 0..1 of the frame (top-left origin)
    pub face: [f32; 4],
    /// their face box (the outline's top for someone seen from behind), 0..1 of the frame
    pub face_rect: [f32; 4],
    /// seen from behind (no face: an outline no face claims)
    pub faceless: bool,
    /// their share of each cell of the work grid (0..1, a little soft at the borders)
    weight: Vec<f32>,
    sources: Vec<Source>,
}

/// The people of a photo, told apart ([`split`]).
#[derive(Clone, Debug)]
pub struct PeopleSplit {
    /// left to right (faces by their centre, people seen from behind by their outline's top)
    pub people: Vec<SplitPerson>,
    /// who holds each cell of the work grid (-1: no one)
    pub labels: Vec<i16>,
    pub work_w: usize,
    pub work_h: usize,
    raw: PeopleRaw,
}

impl PeopleSplit {
    pub fn len(&self) -> usize {
        self.people.len()
    }

    pub fn is_empty(&self) -> bool {
        self.people.is_empty()
    }

    /// Person `n`'s alpha (0 = the leftmost) at frame position `u, v`, before their share.
    fn alpha(&self, n: usize, u: f32, v: f32) -> f32 {
        let p = &self.people[n];
        let mut a = 0.0f32;
        let mut inside = false;
        for s in &p.sources {
            match s {
                Source::Crop(i) => {
                    let f = &self.raw.faces[*i];
                    inside |= in_crop(f, u, v);
                    a = a.max(sample_crop(f, u, v));
                }
                Source::Inst(i) => {
                    inside = true;
                    a = a.max(sample_square(&self.raw.insts[*i], self.raw.side, u, v));
                }
                Source::Seg => {
                    inside = true;
                    a = a.max(sample_square(&self.raw.seg, self.raw.side, u, v));
                }
                // (a soft edge the fit to the picture's edges then tightens)
                Source::Head([cx, cy, rx, ry]) => {
                    let d = (((u - cx) / rx).powi(2) + ((v - cy) / ry).powi(2)).sqrt();
                    a = a.max(((1.15 - d) / 0.3).clamp(0.0, 1.0));
                }
            }
        }
        // past the end of their crop (legs below it) the whole frame's outlines say where they are
        if !inside {
            for m in &self.raw.insts {
                a = a.max(sample_square(m, self.raw.side, u, v));
            }
        }
        // and the person segmentation wherever their share says it is them (a head their crop instance left out)
        a.max(sample_square(&self.raw.seg, self.raw.side, u, v))
    }

    fn weight_at(&self, n: usize, u: f32, v: f32) -> f32 {
        let (w, h) = (self.work_w, self.work_h);
        let wt = &self.people[n].weight;
        let fx = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
        let fy = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let p = |x: usize, y: usize| wt[y * w + x];
        let top = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * tx;
        let bot = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * tx;
        top + (bot - top) * ty
    }

    /// Person `n` (0 = the leftmost) as coverage 0..1 over the frame stretched to `side × side`.
    pub fn coverage(&self, n: usize, side: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; side * side];
        if n >= self.people.len() || side == 0 {
            return out;
        }
        out.par_chunks_mut(side).enumerate().for_each(|(y, row)| {
            let v = (y as f32 + 0.5) / side as f32;
            for (x, o) in row.iter_mut().enumerate() {
                let u = (x as f32 + 0.5) / side as f32;
                let wt = self.weight_at(n, u, v);
                if wt > 1e-3 {
                    *o = (wt * self.alpha(n, u, v)).clamp(0.0, 1.0);
                }
            }
        });
        out
    }

    /// Vision's person segmentation of the whole frame, 0..1 over the frame stretched to `side × side`.
    pub fn segmentation(&self, side: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; side * side];
        out.par_chunks_mut(side.max(1)).enumerate().for_each(|(y, row)| {
            let v = (y as f32 + 0.5) / side as f32;
            for (x, o) in row.iter_mut().enumerate() {
                *o = sample_square(&self.raw.seg, self.raw.side, (x as f32 + 0.5) / side as f32, v);
            }
        });
        out
    }

    /// Everyone (All People) over the frame stretched to `side × side`: the person segmentation and every person.
    pub fn union(&self, side: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; side * side];
        out.par_chunks_mut(side).enumerate().for_each(|(y, row)| {
            let v = (y as f32 + 0.5) / side as f32;
            for (x, o) in row.iter_mut().enumerate() {
                let u = (x as f32 + 0.5) / side as f32;
                let mut a = sample_square(&self.raw.seg, self.raw.side, u, v);
                for n in 0..self.people.len() {
                    let wt = self.weight_at(n, u, v);
                    if wt > 1e-3 {
                        a = a.max(wt * self.alpha(n, u, v));
                    }
                }
                *o = a.clamp(0.0, 1.0);
            }
        });
        out
    }
}

/// A person on the way to the split (work-grid units).
struct Cand {
    /// face box x, y, w, h in cells
    face: [f32; 4],
    /// index into the report's faces (`None`: seen from behind)
    raw: Option<usize>,
    pose: Option<Vec<Joint>>,
    sources: Vec<Source>,
}

/// The picture on the work grid: Lab (L scaled to 0..255 as 8-bit Lab is), from `rgb` (`w × h`) averaged down.
fn work_lab(rgb: &[u8], w: usize, h: usize, ww: usize, wh: usize) -> Vec<[f32; 3]> {
    let lin = |c: f32| {
        let c = c / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let f = |t: f32| if t > 0.008_856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let mut out = vec![[0.0f32; 3]; ww * wh];
    out.par_chunks_mut(ww).enumerate().for_each(|(y, row)| {
        let (sy0, sy1) = (y * h / wh, ((y + 1) * h / wh).max(y * h / wh + 1).min(h));
        for (x, o) in row.iter_mut().enumerate() {
            let (sx0, sx1) = (x * w / ww, ((x + 1) * w / ww).max(x * w / ww + 1).min(w));
            let (mut r, mut g, mut b, mut n) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let q = (sy * w + sx) * 3;
                    r += f32::from(rgb[q]);
                    g += f32::from(rgb[q + 1]);
                    b += f32::from(rgb[q + 2]);
                    n += 1.0;
                }
            }
            let (r, g, b) = (lin(r / n.max(1.0)), lin(g / n.max(1.0)), lin(b / n.max(1.0)));
            let (xx, yy, zz) = (
                (0.412_456 * r + 0.357_576 * g + 0.180_438 * b) / 0.950_456,
                0.212_673 * r + 0.715_152 * g + 0.072_175 * b,
                (0.019_334 * r + 0.119_192 * g + 0.950_304 * b) / 1.088_754,
            );
            let (fx, fy, fz) = (f(xx), f(yy), f(zz));
            *o = [(116.0 * fy - 16.0) * 2.55, 500.0 * (fx - fy), 200.0 * (fy - fz)];
        }
    });
    out
}

/// A separable Gaussian blur of a `w × h` plane (edges repeated).
fn blur(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let r = (sigma * 4.0).ceil().max(1.0) as isize;
    let k: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = k.iter().sum();
    let k: Vec<f32> = k.iter().map(|v| v / sum).collect();
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut a = 0.0;
            for (i, kv) in k.iter().enumerate() {
                let sx = (x as isize + i as isize - r).clamp(0, w as isize - 1) as usize;
                a += kv * src[y * w + sx];
            }
            tmp[y * w + x] = a;
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut a = 0.0;
            for (i, kv) in k.iter().enumerate() {
                let sy = (y as isize + i as isize - r).clamp(0, h as isize - 1) as usize;
                a += kv * tmp[sy * w + x];
            }
            out[y * w + x] = a;
        }
    }
    out
}

/// What crossing each cell costs: 1 plus the picture's edge strength there (Lab gradient, 0..3 of its 90th percentile).
fn edge_cost(lab: &[[f32; 3]], w: usize, h: usize) -> Vec<f32> {
    let ch: Vec<Vec<f32>> = (0..3).map(|c| blur(&lab.iter().map(|p| p[c]).collect::<Vec<_>>(), w, h, 1.0)).collect();
    let mut g = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let at = |c: &Vec<f32>, dx: isize, dy: isize| {
                let sx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                let sy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                c[sy * w + sx]
            };
            let mut s = 0.0;
            for c in &ch {
                let gx = at(c, 1, -1) + 2.0 * at(c, 1, 0) + at(c, 1, 1) - at(c, -1, -1) - 2.0 * at(c, -1, 0) - at(c, -1, 1);
                let gy = at(c, -1, 1) + 2.0 * at(c, 0, 1) + at(c, 1, 1) - at(c, -1, -1) - 2.0 * at(c, 0, -1) - at(c, 1, -1);
                s += gx * gx + gy * gy;
            }
            g[y * w + x] = s.sqrt();
        }
    }
    let mut sorted = g.clone();
    sorted.sort_by(f32::total_cmp);
    // (at least one Lab unit: a flat picture has no edges, not edges everywhere)
    let p90 = sorted.get((sorted.len().saturating_sub(1)) * 9 / 10).copied().unwrap_or(0.0).max(1.0);
    g.iter().map(|v| 1.0 + ALPHA * (v / p90).clamp(0.0, 3.0)).collect()
}

/// Cells of an ellipse (centre and semi-axes in cells).
fn ellipse(w: usize, h: usize, cx: f32, cy: f32, ax: f32, ay: f32, mut put: impl FnMut(usize)) {
    let (ax, ay) = (ax.max(1.0), ay.max(1.0));
    let (y0, y1) = ((cy - ay).floor().max(0.0) as usize, ((cy + ay).ceil().max(0.0) as usize).min(h.saturating_sub(1)));
    let (x0, x1) = ((cx - ax).floor().max(0.0) as usize, ((cx + ax).ceil().max(0.0) as usize).min(w.saturating_sub(1)));
    for y in y0..=y1 {
        for x in x0..=x1 {
            let (dx, dy) = ((x as f32 - cx) / ax, (y as f32 - cy) / ay);
            if dx * dx + dy * dy <= 1.0 {
                put(y * w + x);
            }
        }
    }
}

/// Cells within `width / 2` of the segment `a`–`b` (cells).
fn line(w: usize, h: usize, a: [f32; 2], b: [f32; 2], width: f32, mut put: impl FnMut(usize)) {
    let r = width / 2.0;
    let (x0, x1) = ((a[0].min(b[0]) - r).floor().max(0.0) as usize, ((a[0].max(b[0]) + r).ceil().max(0.0) as usize).min(w.saturating_sub(1)));
    let (y0, y1) = ((a[1].min(b[1]) - r).floor().max(0.0) as usize, ((a[1].max(b[1]) + r).ceil().max(0.0) as usize).min(h.saturating_sub(1)));
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = (dx * dx + dy * dy).max(1e-6);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let (px, py) = (x as f32 - a[0], y as f32 - a[1]);
            let t = ((px * dx + py * dy) / len2).clamp(0.0, 1.0);
            let (ex, ey) = (px - t * dx, py - t * dy);
            if ex * ex + ey * ey <= r * r {
                put(y * w + x);
            }
        }
    }
}

/// Binary erosion by a `k × k` square (cells past the edge count as set).
fn erode(m: &[bool], w: usize, h: usize, k: usize) -> Vec<bool> {
    let r = (k / 2) as isize;
    let mut out = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            if !m[y * w + x] {
                continue;
            }
            let mut all = true;
            'n: for dy in -r..=r {
                for dx in -r..=r {
                    let (sx, sy) = (x as isize + dx, y as isize + dy);
                    if sx >= 0 && sy >= 0 && (sx as usize) < w && (sy as usize) < h && !m[sy as usize * w + sx as usize] {
                        all = false;
                        break 'n;
                    }
                }
            }
            out[y * w + x] = all;
        }
    }
    out
}

/// Person `k`'s seeds well below their face (half a face height under its bottom and on): their body, as their
/// skeleton or neck line says (a shoulder line next to the face says little about whose body is whose).
fn body_seeds(seeds: &[i32], p: &Cand, k: usize, ww: usize) -> Vec<usize> {
    let below = p.face[1] + p.face[3] * 1.5;
    (0..seeds.len()).filter(|i| seeds[*i] == k as i32 && (*i / ww) as f32 > below).collect()
}

/// Whether cell `i` is in the face core of anyone but person `k`.
fn other_core(cores: &[Vec<bool>], i: usize, k: usize) -> bool {
    cores.iter().enumerate().any(|(j, c)| j != k && c[i])
}

const NEIGHBOURS: [(isize, isize, f32); 8] =
    [(-1, 0, 1.0), (1, 0, 1.0), (0, -1, 1.0), (0, 1, 1.0), (-1, -1, 1.414), (1, -1, 1.414), (-1, 1, 1.414), (1, 1, 1.414)];

/// The people of a photo told apart, from the helper's report and the picture it saw (`rgb`, `w × h`).
/// Deterministic: the same input gives the same people in the same order.
#[allow(clippy::cognitive_complexity)] // One numbered pipeline (steps 1–6) over shared work-grid planes; split apart it reads worse.
pub fn split(raw: &PeopleRaw, rgb: &[u8], w: usize, h: usize) -> PeopleSplit {
    let s = WORK as f32 / w.max(h).max(1) as f32;
    let ww = ((w as f32 * s).round() as usize).max(1);
    let wh = ((h as f32 * s).round() as usize).max(1);
    let cells = ww * wh;
    let empty = |raw: &PeopleRaw| PeopleSplit { people: vec![], labels: vec![-1; cells], work_w: ww, work_h: wh, raw: raw.clone() };
    if rgb.len() != w * h * 3 || w == 0 || h == 0 {
        return empty(raw);
    }
    // the report's planes on the work grid
    let on_grid = |f: &dyn Fn(f32, f32) -> f32| -> Vec<f32> {
        let mut out = vec![0.0f32; cells];
        for y in 0..wh {
            for x in 0..ww {
                out[y * ww + x] = f((x as f32 + 0.5) / ww as f32, (y as f32 + 0.5) / wh as f32);
            }
        }
        out
    };
    let crops: Vec<Vec<f32>> = raw.faces.iter().map(|f| if f.label > 0 { on_grid(&|u, v| sample_crop(f, u, v)) } else { vec![] }).collect();
    let insts: Vec<Vec<f32>> = raw.insts.iter().map(|m| on_grid(&|u, v| sample_square(m, raw.side, u, v))).collect();
    let seg = on_grid(&|u, v| sample_square(&raw.seg, raw.side, u, v));
    let (fw, fh) = (ww as f32, wh as f32);
    let cell_box = |r: [f32; 4]| [r[0] * fw, r[1] * fh, r[2] * fw, r[3] * fh];
    // mean of a plane over a face's core (the middle half of its box)
    let core_mean = |m: &[f32], b: [f32; 4]| -> f32 {
        let (x0, y0) = ((b[0] + b[2] * 0.25).max(0.0) as usize, (b[1] + b[3] * 0.25).max(0.0) as usize);
        let (x1, y1) = (((b[0] + b[2] * 0.75) as usize).min(ww), ((b[1] + b[3] * 0.75) as usize).min(wh));
        let (mut sum, mut n) = (0.0, 0.0);
        for y in y0..y1 {
            for x in x0..x1 {
                sum += m[y * ww + x];
                n += 1.0;
            }
        }
        if n > 0.0 { sum / n } else { 0.0 }
    };

    // 1. faces → people
    let widest = raw.faces.iter().map(|f| f.rect[2] * w as f32).fold(0.0f32, f32::max);
    let mut people: Vec<Cand> = Vec::new();
    for (i, f) in raw.faces.iter().enumerate() {
        if f.rect[2] * (w as f32) < 0.3 * widest {
            continue;
        }
        let b = cell_box(f.rect);
        if f.label > 0 {
            // a face on a screen or a poster: the person "under" it starts far below it
            let bottom = f.rect[1] + f.rect[3];
            if bottom + 2.5 * f.rect[3] < 1.0 {
                let c = &crops[i];
                let (x0, x1) = (b[0].max(0.0) as usize, ((b[0] + b[2]).ceil() as usize).min(ww));
                let start = (b[1].max(0.0) as usize..wh).find(|y| (x0..x1).any(|x| c[y * ww + x] >= 0.5));
                let gap = start.map_or(f32::INFINITY, |y| (y as f32 - (b[1] + b[3])) / b[3].max(1e-3));
                if gap > 2.5 {
                    continue;
                }
            }
            people.push(Cand { face: b, raw: Some(i), pose: None, sources: vec![Source::Crop(i)] });
        } else {
            // no crop instance: the whole frame's person under the face, or its person segmentation
            let best = insts.iter().enumerate().map(|(j, m)| (j, core_mean(m, b))).max_by(|a, b| a.1.total_cmp(&b.1));
            let source = match best {
                Some((j, v)) if v >= 0.3 => Source::Inst(j),
                _ if core_mean(&seg, b) >= 0.3 => Source::Seg,
                _ => continue,
            };
            people.push(Cand { face: b, raw: Some(i), pose: None, sources: vec![source] });
        }
    }
    // the largest faces, left to right
    people.sort_by(|a, b| b.face[2].total_cmp(&a.face[2]));
    people.truncate(MAX_PEOPLE);
    people.sort_by(|a, b| (a.face[0] + a.face[2] / 2.0).total_cmp(&(b.face[0] + b.face[2] / 2.0)));

    // 2. body poses: each to the face holding most of its head joints (at least two)
    let mut used = vec![false; raw.poses.len()];
    for p in &mut people {
        let [x, y, bw, bh] = p.face;
        let mut best: Option<(usize, usize)> = None;
        for (pi, pose) in raw.poses.iter().enumerate() {
            if used[pi] {
                continue;
            }
            let n = pose
                .iter()
                .filter(|j| j.id <= RIGHT_EAR && j.conf >= JOINT_MIN)
                .filter(|j| {
                    let (px, py) = (j.x * fw, j.y * fh);
                    px >= x - 0.2 * bw && px <= x + 1.2 * bw && py >= y - 0.2 * bh && py <= y + 1.2 * bh
                })
                .count();
            if n >= 2 && best.is_none_or(|(bn, _)| n > bn) {
                best = Some((n, pi));
            }
        }
        if let Some((_, pi)) = best {
            used[pi] = true;
            p.pose = Some(raw.poses[pi].iter().filter(|j| j.conf >= JOINT_MIN).copied().collect());
        }
    }

    // 3. seeds: each face's core, and their neck or skeleton
    let mut seeds = vec![-1i32; cells];
    let mut cores: Vec<Vec<bool>> = Vec::new();
    for p in &people {
        let [x, y, bw, bh] = p.face;
        let mut c = vec![false; cells];
        ellipse(ww, wh, x + bw / 2.0, y + bh / 2.0, bw * 0.33, bh * 0.38, |i| c[i] = true);
        cores.push(c);
    }
    for (k, p) in people.iter().enumerate() {
        let [x, y, bw, bh] = p.face;
        let mut m: Vec<usize> = (0..cells).filter(|i| cores[k][*i]).collect();
        let t = (bw * 0.14).max(2.0);
        let joint = |id: u8| p.pose.as_ref().and_then(|j| j.iter().find(|j| j.id == id)).map(|j| [j.x * fw, j.y * fh]);
        if p.pose.is_some() {
            for (a, b) in BONES {
                if let (Some(a), Some(b)) = (joint(a), joint(b)) {
                    line(ww, wh, a, b, t, |i| m.push(i));
                }
            }
        } else if let Some(f) = p.raw.map(|i| &raw.faces[i]) {
            // a neck line from the chin down (from the landmarks; else from the face's roll)
            let (chin, down) = if f.down != [0.0, 0.0] {
                ([f.chin[0] * fw, f.chin[1] * fh], f.down)
            } else {
                ([x + bw / 2.0, y + bh], [-f.roll.sin(), f.roll.cos()])
            };
            let a = [chin[0] + down[0] * bh * 0.12, chin[1] + down[1] * bh * 0.12];
            let b = [chin[0] + down[0] * bh * 0.55, chin[1] + down[1] * bh * 0.55];
            line(ww, wh, a, b, t, |i| m.push(i));
        }
        for i in m {
            if seeds[i] == -1 && !other_core(&cores, i, k) {
                seeds[i] = k as i32;
            }
        }
    }

    // 4. own regions: a person's crop instance, and any other crop instance their body seeds mostly lie in (Vision
    // now and then gives a head one instance and the body another person's)
    let plane_of = |s: &Source| -> &Vec<f32> {
        match s {
            Source::Crop(i) => &crops[*i],
            Source::Inst(i) => &insts[*i],
            Source::Seg => &seg,
            // (never a person's first source: a head is added after the own regions)
            Source::Head(_) => &seg,
        }
    };
    let base: Vec<Vec<f32>> = people.iter().map(|p| plane_of(&p.sources[0]).clone()).collect();
    let mut own = base.clone();
    for k in 0..people.len() {
        let body = body_seeds(&seeds, &people[k], k, ww);
        if body.len() < 4 {
            continue;
        }
        for j in 0..people.len() {
            if j == k || !matches!(people[j].sources[0], Source::Crop(_)) {
                continue;
            }
            let inside = body.iter().filter(|i| base[j][**i] >= 0.5).count();
            if inside as f32 >= 0.3 * body.len() as f32 {
                for i in 0..cells {
                    own[k][i] = own[k][i].max(base[j][i]);
                }
                let s = people[j].sources[0].clone();
                if !people[k].sources.contains(&s) {
                    people[k].sources.push(s);
                }
            }
        }
    }

    // 4a. a face their crop instance doesn't hold (it found the person in front, or no one: someone dark against the
    // dark, behind someone else): their head at least, so they're listed and their face can be masked. (Not the
    // person segmentation round the face: low-res, it runs onto whatever is behind them.)
    for k in 0..people.len() {
        if people[k].raw.is_none() || core_mean(&own[k], people[k].face) >= 0.3 {
            continue;
        }
        let [x, y, bw, bh] = people[k].face;
        let (cx, cy, rx, ry) = (x + bw / 2.0, y + bh * 0.4, bw * 0.75, bh * 0.95);
        ellipse(ww, wh, cx, cy, rx, ry, |i| own[k][i] = 1.0);
        people[k].sources.push(Source::Head([cx / fw, cy / fh, rx / fw, ry / fh]));
    }

    // 4b. where the whole frame's outlines tell two people apart, a crop's merge doesn't join them: a person's own
    // region loses what a whole-frame instance holds that has someone else's face and not theirs (a crop round
    // one face now and then takes in the neighbour's body; over the whole frame Vision kept them apart)
    let inst_of = |b: [f32; 4]| -> Option<usize> {
        insts.iter().enumerate().map(|(j, m)| (j, core_mean(m, b))).filter(|(_, v)| *v >= 0.5).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(j, _)| j)
    };
    let face_inst: Vec<Option<usize>> = people.iter().map(|p| inst_of(p.face)).collect();
    for k in 0..people.len() {
        let Some(mine) = face_inst[k] else { continue };
        let body = body_seeds(&seeds, &people[k], k, ww);
        let theirs: Vec<usize> = (0..insts.len())
            .filter(|j| *j != mine && face_inst.iter().enumerate().any(|(o, fi)| o != k && *fi == Some(*j)))
            // (unless their own body lies in it: Vision gave their body the instance and their head another)
            .filter(|j| body.len() < 4 || (body.iter().filter(|i| insts[*j][**i] >= 0.5).count() as f32) < 0.3 * body.len() as f32)
            .collect();
        for i in 0..cells {
            let v = theirs.iter().map(|j| insts[*j][i]).fold(0.0f32, f32::max);
            if v >= 0.5 && insts[mine][i] < 0.3 {
                own[k][i] = own[k][i].min(1.0 - v);
            }
        }
    }

    // 4c. a body hangs under its head: without a skeleton to the hips, a spine from the neck straight down (bodies
    // stay upright while heads tilt), inside the person's own region and short of anyone else's face
    for k in 0..people.len() {
        let p = &people[k];
        let [x, y, bw, bh] = p.face;
        let joint = |id: u8| p.pose.as_ref().and_then(|j| j.iter().find(|j| j.id == id)).map(|j| [j.x * fw, j.y * fh]);
        if joint(ROOT).is_some() || joint(L_HIP).is_some() || joint(R_HIP).is_some() {
            continue;
        }
        // from the neck: the skeleton's, else the lowest seed of theirs under the face (the end of the neck line the
        // chin gave), else under the face's middle
        let neck_line = (0..cells).filter(|i| seeds[*i] == k as i32 && !cores[k][*i] && (*i / ww) as f32 > y + bh).max_by_key(|i| *i / ww);
        let start = joint(NECK)
            .or_else(|| neck_line.map(|i| [(i % ww) as f32 + 0.5, (i / ww) as f32 + 0.5]))
            .unwrap_or([x + bw / 2.0, y + bh * 1.4]);
        let t = (bw * 0.14).max(2.0);
        let blocked = |cx: f32, cy: f32| {
            people.iter().enumerate().any(|(j, o)| {
                let [ox, oy, ow, oh] = o.face;
                j != k && cx >= ox - ow * 0.15 && cx <= ox + ow * 1.15 && cy >= oy - oh * 0.15 && cy <= oy + oh * 1.15
            })
        };
        let mut end = start;
        let mut cy = start[1];
        while cy < start[1] + bh * 1.6 && cy < fh - 1.0 {
            let i = cy as usize * ww + (start[0].clamp(0.0, fw - 1.0) as usize);
            if own[k][i] < 0.5 || blocked(start[0], cy) {
                break;
            }
            end = [start[0], cy];
            cy += 1.0;
        }
        if end[1] - start[1] >= bh * 0.3 {
            line(ww, wh, start, end, t, |i| {
                if seeds[i] == -1 && own[k][i] >= 0.5 && !other_core(&cores, i, k) {
                    seeds[i] = k as i32;
                }
            });
        }
    }

    // 5. people seen from behind: a whole-frame outline no one's own region claims
    let mut claimed: Vec<bool> = (0..cells).map(|i| own.iter().any(|o| o[i] >= 0.5)).collect();
    for (j, m) in insts.iter().enumerate() {
        if people.len() >= MAX_PEOPLE {
            break;
        }
        let px: Vec<bool> = m.iter().map(|v| *v >= 0.5).collect();
        let area = px.iter().filter(|v| **v).count();
        let taken = (0..cells).filter(|i| px[*i] && claimed[*i]).count();
        if (area as f32) < 0.01 * cells as f32 || taken as f32 > 0.3 * area as f32 {
            continue;
        }
        let (mut top, mut bottom, mut left, mut right) = (wh, 0, ww, 0);
        for i in (0..cells).filter(|i| px[*i]) {
            let (x, y) = (i % ww, i / ww);
            (top, bottom, left, right) = (top.min(y), bottom.max(y), left.min(x), right.max(x));
        }
        let head = top as f32 + (bottom - top) as f32 * 0.15;
        let (mut sx, mut n) = (0.0, 0.0);
        for i in (0..cells).filter(|i| px[*i] && ((*i / ww) as f32) < head) {
            sx += (i % ww) as f32;
            n += 1.0;
        }
        let cx = if n > 0.0 { sx / n } else { (left + right) as f32 / 2.0 };
        let hw = ((right - left) as f32 * 0.25).max(4.0);
        let k = people.len() as i32;
        let free: Vec<bool> = (0..cells).map(|i| px[i] && !claimed[i]).collect();
        for (i, e) in erode(&free, ww, wh, 5).into_iter().enumerate() {
            if e && seeds[i] == -1 {
                seeds[i] = k;
            }
        }
        people.push(Cand { face: [cx - hw / 2.0, top as f32, hw, hw], raw: None, pose: None, sources: vec![Source::Inst(j)] });
        cores.push(vec![false; cells]);
        own.push(m.clone());
        for i in 0..cells {
            claimed[i] |= px[i];
        }
    }
    let n = people.len();
    if n == 0 {
        return empty(raw);
    }

    // a seed outside the person's own region is a joint Vision put on the wrong body or on the background
    for i in 0..cells {
        let k = seeds[i];
        if k >= 0 && !cores[k as usize][i] && own[k as usize][i] < 0.5 {
            seeds[i] = -1;
        }
    }

    // 6. the part of a person's own region that is theirs alone seeds them too
    let cand: Vec<Vec<bool>> = (0..n).map(|k| (0..cells).map(|i| (own[k][i] >= 0.5 || cores[k][i]) && !other_core(&cores, i, k)).collect()).collect();
    for k in 0..n {
        let ex: Vec<bool> = (0..cells)
            .map(|i| {
                cand[k][i]
                    && own[k][i] >= 0.8
                    && (0..n).filter(|j| cand[*j][i]).count() == 1
                    && (0..n).all(|j| j == k || own[j][i] < 0.3)
            })
            .collect();
        for (i, e) in erode(&ex, ww, wh, 3).into_iter().enumerate() {
            if e && seeds[i] == -1 {
                seeds[i] = k as i32;
            }
        }
    }

    // 7.–9. everyone grows at once over what Vision calls a person (its instances and its person segmentation: in
    // shadow the instances often stop short of an arm or dark clothes the segmentation still holds, a little unsure),
    // along the picture's edges; outside their own region a step costs a person more; the first to reach a cell keeps it
    let domain: Vec<bool> = (0..cells)
        .map(|i| seeds[i] >= 0 || own.iter().any(|o| o[i] >= 0.5) || insts.iter().any(|m| m[i] >= 0.35) || seg[i] >= 0.4)
        .collect();
    let lab_img = work_lab(rgb, w, h, ww, wh);
    let cost = edge_cost(&lab_img, ww, wh);
    let mut dist = vec![f32::INFINITY; cells];
    let mut done = vec![false; cells];
    let mut labels = vec![-1i16; cells];
    let mut heap: BinaryHeap<Reverse<(u32, u32, u16)>> = BinaryHeap::new();
    for i in 0..cells {
        if seeds[i] >= 0 && domain[i] {
            dist[i] = 0.0;
            heap.push(Reverse((0, i as u32, seeds[i] as u16)));
        }
    }
    while let Some(Reverse((d, i, k))) = heap.pop() {
        let i = i as usize;
        if done[i] {
            continue;
        }
        done[i] = true;
        labels[i] = k as i16;
        let d = f32::from_bits(d);
        let (x, y) = ((i % ww) as isize, (i / ww) as isize);
        for (dx, dy, st) in NEIGHBOURS {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx >= ww as isize || ny >= wh as isize {
                continue;
            }
            let j = ny as usize * ww + nx as usize;
            if !domain[j] || done[j] {
                continue;
            }
            let out = if own[k as usize][j] < 0.5 { LAMBDA } else { 0.0 };
            let nd = d + st * ((cost[i] + cost[j]) * 0.5 + out);
            if nd < dist[j] {
                dist[j] = nd;
                heap.push(Reverse((nd.to_bits(), j as u32, k)));
            }
        }
    }

    // 10. each person keeps the pieces of their region that hold their face (someone seen from behind: their seed);
    // a stray piece goes to whoever surrounds it most, or to no one
    let anchor: Vec<Vec<bool>> =
        (0..n).map(|k| if people[k].raw.is_some() { cores[k].clone() } else { (0..cells).map(|i| seeds[i] == k as i32).collect() }).collect();
    let mut seen = vec![false; cells];
    for start in 0..cells {
        if seen[start] || labels[start] < 0 {
            continue;
        }
        let k = labels[start];
        let mut piece = vec![start];
        seen[start] = true;
        let mut q = 0;
        while q < piece.len() {
            let i = piece[q];
            q += 1;
            let (x, y) = ((i % ww) as isize, (i / ww) as isize);
            for (dx, dy, _) in NEIGHBOURS {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= ww as isize || ny >= wh as isize {
                    continue;
                }
                let j = ny as usize * ww + nx as usize;
                if !seen[j] && labels[j] == k {
                    seen[j] = true;
                    piece.push(j);
                }
            }
        }
        if piece.iter().any(|i| anchor[k as usize][*i]) {
            continue;
        }
        let mut ring = vec![0usize; n];
        for &i in &piece {
            let (x, y) = ((i % ww) as isize, (i / ww) as isize);
            for (dx, dy, _) in NEIGHBOURS {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= ww as isize || ny >= wh as isize {
                    continue;
                }
                let l = labels[ny as usize * ww + nx as usize];
                if l >= 0 && l != k {
                    ring[l as usize] += 1;
                }
            }
        }
        let to = ring.iter().enumerate().filter(|(_, c)| **c > 0).max_by_key(|(j, c)| (**c, Reverse(*j))).map_or(-1, |(j, _)| j as i16);
        for i in piece {
            labels[i] = to;
        }
    }

    // 11. left to right, each with their share of every cell, a little soft at the borders
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|a, b| (people[*a].face[0] + people[*a].face[2] / 2.0).total_cmp(&(people[*b].face[0] + people[*b].face[2] / 2.0)));
    let mut new_of = vec![0i16; n];
    for (to, from) in order.iter().enumerate() {
        new_of[*from] = to as i16;
    }
    for l in &mut labels {
        if *l >= 0 {
            *l = new_of[*l as usize];
        }
    }
    let out: Vec<SplitPerson> = order
        .iter()
        .enumerate()
        .map(|(to, from)| {
            let p = &people[*from];
            let one: Vec<f32> = labels.iter().map(|l| if *l == to as i16 { 1.0 } else { 0.0 }).collect();
            let weight = blur(&one, ww, wh, 0.8);
            let face_rect = [p.face[0] / fw, p.face[1] / fh, p.face[2] / fw, p.face[3] / fh];
            PeopleSplit::thumb_box(p, face_rect, &own[*from], ww, wh, w, h, weight, p.sources.clone())
        })
        .collect();
    PeopleSplit { people: out, labels, work_w: ww, work_h: wh, raw: raw.clone() }
}

impl PeopleSplit {
    /// A person's picture: their face with a little room round it, square on the photo; someone seen from behind,
    /// the top of their outline.
    #[allow(clippy::too_many_arguments)]
    fn thumb_box(p: &Cand, face_rect: [f32; 4], own: &[f32], ww: usize, wh: usize, w: usize, h: usize, weight: Vec<f32>, sources: Vec<Source>) -> SplitPerson {
        let (iw, ih) = (w as f32, h as f32);
        let mut b = if p.raw.is_some() {
            let s = (face_rect[2] * iw).max(face_rect[3] * ih) * 1.5;
            let (cx, cy) = (face_rect[0] + face_rect[2] / 2.0, face_rect[1] + face_rect[3] / 2.0);
            [cx - s / iw / 2.0, cy - s / ih / 2.0, s / iw, s / ih]
        } else {
            let (mut top, mut bottom, mut left, mut right) = (wh, 0, ww, 0);
            for (i, v) in own.iter().enumerate() {
                if *v >= 0.5 {
                    let (x, y) = (i % ww, i / ww);
                    (top, bottom, left, right) = (top.min(y), bottom.max(y), left.min(x), right.max(x));
                }
            }
            let bw = (right.saturating_sub(left) + 1) as f32 / ww as f32 * iw;
            let bh = (bottom.saturating_sub(top) + 1) as f32 / wh as f32 * ih;
            let s = bw.min(bh * 0.45).max(1.0);
            let cx = face_rect[0] + face_rect[2] / 2.0;
            [cx - s / iw / 2.0, top as f32 / wh as f32, s / iw, s / ih]
        };
        // inside the frame
        let (x0, y0) = (b[0].max(0.0), b[1].max(0.0));
        let (x1, y1) = ((b[0] + b[2]).min(1.0), (b[1] + b[3]).min(1.0));
        b = [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)];
        SplitPerson { face: b, face_rect, faceless: p.raw.is_none(), weight, sources }
    }
}

#[cfg(test)]
#[path = "classic_people_tests.rs"]
mod tests;
