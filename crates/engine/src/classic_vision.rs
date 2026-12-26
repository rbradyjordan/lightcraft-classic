//! LightCraft Classic: Select Subject / People / Background from macOS Vision.
//!
//! The selection is made by a small helper (`lcc-vision`, built from
//! `packaging/macos/vision/lcc-vision.swift` and shipped next to the app's binary) and stored
//! with the mask as a [`SegMask`], like a SAM 3 selection: renders and exports never need the
//! helper, and nothing is downloaded.

use lightcraft_catalog::PhotoId;
use lightcraft_develop::{DevelopSettings, Mask, MaskShape, SegMask};

use crate::Session;

mod serve;

/// Grid the selection is stored on.
const SIDE: usize = 1024;
/// The grid a selection is computed on, twice the stored one each way: the stored whole-photo grid is its average and
/// the part around the selection's edge is kept at this resolution as detail patches ([`Selection::from_fine`]).
pub(crate) const FINE_SIDE: usize = 2 * SIDE;
/// Long edge of the picture a selection is computed from.
pub(crate) const FINE_EDGE: usize = 2016;

/// A model's selection of a photo: the whole-photo grid and finer patches around its edge.
#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub seg: SegMask,
    pub detail: Vec<SegMask>,
}

impl Selection {
    /// From `side × side` logits over the whole photo, `side` up to twice the stored grid: the stored grid is their
    /// average, and where the selection has an edge (anywhere it is neither surely in nor surely out) the logits are
    /// kept as they are in up to four patches over that part of the photo.
    pub(crate) fn from_fine(side: usize, logits: &[f32]) -> Selection {
        let max = lightcraft_develop::segmask::MAX_SIDE;
        if side <= max || logits.len() != side * side {
            return Selection { seg: SegMask::from_logits(side.min(max), logits), detail: vec![] };
        }
        // bilinear sample of the fine grid at fine-cell coordinates (cell centres at +0.5)
        let at = |fx: f32, fy: f32| {
            let (fx, fy) = ((fx - 0.5).clamp(0.0, (side - 1) as f32), (fy - 0.5).clamp(0.0, (side - 1) as f32));
            let (x0, y0) = (fx as usize, fy as usize);
            let (x1, y1) = ((x0 + 1).min(side - 1), (y0 + 1).min(side - 1));
            let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
            let top = logits[y0 * side + x0] + (logits[y0 * side + x1] - logits[y0 * side + x0]) * tx;
            let bot = logits[y1 * side + x0] + (logits[y1 * side + x1] - logits[y1 * side + x0]) * tx;
            top + (bot - top) * ty
        };
        let grid = |x0: f32, y0: f32, x1: f32, y1: f32| -> Vec<f32> {
            let mut out = Vec::with_capacity(max * max);
            for y in 0..max {
                let fy = y0 + (y as f32 + 0.5) / max as f32 * (y1 - y0);
                for x in 0..max {
                    out.push(at(x0 + (x as f32 + 0.5) / max as f32 * (x1 - x0), fy));
                }
            }
            out
        };
        use rayon::prelude::*;
        let s = side as f32;
        // (the whole-photo grid and the patches are made side by side: each is the same whichever is made first)
        let whole = || SegMask::from_logits(max, &grid(0.0, 0.0, s, s));
        // the edge's bounding box, in fine cells, with a margin
        let (bx0, by0, bx1, by1) = logits
            .par_chunks(side)
            .enumerate()
            .filter_map(|(y, row)| {
                let x0 = row.iter().position(|v| v.abs() < 7.0)?;
                let x1 = row.iter().rposition(|v| v.abs() < 7.0)?;
                Some((x0, y, x1 + 1, y + 1))
            })
            .reduce(|| (side, side, 0usize, 0usize), |a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)));
        if bx1 <= bx0 || by1 <= by0 {
            return Selection { seg: whole(), detail: vec![] };
        }
        const MARGIN: usize = 24;
        let (bx0, by0, bx1, by1) = (bx0.saturating_sub(MARGIN), by0.saturating_sub(MARGIN), (bx1 + MARGIN).min(side), (by1 + MARGIN).min(side));
        // one patch holds `max` cells each way: a wider box is split in two that way (they overlap a little, so
        // there is no seam between them)
        let spans = |a: usize, b: usize| -> Vec<(f32, f32)> {
            if b - a <= max {
                vec![(a as f32, b as f32)]
            } else {
                let mid = (a + b) / 2;
                vec![(a as f32, (mid + 8).min(b) as f32), (mid.saturating_sub(8).max(a) as f32, b as f32)]
            }
        };
        let parts: Vec<(f32, f32, f32, f32)> = spans(by0, by1).into_iter().flat_map(|(y0, y1)| spans(bx0, bx1).into_iter().map(move |(x0, x1)| (x0, y0, x1, y1))).collect();
        let (seg, detail) = rayon::join(whole, || {
            parts
                .par_iter()
                .map(|&(x0, y0, x1, y1)| {
                    let rect = [f64::from(x0 / s), f64::from(y0 / s), f64::from(x1 / s), f64::from(y1 / s)];
                    SegMask::from_logits_in(max, &grid(x0, y0, x1, y1), rect)
                })
                .collect()
        });
        Selection { seg, detail }
    }
}

/// What Vision can select.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisionKind {
    Subject,
    People,
    Background,
    /// A part of every face found (Vision face landmarks).
    Part(FacePart),
    /// One person of the photo (1 = the leftmost, [`crate::classic_people`]): all of them, or a part of them.
    Person(u8, Option<FacePart>),
    /// The writing in the photo: signs, labels, lettering (Vision text recognition; the letters themselves).
    Text,
    /// Sky or a Landscape class, from the scene model ([`crate::classic_scene`]).
    Scene(crate::classic_scene::SceneKind),
}

/// The People parts: the face's, from Vision's face landmarks, and Lightroom's Body Skin and Clothes (the rest of the
/// person told apart by the face skin's colour, [`crate::classic_body`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FacePart {
    FaceSkin,
    Teeth,
    Sclera,
    Iris,
    Eyes,
    Lips,
    Eyebrows,
    Hair,
    BodySkin,
    Clothes,
}

impl FacePart {
    pub const ALL: [FacePart; 10] = [
        FacePart::FaceSkin,
        FacePart::Teeth,
        FacePart::Sclera,
        FacePart::Iris,
        FacePart::Eyes,
        FacePart::Lips,
        FacePart::Eyebrows,
        FacePart::Hair,
        FacePart::BodySkin,
        FacePart::Clothes,
    ];

    /// Body Skin and Clothes: worked out from the person, not drawn from the face's landmarks.
    pub fn on_body(self) -> bool {
        matches!(self, FacePart::BodySkin | FacePart::Clothes)
    }

    /// The description stored with the selection, and the helper's mode without the space.
    pub fn text(self) -> &'static str {
        match self {
            FacePart::FaceSkin => "face skin",
            FacePart::Teeth => "teeth",
            FacePart::Sclera => "eye sclera",
            FacePart::Iris => "iris and pupil",
            FacePart::Eyes => "eyes",
            FacePart::Lips => "lips",
            FacePart::Eyebrows => "eyebrows",
            FacePart::Hair => "hair",
            FacePart::BodySkin => "body skin",
            FacePart::Clothes => "clothes",
        }
    }

    fn mode(self) -> &'static str {
        match self {
            FacePart::FaceSkin => "faceskin",
            FacePart::Teeth => "teeth",
            FacePart::Sclera => "sclera",
            FacePart::Iris => "iris",
            FacePart::Eyes => "eyes",
            FacePart::Lips => "lips",
            FacePart::Eyebrows => "eyebrows",
            FacePart::Hair => "hair",
            FacePart::BodySkin | FacePart::Clothes => "body",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FacePart::FaceSkin => "Face Skin",
            FacePart::Teeth => "Teeth",
            FacePart::Sclera => "Eye Sclera",
            FacePart::Iris => "Iris and Pupil",
            FacePart::Eyes => "Eyes",
            FacePart::Lips => "Lips",
            FacePart::Eyebrows => "Eyebrows",
            FacePart::Hair => "Hair",
            FacePart::BodySkin => "Body Skin",
            FacePart::Clothes => "Clothes",
        }
    }
}

impl VisionKind {
    /// From a mask kind or a description ("subject", "people", "person", "background").
    pub fn parse(s: &str) -> Option<VisionKind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "subject" | "select subject" => Some(VisionKind::Subject),
            "people" | "person" | "persons" | "portrait" => Some(VisionKind::People),
            other if other.starts_with("person ") => {
                let rest = &other["person ".len()..];
                let (n, part) = rest.split_once(' ').map_or((rest, None), |(n, part)| (n, Some(part)));
                let n = n.parse::<u8>().ok().filter(|n| (1..=MAX_PEOPLE as u8).contains(n))?;
                match part {
                    None => Some(VisionKind::Person(n, None)),
                    Some(part) => FacePart::ALL.into_iter().find(|p| p.text() == part).map(|p| VisionKind::Person(n, Some(p))),
                }
            }
            "background" | "select background" => Some(VisionKind::Background),
            "text" | "select text" | "writing" | "lettering" => Some(VisionKind::Text),
            "faceskin" | "skin" => Some(VisionKind::Part(FacePart::FaceSkin)),
            "sclera" => Some(VisionKind::Part(FacePart::Sclera)),
            "iris" => Some(VisionKind::Part(FacePart::Iris)),
            "bodyskin" => Some(VisionKind::Part(FacePart::BodySkin)),
            "clothing" => Some(VisionKind::Part(FacePart::Clothes)),
            other => FacePart::ALL
                .into_iter()
                .find(|p| p.text() == other)
                .map(VisionKind::Part)
                .or_else(|| crate::classic_scene::SceneKind::parse(other).map(VisionKind::Scene)),
        }
    }

    /// Whether this kind can be computed here: Vision's need the helper, the scene's the scene model.
    pub fn ready(self) -> bool {
        match self {
            VisionKind::Scene(_) => crate::classic_scene::scene_installed(),
            _ => cfg!(target_os = "macos") && helper().is_some(),
        }
    }

    /// The description stored with the selection.
    pub fn text(self) -> &'static str {
        match self {
            VisionKind::Subject => "subject",
            VisionKind::People => "people",
            VisionKind::Background => "background",
            VisionKind::Text => "text",
            VisionKind::Part(p) => p.text(),
            VisionKind::Person(n, part) => person_text(n, part),
            VisionKind::Scene(k) => k.text(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            VisionKind::Subject => "Subject",
            VisionKind::People => "People",
            VisionKind::Background => "Background",
            VisionKind::Text => "Text",
            VisionKind::Part(p) => p.label(),
            VisionKind::Person(_, None) => "Person",
            VisionKind::Person(_, Some(p)) => p.label(),
            VisionKind::Scene(k) => k.label(),
        }
    }
}

/// The most people of one photo told apart ([`crate::classic_people`]).
pub const MAX_PEOPLE: usize = crate::classic_people::MAX_PEOPLE;

/// "person 2", "person 2 face skin": the description stored with one person's selection.
fn person_text(n: u8, part: Option<FacePart>) -> &'static str {
    static TEXTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let texts = TEXTS.get_or_init(|| {
        let mut v = Vec::new();
        for n in 1..=MAX_PEOPLE {
            v.push(format!("person {n}"));
            v.extend(FacePart::ALL.iter().map(|p| format!("person {n} {}", p.text())));
        }
        v
    });
    let per = 1 + FacePart::ALL.len();
    let slot = part.and_then(|p| FacePart::ALL.iter().position(|q| *q == p)).map_or(0, |i| i + 1);
    texts.get((usize::from(n).clamp(1, MAX_PEOPLE) - 1) * per + slot).map_or("people", String::as_str)
}

/// One person of a photo, for the People panel.
#[derive(Clone, Debug)]
pub struct PersonFound {
    /// Where they are: [`PEOPLE_SIDE`] x [`PEOPLE_SIDE`] coverage over the whole frame, top row first.
    pub cover: Vec<u8>,
    /// Their face in the frame (x, y, width, height in 0..1, top-left origin).
    pub face: [f32; 4],
    /// Their face, [`PEOPLE_THUMB`] pixels square, RGBA.
    pub thumb: Vec<u8>,
}

/// `face` (x, y, width, height in 0..1 of the frame) of `rgb` (`width × height`), averaged down to the People panel's
/// picture: [`PEOPLE_THUMB`] pixels square, RGBA.
fn thumb(rgb: &[u8], width: usize, height: usize, face: [f32; 4]) -> Vec<u8> {
    let (x0, y0) = (face[0] * width as f32, face[1] * height as f32);
    let (fw, fh) = ((face[2] * width as f32).max(1.0), (face[3] * height as f32).max(1.0));
    let mut thumb = Vec::with_capacity(PEOPLE_THUMB * PEOPLE_THUMB * 4);
    for ty in 0..PEOPLE_THUMB {
        for tx in 0..PEOPLE_THUMB {
            let (mut r, mut g, mut bl, mut k) = (0u32, 0u32, 0u32, 0u32);
            for (sy, sx) in [(0.25f32, 0.25f32), (0.25, 0.75), (0.75, 0.25), (0.75, 0.75)] {
                let px = ((x0 + (tx as f32 + sx) / PEOPLE_THUMB as f32 * fw) as usize).min(width - 1);
                let py = ((y0 + (ty as f32 + sy) / PEOPLE_THUMB as f32 * fh) as usize).min(height - 1);
                let q = (py * width + px) * 3;
                r += u32::from(rgb[q]);
                g += u32::from(rgb[q + 1]);
                bl += u32::from(rgb[q + 2]);
                k += 1;
            }
            thumb.extend([(r / k) as u8, (g / k) as u8, (bl / k) as u8, 255]);
        }
    }
    thumb
}

/// The grid the People panel's outlines are on.
pub const PEOPLE_SIDE: usize = 384;
/// The edge of a person's picture in the People panel.
pub const PEOPLE_THUMB: usize = 112;

/// The helper's path: `LIGHTCRAFT_VISION_HELPER`, else `lcc-vision` next to this binary.
pub fn helper() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("LIGHTCRAFT_VISION_HELPER").map(std::path::PathBuf::from) {
        return p.is_file().then_some(p);
    }
    let p = std::env::current_exe().ok()?.parent()?.join("lcc-vision");
    p.is_file().then_some(p)
}

/// Whether a warm-up ([`warm`]) is under way.
static WARMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Loads Vision's models ahead of the first selection, on a thread of its own: a helper started now, kept for the next
/// request ([`serve`]), works through a small picture of noise (nothing is selected, written or sent). Nothing happens
/// when a helper is kept already or a warm-up is under way. Called as the Masking panel opens (and as its photo
/// changes): the first Select Subject or Select People then doesn't wait for Vision's models to load (about half a
/// second for People).
pub fn warm() {
    if !cfg!(target_os = "macos") {
        return;
    }
    let Some(helper) = helper() else { return };
    if serve::warm_or_one_shot(&helper) || WARMING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    static RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let spawned = std::thread::Builder::new().name("lcc-vision-warm".into()).spawn(move || {
        const EDGE: usize = 64;
        let path = std::env::temp_dir().join(format!("lcc-vision-{}-warm-{n}.rgb", std::process::id()));
        let noise: Vec<u8> = (0..EDGE * EDGE * 3).map(|i| 64 + ((i as u32).wrapping_mul(2_654_435_761) >> 25) as u8).collect();
        if std::fs::write(&path, noise).is_ok() {
            serve::warm(&helper, path, EDGE);
        }
        WARMING.store(false, std::sync::atomic::Ordering::Release);
    });
    if spawned.is_err() {
        WARMING.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Whether AI selections of some kind are available here (Vision's helper, or the scene model).
pub fn available() -> bool {
    (cfg!(target_os = "macos") && helper().is_some()) || crate::classic_scene::scene_installed()
}

/// With the scene model installed, a plain Sky or Landscape shape (an adaptive preset's, an imported Lightroom
/// mask's) becomes a scene selection still to be computed. Returns whether anything changed.
pub fn upgrade_scene(masks: &mut [Mask]) -> bool {
    if !crate::classic_scene::scene_installed() {
        return false;
    }
    let mut changed = false;
    for c in masks.iter_mut().flat_map(|m| m.components.iter_mut()) {
        let kind = match &c.shape {
            MaskShape::Sky => Some(crate::classic_scene::SceneKind::Sky),
            MaskShape::Landscape { class } => crate::classic_scene::SceneKind::parse(class),
            _ => None,
        };
        if let Some(k) = kind {
            c.shape = MaskShape::Prompt { text: k.text().into(), seg: None, detail: vec![], edge: 0.0 };
            changed = true;
        }
    }
    changed
}

/// Whether `m` has a plain Sky or Landscape shape [`upgrade_scene`] would take over.
fn plain_scene(m: &Mask) -> bool {
    m.components.iter().any(|c| match &c.shape {
        MaskShape::Sky => true,
        MaskShape::Landscape { class } => crate::classic_scene::SceneKind::parse(class).is_some(),
        _ => false,
    })
}

/// How many photos of one paste / sync / preset get their Vision selections computed at once; the
/// rest are computed when the photo is opened or exported ([`Session::vision_settle`]).
pub const RETARGET_NOW: usize = 12;

fn vision_text(shape: &MaskShape) -> bool {
    matches!(shape, MaskShape::Prompt { text, .. } if VisionKind::parse(text).is_some())
}

/// Whether `m` holds a Vision selection (computed or not).
pub fn is_vision(m: &Mask) -> bool {
    m.components.iter().any(|c| vision_text(&c.shape))
}

/// Whether `m` holds a Vision selection that is still to be computed.
pub fn pending(m: &Mask) -> bool {
    m.components.iter().any(|c| matches!(&c.shape, MaskShape::Prompt { seg: None, detail, .. } if detail.is_empty() && vision_text(&c.shape)))
}

impl Session {
    /// `next` is about to replace `before` on photo `id` (a preset, a paste, a sync). A Vision
    /// selection belongs to the photo it was made on, so the masks that arrive with one are computed
    /// again for this photo, as Lightroom recomputes AI masks: at once with `now`, else left to
    /// [`Session::vision_settle`]. An arriving mask named like one the photo already has computed is
    /// not added a second time; an uncomputed older one gives way to it.
    pub fn vision_retarget(&mut self, id: PhotoId, before: &DevelopSettings, mut next: DevelopSettings, now: bool) -> DevelopSettings {
        if !available() {
            return next;
        }
        upgrade_scene(&mut next.masks);
        if !next.masks.iter().any(is_vision) {
            return next;
        }
        let arriving: Vec<bool> = next.masks.iter().map(|m| is_vision(m) && !before.masks.contains(m)).collect();
        if !arriving.iter().any(|a| *a) && !next.masks.iter().any(pending) {
            return next;
        }
        let mut keep = vec![true; next.masks.len()];
        for i in 0..next.masks.len() {
            if !arriving[i] {
                continue;
            }
            for j in 0..next.masks.len() {
                if arriving[j] || !keep[j] || !is_vision(&next.masks[j]) || next.masks[j].name != next.masks[i].name {
                    continue;
                }
                if pending(&next.masks[j]) {
                    keep[j] = false;
                } else {
                    keep[i] = false;
                }
            }
        }
        for (i, m) in next.masks.iter_mut().enumerate() {
            if arriving[i] && keep[i] {
                for c in &mut m.components {
                    if vision_text(&c.shape)
                        && let MaskShape::Prompt { seg, detail, .. } = &mut c.shape
                    {
                        *seg = None;
                        detail.clear();
                    }
                }
            }
        }
        let mut k = keep.into_iter();
        next.masks.retain(|_| k.next().unwrap_or(true));
        if now {
            self.vision_resolve(id, &mut next.masks);
        }
        next
    }

    /// Computes the Vision selections photo `id` still waits for (it got them from a large paste, sync
    /// or preset) and saves them as one step. Returns whether anything changed.
    pub fn vision_settle(&mut self, id: PhotoId) -> bool {
        if !available() {
            return false;
        }
        let scene = crate::classic_scene::scene_installed();
        let Some(d) = self.develop_of(id).filter(|d| d.masks.iter().any(|m| pending(m) || (scene && plain_scene(m)))) else { return false };
        let mut d = (*d).clone();
        upgrade_scene(&mut d.masks);
        self.vision_resolve(id, &mut d.masks);
        let Some(op) = self.develop_op(id, d, "Update AI Masks") else { return false };
        self.commit("Update AI Masks", op).is_ok()
    }
}

/// How long one Vision request may take before it is given up (a large photo on a busy machine takes a second or two).
const HELPER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(40);

/// The last helper failure, for the log (once per message).
pub(crate) fn note_failure(e: &str) {
    static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if *last != e {
        eprintln!("lightcraft classic: AI mask not computed, will be tried again: {e}");
        *last = e.to_string();
    }
}

/// One run of the helper over `rgb`: the coverage (`SIDE` x `SIDE`), `None` when Vision found nothing. The helper is
/// killed when it takes longer than [`HELPER_TIMEOUT`], so a stuck request can't hold the app.
#[cfg(test)]
fn run_helper(helper: &std::path::Path, mode: &str, rgb: &[u8], width: usize, height: usize, id: PhotoId, attempt: usize) -> Result<Option<Vec<u8>>, String> {
    run_helper_with(helper, mode, rgb, width, height, id, attempt, None, FINE_SIDE)
}

/// The depth map of `rgb` from the Core ML model at `model`: `SIDE × SIDE` bytes, 255 nearest.
pub(crate) fn run_depth(model: &std::path::Path, rgb: &[u8], width: usize, height: usize, id: PhotoId) -> Result<Vec<u8>, String> {
    let helper = helper().ok_or("the depth map needs the lcc-vision helper next to the app (macOS only)")?;
    let mut last = String::new();
    for attempt in 0..2 {
        match run_helper_with(&helper, "depth", rgb, width, height, id, attempt, Some(model), SIDE) {
            Ok(Some(c)) => return Ok(c),
            Ok(None) => last = "the depth model gave no map".into(),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Grid the helper answers on.
pub(crate) const HELPER_SIDE: usize = SIDE;

#[allow(clippy::too_many_arguments)]
fn run_helper_with(
    helper: &std::path::Path,
    mode: &str,
    rgb: &[u8],
    width: usize,
    height: usize,
    id: PhotoId,
    attempt: usize,
    depth_model: Option<&std::path::Path>,
    side: usize,
) -> Result<Option<Vec<u8>>, String> {
    static RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir();
    let tag = format!("lcc-vision-{}-{}-{n}-{attempt}", std::process::id(), id.0);
    let (src, dst) = (dir.join(format!("{tag}.rgb")), dir.join(format!("{tag}.gray")));
    let clean = || {
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&dst);
    };
    std::fs::write(&src, rgb).map_err(|e| format!("couldn't write the photo for Select Subject: {e}"))?;
    // ("people": a report of its own, read by `PeopleRaw::parse`; "body": four planes, `classic_body::BodyPlanes`)
    let answer = |found: Option<Vec<u8>>| {
        found
            .filter(|c| c.len() == side * side || (mode == "people" && c.starts_with(b"LCPP")) || (mode == "body" && c.len() == 4 * side * side))
            .map(Some)
            .ok_or_else(|| "lcc-vision wrote no selection".to_string())
    };
    // a warm helper, when it serves
    let (w, h, s) = (width.to_string(), height.to_string(), side.to_string());
    if let (Some(src_s), Some(dst_s)) = (src.to_str(), dst.to_str())
        && let Some(served) = serve::request(helper, [mode, src_s, &w, &h, dst_s, &s], depth_model, HELPER_TIMEOUT)
    {
        let found = std::fs::read(&dst).ok();
        clean();
        return match served? {
            2 => Ok(None),
            _ => answer(found),
        };
    }
    let mut command = std::process::Command::new(helper);
    if let Some(m) = depth_model {
        command.env("LCC_DEPTH_MODEL", m);
    }
    let child = command
        .arg(mode)
        .arg(&src)
        .arg(&w)
        .arg(&h)
        .arg(&dst)
        .arg(&s)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            clean();
            return Err(format!("couldn't run lcc-vision: {e}"));
        }
    };
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) if started.elapsed() > HELPER_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("Select Subject took too long and was stopped".to_string());
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(15)),
            Err(e) => break Err(format!("couldn't run lcc-vision: {e}")),
        }
    };
    let found = std::fs::read(&dst).ok();
    let said = child.stderr.take().map(|mut e| {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut e, &mut s);
        s.trim().to_string()
    });
    clean();
    let status = status?;
    match status.code() {
        Some(0) => {}
        Some(2) => return Ok(None),
        code => {
            let said = said.unwrap_or_default();
            return Err(if said.is_empty() { format!("lcc-vision stopped ({})", code.map_or("by a signal".to_string(), |c| format!("exit {c}"))) } else { said });
        }
    }
    answer(found)
}

impl Session {
    /// The Vision selection `kind` of photo `id`: `Ok(None)` when nothing was found.
    pub fn vision_seg(&mut self, id: PhotoId, kind: VisionKind) -> Result<Option<Selection>, String> {
        self.vision_job(id, kind)?()
    }

    /// [`Session::vision_seg`] in two halves: what needs the session (the render job of the photo) is taken now, the
    /// rest (the render, the helper or the scene model, the edge fit) is the returned work, which can run on another
    /// thread so a click never waits for the model.
    pub fn vision_job(&mut self, id: PhotoId, kind: VisionKind) -> Result<VisionWork, String> {
        if let VisionKind::Scene(k) = kind {
            let work = self.scene_job(id, vec![k])?;
            return Ok(Box::new(move || Ok(work()?.pop().flatten())));
        }
        let helper = helper().ok_or("Select Subject needs the lcc-vision helper next to the app (macOS only)")?;
        let (key, d) = self.segment_key(id).ok_or("no such photo")?;
        let job = self.preview_job(id, FINE_EDGE, FINE_EDGE, false, &d).ok_or("no such photo")?;
        Ok(Box::new(move || vision_work(job, helper, id, key, kind)))
    }
}

/// The part of a Vision selection that needs no session ([`Session::vision_job`]).
pub type VisionWork = Box<dyn FnOnce() -> Result<Option<Selection>, String> + Send>;

fn vision_work(job: crate::media::RenderJob, helper: std::path::PathBuf, id: PhotoId, key: u64, kind: VisionKind) -> Result<Option<Selection>, String> {
    let img = job.run().rendered.map_err(|e| format!("couldn't render the photo for Select Subject: {e}"))?.image;
    let rgb: Vec<u8> = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    if img.width == 0 || img.height == 0 || rgb.len() != img.width * img.height * 3 {
        return Err("couldn't render the photo for Select Subject".into());
    }
    Ok(vision_logits(&helper, id, key, kind, &rgb, img.width, img.height)?.map(|logits| Selection::from_fine(FINE_SIDE, &logits)))
}

/// The Vision selection `kind` of the rendered picture `rgb` (`width × height`, 8-bit sRGB) as `FINE_SIDE` square
/// logits: `None` when nothing was found.
fn vision_logits(helper: &std::path::Path, id: PhotoId, key: u64, kind: VisionKind, rgb: &[u8], width: usize, height: usize) -> Result<Option<Vec<f32>>, String> {
    // Body Skin and Clothes: the person's own coverage, split by the face skin's colour
    let body = matches!(kind, VisionKind::Part(p) | VisionKind::Person(_, Some(p)) if p.on_body());
    // the people, told apart ([`crate::classic_people`]): one person, a part of one, or everyone
    let people = match kind {
        VisionKind::People | VisionKind::Person(..) => people_split_of(key, helper, rgb, width, height, id)?,
        _ if body => people_split_of(key, helper, rgb, width, height, id)?,
        _ => None,
    };
    let cov: Vec<f32> = match (kind, &people) {
        (VisionKind::Person(..), None) => return Ok(None),
        (VisionKind::Person(n, _), Some(s)) if usize::from(n) > s.len() || n == 0 => return Ok(None),
        _ if body => {
            let Some(c) = body_coverage(helper, kind, people.as_deref(), rgb, width, height, id, crate::classic_body::Gate::SHADOW)? else { return Ok(None) };
            c
        }
        (VisionKind::Person(n, None), Some(s)) => s.coverage(usize::from(n) - 1, FINE_SIDE),
        (VisionKind::Person(n, Some(p)), Some(s)) => {
            // the part over every face, kept to this person's own
            let Some(part) = helper_coverage(helper, p.mode(), rgb, width, height, id)? else { return Ok(None) };
            person_part(&part, &s.coverage(usize::from(n) - 1, FINE_SIDE))
        }
        (VisionKind::People, Some(s)) if !s.is_empty() => s.union(FINE_SIDE),
        _ => {
            let mode = match kind {
                VisionKind::People | VisionKind::Person(_, None) => "person",
                VisionKind::Part(p) | VisionKind::Person(_, Some(p)) => p.mode(),
                VisionKind::Text => "text",
                VisionKind::Subject | VisionKind::Background | VisionKind::Scene(_) => "subject",
            };
            let Some(c) = helper_coverage(helper, mode, rgb, width, height, id)? else { return Ok(None) };
            c
        }
    };
    if !found_any(&cov, kind) {
        return Ok(None);
    }
    let sign = if kind == VisionKind::Background { -1.0 } else { 1.0 };
    let person = matches!(kind, VisionKind::People | VisionKind::Person(_, None));
    // what Vision's person segmentation surely holds, which the clean-up below never takes away
    #[cfg(feature = "sam")]
    let sure: Option<Vec<f32>> = match &people {
        Some(s) if person => Some(s.segmentation(FINE_SIDE)),
        _ if person => Some(cov.clone()),
        _ => None,
    };
    // Vision's matte fades over a wide band (about 1.5 % of the frame for a subject, whatever the picture's
    // size): the edge is fitted to the picture's own, which halves what spills past it. A person's is fitted more
    // gently (in shadow their matte is weak and the picture has little contrast to fit to: a hard fit cut away
    // shaded arms and dark clothes). The small drawn parts of a face are left as they are.
    #[cfg(feature = "sam")]
    let cov = match kind {
        VisionKind::Part(_) | VisionKind::Person(_, Some(_)) => cov,
        VisionKind::People | VisionKind::Person(_, None) => lightcraft_segment::segformer::fit_person_edges(rgb, width, height, &cov, FINE_SIDE, 1.25),
        _ => lightcraft_segment::segformer::fit_edges(rgb, width, height, &cov, FINE_SIDE, 2.5),
    };
    // (Body Skin and Clothes are a person's too: a shaded arm or dark clothes at a quarter to a half are kept)
    let mut logits: Vec<f32> = cov.iter().map(|&v| sure_logit(v, person || body)).collect();
    // Vision's matte now and then has stray specks around the subject and pinholes in it: the selection is
    // made one solid shape (the small parts of a face are left as they are)
    #[cfg(feature = "sam")]
    match kind {
        VisionKind::Subject | VisionKind::Background => lightcraft_segment::mask::despeckle(&mut logits, FINE_SIDE, &[], 12),
        VisionKind::People | VisionKind::Person(_, None) => lightcraft_segment::mask::despeckle_with(&mut logits, FINE_SIDE, &[], 60, sure.as_deref()),
        VisionKind::Part(_) | VisionKind::Person(_, Some(_)) | VisionKind::Scene(_) | VisionKind::Text => {}
    }
    logits.iter_mut().for_each(|v| *v *= sign);
    Ok(Some(logits))
}

/// A selection's coverage as a stored logit, made twice as sure (0.9 becomes 0.99, 0.1 becomes 0.01). For a person
/// (`person`) the weak part, a quarter to a half (a shaded arm, dark clothes Vision is unsure of), is kept as it is
/// instead of being halved; under a tenth is still made surely out, so the background gets no faint wash.
fn sure_logit(v: f32, person: bool) -> f32 {
    let a = v.clamp(0.002, 0.998);
    let gain = if person && a < 0.5 {
        let t = ((a - 0.1) / 0.15).clamp(0.0, 1.0);
        2.0 - t * t * (3.0 - 2.0 * t)
    } else {
        2.0
    };
    (a / (1.0 - a)).ln() * gain
}

/// Whether a coverage grid of `kind` selects anything. People and their parts: somewhere at a quarter and up (a weak
/// selection, a face in deep shadow, is still the selection: an adaptive preset's mask is kept with it instead of being
/// dropped). Subject, Background and Text keep the half they always had: a subject Vision is unsure of everywhere is
/// no subject (its Background would otherwise be nearly the whole frame).
fn found_any(cov: &[f32], kind: VisionKind) -> bool {
    let floor = match kind {
        VisionKind::People | VisionKind::Person(..) | VisionKind::Part(_) => 0.25,
        VisionKind::Subject | VisionKind::Background | VisionKind::Text | VisionKind::Scene(_) => 0.5,
    };
    cov.iter().any(|v| *v >= floor)
}

/// One helper run for a coverage grid (`FINE_SIDE` square) as 0..1: `None` when Vision found nothing. Vision now and
/// then fails a first request (its model is still loading, the machine is busy): a failed run is tried once more
/// before the error is the answer. "Nothing found" is an answer, not a failure.
pub(crate) fn helper_coverage(helper: &std::path::Path, mode: &str, rgb: &[u8], width: usize, height: usize, id: PhotoId) -> Result<Option<Vec<f32>>, String> {
    let mut last = String::new();
    for attempt in 0..2 {
        match run_helper_with(helper, mode, rgb, width, height, id, attempt, None, FINE_SIDE) {
            Ok(Some(c)) => return Ok(Some(c.iter().map(|&v| f32::from(v) / 255.0).collect())),
            Ok(None) => return Ok(None),
            Err(e) => last = e,
        }
    }
    Err(if last.is_empty() { "Select Subject failed".into() } else { last })
}

/// Body Skin or Clothes (`kind`, of everyone or of one person) as a coverage grid (`FINE_SIDE` square), with the skin
/// test `gate`: `None` when Vision finds neither a face nor a person. The person is their own coverage from the split
/// (`people`; Vision's person segmentation without one), its edge fitted to the picture as Select People's is, so
/// Clothes ends where the person does.
#[allow(clippy::too_many_arguments)]
fn body_coverage(
    helper: &std::path::Path,
    kind: VisionKind,
    people: Option<&crate::classic_people::PeopleSplit>,
    rgb: &[u8],
    width: usize,
    height: usize,
    id: PhotoId,
    gate: crate::classic_body::Gate,
) -> Result<Option<Vec<f32>>, String> {
    use crate::classic_body::{BodyPlanes, SkinTone, grid_rgb, split_body, tone_for};
    let part = match kind {
        VisionKind::Part(p) | VisionKind::Person(_, Some(p)) if p.on_body() => p,
        _ => return Ok(None),
    };
    let mut last = String::new();
    let mut answer = None;
    for attempt in 0..2 {
        match run_helper_with(helper, "body", rgb, width, height, id, attempt, None, FINE_SIDE) {
            Ok(Some(b)) => {
                answer = Some(b);
                break;
            }
            Ok(None) => return Ok(None),
            Err(e) => last = e,
        }
    }
    let Some(answer) = answer else { return Err(if last.is_empty() { "Select People failed".into() } else { last }) };
    let planes = BodyPlanes::parse(&answer, FINE_SIDE).ok_or("lcc-vision's body planes are cut short: rebuild lcc-vision")?;
    let grid = grid_rgb(rgb, width, height, FINE_SIDE);
    #[cfg(feature = "sam")]
    let fit = |c: Vec<f32>| lightcraft_segment::segformer::fit_person_edges(rgb, width, height, &c, FINE_SIDE, 1.25);
    #[cfg(not(feature = "sam"))]
    let fit = |c: Vec<f32>| c;
    let everyone = crate::classic_body::everyone_tone(&grid, &planes);
    let people = people.filter(|s| !s.is_empty());
    let (skin, clothes) = match (kind, people) {
        (VisionKind::Person(n, _), Some(s)) if usize::from(n) <= s.len() && n > 0 => {
            let own = fit(s.coverage(usize::from(n) - 1, FINE_SIDE));
            let tone = tone_for(&grid, &planes, &own, everyone);
            split_body(&grid, &planes, &own, &|_| tone, gate)
        }
        (VisionKind::Person(..), _) => return Ok(None),
        (_, Some(s)) => {
            // everyone: each cell takes the skin tone of the person most there
            let n = FINE_SIDE * FINE_SIDE;
            let (mut most, mut owner) = (vec![0.0f32; n], vec![0u8; n]);
            let mut tones: Vec<SkinTone> = Vec::with_capacity(s.len());
            for i in 0..s.len() {
                let c = s.coverage(i, FINE_SIDE);
                tones.push(tone_for(&grid, &planes, &c, everyone));
                for (k, v) in c.iter().enumerate() {
                    if *v > most[k] {
                        (most[k], owner[k]) = (*v, i as u8);
                    }
                }
            }
            drop(most);
            let all = fit(s.union(FINE_SIDE));
            split_body(&grid, &planes, &all, &|k| tones[usize::from(owner[k])], gate)
        }
        (_, None) => {
            let person = fit(planes.person.clone());
            let tone = tone_for(&grid, &planes, &person, everyone);
            split_body(&grid, &planes, &person, &|_| tone, gate)
        }
    };
    Ok(Some(if part == FacePart::BodySkin { skin } else { clothes }))
}

/// A face part of one person: the part over every face, where that person is (at half their coverage and up, all
/// of it; the helper's own rule before people were told apart).
fn person_part(part: &[f32], person: &[f32]) -> Vec<f32> {
    part.iter().zip(person).map(|(p, o)| p * (2.0 * o).min(1.0)).collect()
}

/// The grid the people report's whole-frame planes are on.
const PEOPLE_REPORT_SIDE: usize = 512;

/// The last split, by the photo's model key ([`Session::segment_key`]): opening the picker, then making "Person 2 -
/// Face Skin" and "Person 2 - Entire Person", asks Vision once.
static PEOPLE: std::sync::Mutex<Option<(u64, std::sync::Arc<crate::classic_people::PeopleSplit>)>> = std::sync::Mutex::new(None);
/// Held while the people of a photo are found, so selections asked for at once wait for one run.
static FINDING: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// People pickers still finding their people ([`Session::vision_people_job`]).
static PICKERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Whether a People picker is still finding its people.
pub fn people_busy() -> bool {
    PICKERS.load(std::sync::atomic::Ordering::Relaxed) > 0
}

/// The people of the photo `rgb` (`width × height`, model key `key`) told apart: from the cache, else from the helper's
/// `people` report. `None` when Vision finds no one.
fn people_split_of(
    key: u64,
    helper: &std::path::Path,
    rgb: &[u8],
    width: usize,
    height: usize,
    id: PhotoId,
) -> Result<Option<std::sync::Arc<crate::classic_people::PeopleSplit>>, String> {
    let cached = || PEOPLE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().filter(|(k, _)| *k == key).map(|(_, s)| s.clone());
    if let Some(s) = cached() {
        return Ok(Some(s));
    }
    let _one = FINDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(s) = cached() {
        return Ok(Some(s));
    }
    let mut last = String::new();
    let mut report = None;
    for attempt in 0..2 {
        match run_helper_with(helper, "people", rgb, width, height, id, attempt, None, PEOPLE_REPORT_SIDE) {
            Ok(Some(b)) => {
                report = Some(b);
                break;
            }
            Ok(None) => return Ok(None),
            Err(e) => last = e,
        }
    }
    let Some(report) = report else { return Err(if last.is_empty() { "Select People failed".into() } else { last }) };
    let raw = crate::classic_people::PeopleRaw::parse(&report)?;
    let split = std::sync::Arc::new(crate::classic_people::split(&raw, rgb, width, height));
    *PEOPLE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((key, split.clone()));
    Ok(Some(split))
}

/// The People picker's work, off the session: render, find the people, their pictures ([`Session::vision_people_job`]).
pub type PeopleWork = Box<dyn FnOnce() -> Result<Vec<PersonFound>, String> + Send>;

/// Counts a picker at work from when its job is made until the job is done or dropped.
struct Picking;

impl Picking {
    fn start() -> Picking {
        PICKERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Picking
    }
}

impl Drop for Picking {
    fn drop(&mut self) {
        PICKERS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Session {
    /// The people of photo `id` one by one, from left to right, for the People panel: where each is and their face.
    /// Empty when Vision finds no one.
    pub fn vision_people(&mut self, id: PhotoId) -> Result<Vec<PersonFound>, String> {
        self.vision_people_job(id)?()
    }

    /// [`Session::vision_people`] in two halves: the render job is taken now, the rest (the render, the helper, the
    /// split) is the returned work, which can run on another thread so the panel doesn't wait for Vision.
    /// [`people_busy`] holds from now until the work is done (or dropped).
    pub fn vision_people_job(&mut self, id: PhotoId) -> Result<PeopleWork, String> {
        let helper = helper().ok_or("Select People needs the lcc-vision helper next to the app (macOS only)")?;
        let (key, d) = self.segment_key(id).ok_or("no such photo")?;
        let job = self.preview_job(id, FINE_EDGE, FINE_EDGE, false, &d).ok_or("no such photo")?;
        let picking = Picking::start();
        Ok(Box::new(move || {
            let _picking = picking;
            let img = job.run().rendered.map_err(|e| format!("couldn't render the photo for Select People: {e}"))?.image;
            let rgb: Vec<u8> = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
            if img.width == 0 || img.height == 0 || rgb.len() != img.width * img.height * 3 {
                return Err("couldn't render the photo for Select People".into());
            }
            let Some(split) = people_split_of(key, &helper, &rgb, img.width, img.height, id)? else { return Ok(Vec::new()) };
            Ok((0..split.len())
                .map(|i| {
                    let cover = split.coverage(i, PEOPLE_SIDE).iter().map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8).collect();
                    let face = split.people[i].face;
                    PersonFound { cover, face, thumb: thumb(&rgb, img.width, img.height, face) }
                })
                .collect())
        }))
    }

    /// The mask shape of a Vision selection of photo `id`.
    pub fn vision_shape(&mut self, id: PhotoId, kind: VisionKind) -> Result<Option<MaskShape>, String> {
        Ok(self.vision_seg(id, kind)?.map(|s| MaskShape::Prompt { text: kind.text().into(), seg: Some(s.seg), detail: s.detail, edge: 0.0 }))
    }

    /// Fills in the masks of `masks` that describe a Vision selection without having one (an adaptive
    /// preset's "subject" / "people" / "background" masks), for photo `id`. Masks Vision finds
    /// nothing for are dropped. Returns how many were filled in.
    pub fn vision_resolve(&mut self, id: PhotoId, masks: &mut Vec<Mask>) -> usize {
        if !available() {
            return 0;
        }
        let mut cache: Vec<(VisionKind, Result<Option<Selection>, String>)> = Vec::new();
        let mut filled = 0;
        let mut drop = Vec::new();
        for (mi, m) in masks.iter_mut().enumerate() {
            for c in &mut m.components {
                let MaskShape::Prompt { text, seg, detail, .. } = &mut c.shape else { continue };
                if seg.is_some() {
                    continue;
                }
                let Some(kind) = VisionKind::parse(text).filter(|k| k.ready()) else { continue };
                let found = match cache.iter().find(|(k, _)| *k == kind) {
                    Some((_, s)) => s.clone(),
                    None => {
                        let s = self.vision_seg(id, kind);
                        cache.push((kind, s.clone()));
                        s
                    }
                };
                match found {
                    Ok(Some(s)) => {
                        *seg = Some(s.seg);
                        *detail = s.detail;
                        filled += 1;
                    }
                    // Vision looked and found none: the mask has nothing to select on this photo
                    Ok(None) => {
                        if !drop.contains(&mi) {
                            drop.push(mi);
                        }
                    }
                    // the helper failed: the mask stays, still to be computed, and is tried again when the photo
                    // is next opened or exported (never thrown away for a failure)
                    Err(e) => crate::classic_vision::note_failure(&e),
                }
            }
        }
        for mi in drop.into_iter().rev() {
            if mi < masks.len() {
                masks.remove(mi);
            }
        }
        filled
    }
}

/// The photo whose depth map failed last, and when.
static DEPTH_FAILED: std::sync::Mutex<Option<(PhotoId, std::time::Instant)>> = std::sync::Mutex::new(None);

impl Session {
    /// Gives photo `id` its depth map when its Lens Blur renders and has none yet (the depth model installed), with
    /// its subject's range in it. In background mode it is made on its own thread and stored by
    /// [`Session::segment_poll`]; otherwise here. Saved as one step. Returns whether anything changed.
    pub fn depth_settle(&mut self, id: PhotoId) -> bool {
        let wants = self.develop_of(id).is_some_and(|d| d.lens_blur.depth.is_none() && lightcraft_pipeline::lens_blur::renders(&d, usize::MAX));
        if !wants || !crate::classic_scene::depth_installed() {
            return false;
        }
        if self.segmenter.depth.as_ref().is_some_and(|(p, _)| *p == id) {
            return false;
        }
        // a map that just failed isn't tried again on every edit
        if DEPTH_FAILED.lock().ok().and_then(|f| *f).is_some_and(|(p, at)| p == id && at.elapsed() < std::time::Duration::from_secs(30)) {
            return false;
        }
        let work = match self.depth_job(id) {
            Ok(w) => w,
            Err(e) => {
                note_failure(&e);
                return false;
            }
        };
        if self.segmenter.background {
            let (tx, rx) = std::sync::mpsc::channel();
            let spawned = std::thread::Builder::new().name("lcc-depth".into()).spawn(move || {
                let _ = tx.send(work());
            });
            if spawned.is_ok() {
                self.segmenter.depth = Some((id, rx));
            }
            return false;
        }
        self.depth_store(id, work())
    }

    /// Store a depth map made on its own thread ([`Session::depth_settle`]) once it is ready. Returns whether
    /// anything changed.
    pub(crate) fn depth_poll(&mut self) -> bool {
        let Some((id, rx)) = self.segmenter.depth.take() else { return false };
        match rx.try_recv() {
            Ok(found) => self.depth_store(id, found),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.segmenter.depth = Some((id, rx));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        }
    }

    fn depth_store(&mut self, id: PhotoId, found: Result<crate::classic_scene::DepthFound, String>) -> bool {
        let found = match found {
            Ok(f) => f,
            Err(e) => {
                note_failure(&e);
                if let Ok(mut f) = DEPTH_FAILED.lock() {
                    *f = Some((id, std::time::Instant::now()));
                }
                return false;
            }
        };
        // (Lens Blur switched off, or a map stored meanwhile: nothing to do)
        let Some(d) = self.develop_of(id).filter(|d| d.lens_blur.depth.is_none() && lightcraft_pipeline::lens_blur::renders(d, usize::MAX)) else { return false };
        let mut d = (*d).clone();
        d.lens_blur.depth = Some(found.depth);
        d.lens_blur.subject_range = found.subject_range;
        let Some(op) = self.develop_op(id, d, "Lens Blur Depth") else { return false };
        self.commit("Lens Blur Depth", op).is_ok()
    }
}

impl Session {
    /// Register the settings each imported Look profile carries inside its file with the renderer
    /// ([`lightcraft_develop::look`]), whenever the preset or profile list changed. Returns whether it did.
    pub fn sync_look_params(&mut self) -> bool {
        static SEEN: std::sync::Mutex<(u64, usize)> = std::sync::Mutex::new((0, usize::MAX));
        let now = (self.presets.generation(), self.lut_profiles.len());
        {
            let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if *seen == now {
                return false;
            }
            *seen = now;
        }
        let mut looks = std::collections::HashMap::new();
        for p in self.presets.iter().filter(|p| p.is_look_profile()) {
            let mut settings = p.settings.clone();
            // the profile the look names, as `preset.apply` resolves it
            crate::profile_refs::apply(&mut settings, &self.lut_profiles);
            if let Some(id) = settings["profile"]["id"].as_str() {
                looks.insert(id.to_string(), p.look_params());
            }
        }
        lightcraft_develop::look::set_all(looks);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_develop::{MaskComponent, MaskOp};

    fn mask(name: &str, shape: MaskShape) -> Mask {
        Mask { id: 1, name: name.into(), components: vec![MaskComponent { name: None, op: MaskOp::Add, invert: false, shape }], ..Default::default() }
    }

    /// A stand-in for an `lcc-vision` that doesn't serve (it says `serve` is an unknown mode, as one built before
    /// `serve` does): run once per request.
    #[cfg(unix)]
    fn script(name: &str, body: &str) -> std::path::PathBuf {
        script_raw(name, &format!("[ \"$1\" = serve ] && {{ echo 'lcc-vision: unknown mode serve' >&2; exit 64; }}\n{body}"))
    }

    #[cfg(unix)]
    fn script_raw(name: &str, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = std::env::temp_dir().join(format!("lcc-vision-test-{}-{name}.sh", std::process::id()));
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn the_helper_s_answers_are_told_apart() {
        let rgb = vec![0u8; 4 * 4 * 3];
        // nothing found is an answer
        let none = script("none", "exit 2");
        assert_eq!(run_helper(&none, "subject", &rgb, 4, 4, PhotoId(1), 0), Ok(None));
        // a failure carries what the helper said
        let bad = script("bad", "echo 'vision is busy' >&2; exit 70");
        assert_eq!(run_helper(&bad, "subject", &rgb, 4, 4, PhotoId(1), 0), Err("vision is busy".to_string()));
        // a helper that ends well without a selection is a failure, not an empty mask
        let empty = script("empty", "exit 0");
        assert!(run_helper(&empty, "subject", &rgb, 4, 4, PhotoId(1), 0).is_err());
        // a selection of the right size comes back whole
        let good = script("good", &format!("head -c {} /dev/zero > \"$5\"", FINE_SIDE * FINE_SIDE));
        assert_eq!(run_helper(&good, "subject", &rgb, 4, 4, PhotoId(1), 0).map(|c| c.map(|c| c.len())), Ok(Some(FINE_SIDE * FINE_SIDE)));
        for p in [none, bad, empty, good] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_people_report_comes_back_whole() {
        let rgb = vec![0u8; 4 * 4 * 3];
        let report = crate::classic_people::PeopleRaw { side: 2, seg: vec![0; 4], ..Default::default() }.to_bytes();
        let path = std::env::temp_dir().join(format!("lcc-vision-test-{}-people.bin", std::process::id()));
        std::fs::write(&path, &report).unwrap();
        let people = script("people", &format!("cp '{}' \"$5\"", path.display()));
        let got = run_helper_with(&people, "people", &rgb, 4, 4, PhotoId(1), 0, None, PEOPLE_REPORT_SIDE).unwrap().unwrap();
        assert_eq!(crate::classic_people::PeopleRaw::parse(&got).map(|r| r.side), Ok(2));
        // the same bytes are no selection for any other mode
        assert!(run_helper(&people, "subject", &rgb, 4, 4, PhotoId(1), 0).is_err());
        for p in [people, path] {
            let _ = std::fs::remove_file(p);
        }
    }

    /// A stand-in for `lcc-vision serve`: each request's mode says what it does; every answer's process id goes to
    /// `pids` (one line each).
    #[cfg(unix)]
    fn server(name: &str, pids: &std::path::Path) -> std::path::PathBuf {
        script_raw(
            name,
            &format!(
                r#"echo "lcc-vision serve 1"
tab="$(printf '\t')"
while IFS="$tab" read -r mode src w h dst side depth; do
  echo $$ >> '{pids}'
  case "$mode" in
    subject) head -c {n} /dev/zero > "$dst"; echo 0 ;;
    depth) [ "$depth" = /models/depth.mlpackage ] && head -c {n} /dev/zero > "$dst" && echo 0 || {{ printf '70\tno model\n'; exit 70; }} ;;
    none|warm) echo 2 ;;
    busy) printf '70\tvision is busy\n'; exit 70 ;;
    crash) echo 'it broke' >&2; exit 3 ;;
    stall) sleep 30 ;;
  esac
done"#,
                pids = pids.display(),
                n = FINE_SIDE * FINE_SIDE
            ),
        )
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_that_serves_answers_one_request_after_another() {
        let rgb = vec![0u8; 4 * 4 * 3];
        let pids = std::env::temp_dir().join(format!("lcc-vision-test-{}-serve.pids", std::process::id()));
        let _ = std::fs::remove_file(&pids);
        let helper = server("serve", &pids);
        let served = || std::fs::read_to_string(&pids).unwrap_or_default().lines().map(str::to_string).collect::<Vec<_>>();
        let size = |r: Result<Option<Vec<u8>>, String>| r.map(|c| c.map(|c| c.len()));
        // one process answers them all, kept between them
        assert_eq!(size(run_helper(&helper, "subject", &rgb, 4, 4, PhotoId(1), 0)), Ok(Some(FINE_SIDE * FINE_SIDE)));
        assert_eq!(serve::kept(&helper), 1);
        assert_eq!(run_helper(&helper, "none", &rgb, 4, 4, PhotoId(1), 0), Ok(None));
        let depth = std::path::Path::new("/models/depth.mlpackage");
        assert_eq!(size(run_helper_with(&helper, "depth", &rgb, 4, 4, PhotoId(1), 0, Some(depth), FINE_SIDE)), Ok(Some(FINE_SIDE * FINE_SIDE)));
        let first = served();
        assert_eq!(first.len(), 3);
        assert!(first.iter().all(|p| *p == first[0]), "{first:?}");
        // a failure says why and ends that helper; the next request starts another
        assert_eq!(run_helper(&helper, "busy", &rgb, 4, 4, PhotoId(1), 0), Err("vision is busy".to_string()));
        assert_eq!(serve::kept(&helper), 0);
        assert_eq!(size(run_helper(&helper, "subject", &rgb, 4, 4, PhotoId(1), 0)), Ok(Some(FINE_SIDE * FINE_SIDE)));
        let second = served();
        assert_ne!(second[4], first[0]);
        // so does a crash (what it wrote on stderr), and a request that takes too long
        assert_eq!(run_helper(&helper, "crash", &rgb, 4, 4, PhotoId(1), 0), Err("it broke".to_string()));
        let dst = std::env::temp_dir().join(format!("lcc-vision-test-{}-stall.gray", std::process::id()));
        let started = std::time::Instant::now();
        let stalled = serve::request(&helper, ["stall", "/none", "4", "4", dst.to_str().unwrap(), "4"], None, std::time::Duration::from_millis(300));
        assert!(matches!(stalled, Some(Err(_))), "{stalled:?}");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert_eq!(serve::kept(&helper), 0);
        // and a model warm-up waits in the kept helper for the request after it
        let picture = std::env::temp_dir().join(format!("lcc-vision-test-{}-warm.rgb", std::process::id()));
        std::fs::write(&picture, [0u8; 12]).unwrap();
        serve::warm(&helper, picture.clone(), 2);
        assert_eq!(serve::kept(&helper), 1);
        assert!(serve::warm_or_one_shot(&helper));
        assert_eq!(size(run_helper(&helper, "subject", &rgb, 4, 4, PhotoId(1), 0)), Ok(Some(FINE_SIDE * FINE_SIDE)));
        assert!(!picture.exists());
        let last = served();
        assert_eq!(last[last.len() - 1], last[last.len() - 2]);
        for p in [helper, pids] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_that_does_not_serve_runs_once_per_request() {
        let rgb = vec![0u8; 4 * 4 * 3];
        let old = script("old", &format!("head -c {} /dev/zero > \"$5\"", FINE_SIDE * FINE_SIDE));
        for _ in 0..2 {
            assert_eq!(run_helper(&old, "subject", &rgb, 4, 4, PhotoId(1), 0).map(|c| c.map(|c| c.len())), Ok(Some(FINE_SIDE * FINE_SIDE)));
        }
        assert_eq!(serve::kept(&old), 0);
        assert!(serve::warm_or_one_shot(&old));
        let _ = std::fs::remove_file(old);
    }

    /// A measuring tool, not a check: for every `<name>_<w>x<h>.rgb` in `$LCC_MEASURE_IN` (rendered pictures, 8-bit
    /// sRGB) the helper at `$LIGHTCRAFT_VISION_HELPER` and this build's post-processing make People, Face Skin, Hair
    /// and Person 1 to 4 (those found); each is written to `$LCC_MEASURE_OUT/<name>.<kind>.gray` (`FINE_SIDE` square, 255 = selected; a
    /// kind Vision found nothing for is all zeros) with the coverage before the post-processing beside it
    /// (`<name>.<kind>.raw.gray`). Run with `--features sam -- --ignored measure_vision_masks`.
    #[test]
    #[ignore = "needs the Vision helper and pictures named by $LCC_MEASURE_IN"]
    fn measure_vision_masks() {
        let (Some(input), Some(out)) = (std::env::var_os("LCC_MEASURE_IN"), std::env::var_os("LCC_MEASURE_OUT")) else { return };
        let helper = helper().expect("set LIGHTCRAFT_VISION_HELPER");
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let mut files: Vec<_> = std::fs::read_dir(input).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "rgb")).collect();
        files.sort();
        let bytes = |v: &[f32]| -> Vec<u8> { v.iter().map(|a| (a.clamp(0.0, 1.0) * 255.0).round() as u8).collect() };
        for (k, path) in files.iter().enumerate() {
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            let (name, dims) = stem.rsplit_once('_').unwrap();
            let (w, h) = dims.split_once('x').map(|(w, h)| (w.parse::<usize>().unwrap(), h.parse::<usize>().unwrap())).unwrap();
            let rgb = std::fs::read(path).unwrap();
            let id = PhotoId(9000 + k as u64);
            let key = 0x5eed_0000 + k as u64;
            let found = people_split_of(key, &helper, &rgb, w, h, id).unwrap().map_or(0, |s| s.len()).min(4);
            let persons = [VisionKind::Person(1, None), VisionKind::Person(2, None), VisionKind::Person(3, None), VisionKind::Person(4, None)];
            let tags = ["person1", "person2", "person3", "person4"];
            let kinds = [
                ("people", VisionKind::People),
                ("faceskin", VisionKind::Part(FacePart::FaceSkin)),
                ("hair", VisionKind::Part(FacePart::Hair)),
                ("bodyskin", VisionKind::Part(FacePart::BodySkin)),
                ("clothes", VisionKind::Part(FacePart::Clothes)),
            ]
            .into_iter()
                .chain(tags.into_iter().zip(persons).take(found));
            for (tag, kind) in kinds {
                let raw = match kind {
                    VisionKind::People => people_split_of(key, &helper, &rgb, w, h, id).unwrap().filter(|s| !s.is_empty()).map(|s| s.union(FINE_SIDE)),
                    VisionKind::Person(n, None) => {
                        people_split_of(key, &helper, &rgb, w, h, id).unwrap().filter(|s| s.len() >= usize::from(n)).map(|s| s.coverage(usize::from(n) - 1, FINE_SIDE))
                    }
                    // (Body Skin and Clothes: "raw" is the lit-skin test, `Gate::STRICT`, made as sure as the final one)
                    VisionKind::Part(p) if p.on_body() => {
                        let split = people_split_of(key, &helper, &rgb, w, h, id).unwrap();
                        body_coverage(&helper, kind, split.as_deref(), &rgb, w, h, id, crate::classic_body::Gate::STRICT)
                            .unwrap()
                            .map(|c| c.iter().map(|&v| 1.0 / (1.0 + (-sure_logit(v, true)).exp())).collect())
                    }
                    VisionKind::Part(p) => helper_coverage(&helper, p.mode(), &rgb, w, h, id).unwrap(),
                    _ => None,
                };
                let fin = vision_logits(&helper, id, key, kind, &rgb, w, h).unwrap().map(|l| l.iter().map(|v| 1.0 / (1.0 + (-v).exp())).collect::<Vec<f32>>());
                let zeros = vec![0.0f32; FINE_SIDE * FINE_SIDE];
                std::fs::write(out.join(format!("{name}.{tag}.raw.gray")), bytes(raw.as_deref().unwrap_or(&zeros))).unwrap();
                std::fs::write(out.join(format!("{name}.{tag}.gray")), bytes(fin.as_deref().unwrap_or(&zeros))).unwrap();
                eprintln!("{name} {tag}: raw {} final {}", raw.is_some(), fin.is_some());
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_weak_selection_is_kept_so_the_adaptive_mask_is_not_dropped() {
        // Vision finds the face but in deep shadow its skin comes out at under half everywhere (0.31): that is still
        // the selection, so `vision_resolve` fills the adaptive preset's Smooth Skin mask instead of deleting it
        let rgb = vec![0u8; 4 * 4 * 3];
        let weak = script("weak", &format!("head -c {} /dev/zero | tr '\\0' '\\120' > \"$5\"", FINE_SIDE * FINE_SIDE));
        let got = vision_logits(&weak, PhotoId(1), 1, VisionKind::Part(FacePart::FaceSkin), &rgb, 4, 4).unwrap();
        let logits = got.expect("a weak selection is a selection");
        let a = 1.0 / (1.0 + (-logits[0]).exp());
        assert!(a > 0.1 && a < 0.31, "{a}");
        // a subject Vision is that unsure of is still no subject (and no near-whole-frame Background)
        for kind in [VisionKind::Subject, VisionKind::Background, VisionKind::Text] {
            assert_eq!(vision_logits(&weak, PhotoId(1), 1, kind, &rgb, 4, 4), Ok(None), "{kind:?}");
        }
        // only nothing at all is nothing
        let faint = script("faint", &format!("head -c {} /dev/zero | tr '\\0' '\\040' > \"$5\"", FINE_SIDE * FINE_SIDE));
        assert_eq!(vision_logits(&faint, PhotoId(1), 1, VisionKind::Part(FacePart::FaceSkin), &rgb, 4, 4), Ok(None));
        for p in [weak, faint] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[cfg(unix)]
    #[test]
    fn body_skin_and_clothes_split_the_person_from_one_helper_run() {
        // a picture 4 x 4: the top row a face, below it skin on the left (an arm) and a blue shirt on the right; the
        // whole picture is the person. The fake helper finds no people to tell apart, and gives the body planes.
        let (skin, shirt) = ([205u8, 150, 120], [40u8, 60, 150]);
        let rgb: Vec<u8> = (0..16).flat_map(|i| if i < 4 || i % 4 < 2 { skin } else { shirt }).collect();
        let n = FINE_SIDE * FINE_SIDE;
        let face: Vec<u8> = (0..n).map(|i| if i / FINE_SIDE < FINE_SIDE / 4 { 255 } else { 0 }).collect();
        let planes: Vec<u8> = face.iter().chain(&face).copied().chain(std::iter::repeat_n(0, n)).chain(std::iter::repeat_n(255, n)).collect();
        let file = std::env::temp_dir().join(format!("lcc-vision-test-{}-planes", std::process::id()));
        std::fs::write(&file, planes).unwrap();
        let helper = script("body", &format!("[ \"$1\" = body ] || exit 2\ncp \"{}\" \"$5\"", file.display()));
        let at = |l: &[f32], x: usize, y: usize| 1.0 / (1.0 + (-l[y * FINE_SIDE + x]).exp());
        let (arm, cloth, face) = ((FINE_SIDE / 4, FINE_SIDE * 3 / 4), (FINE_SIDE * 3 / 4, FINE_SIDE * 3 / 4), (FINE_SIDE / 2, FINE_SIDE / 8));
        let body = vision_logits(&helper, PhotoId(1), 0xb0d1, VisionKind::Part(FacePart::BodySkin), &rgb, 4, 4).unwrap().expect("body skin");
        let clothes = vision_logits(&helper, PhotoId(1), 0xb0d1, VisionKind::Part(FacePart::Clothes), &rgb, 4, 4).unwrap().expect("clothes");
        assert!(at(&body, arm.0, arm.1) > 0.9 && at(&body, cloth.0, cloth.1) < 0.1, "{} {}", at(&body, arm.0, arm.1), at(&body, cloth.0, cloth.1));
        assert!(at(&clothes, cloth.0, cloth.1) > 0.9 && at(&clothes, arm.0, arm.1) < 0.1, "{} {}", at(&clothes, cloth.0, cloth.1), at(&clothes, arm.0, arm.1));
        // the face is neither
        assert!(at(&body, face.0, face.1) < 0.1 && at(&clothes, face.0, face.1) < 0.1);
        // one person's part needs the people told apart: none here
        assert_eq!(vision_logits(&helper, PhotoId(1), 0xb0d1, VisionKind::Person(1, Some(FacePart::Clothes)), &rgb, 4, 4), Ok(None));
        for p in [helper, file] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn body_skin_and_clothes_are_named_as_lightroom_names_them() {
        assert_eq!(VisionKind::parse("body skin"), Some(VisionKind::Part(FacePart::BodySkin)));
        assert_eq!(VisionKind::parse("Clothes"), Some(VisionKind::Part(FacePart::Clothes)));
        assert_eq!(VisionKind::parse("person 3 body skin"), Some(VisionKind::Person(3, Some(FacePart::BodySkin))));
        assert_eq!(VisionKind::parse("person 16 clothes"), Some(VisionKind::Person(16, Some(FacePart::Clothes))));
        assert_eq!(VisionKind::Person(16, Some(FacePart::Clothes)).text(), "person 16 clothes");
        assert_eq!(VisionKind::Person(2, Some(FacePart::BodySkin)).text(), "person 2 body skin");
        // (the parts before them keep their stored names)
        assert_eq!(VisionKind::Person(16, Some(FacePart::Hair)).text(), "person 16 hair");
        assert_eq!(VisionKind::Person(1, None).text(), "person 1");
        assert_eq!((FacePart::BodySkin.label(), FacePart::Clothes.label()), ("Body Skin", "Clothes"));
        assert!(FacePart::BodySkin.on_body() && FacePart::Clothes.on_body() && !FacePart::Hair.on_body());
    }

    #[test]
    fn a_person_s_unsure_part_is_not_halved() {
        let s = |v: f32, person: bool| 1.0 / (1.0 + (-sure_logit(v, person)).exp());
        // a shaded arm at 0.4 stays 0.4 for a person; other selections are made twice as sure either way
        assert!((s(0.4, true) - 0.4).abs() < 0.01, "{}", s(0.4, true));
        assert!(s(0.4, false) < 0.32);
        assert!(s(0.9, true) > 0.98 && s(0.9, false) > 0.98);
        // and the background under a tenth stays surely out (no faint wash over the frame)
        assert!(s(0.05, true) < 0.005 && s(0.002, true) < 1e-4);
    }

    #[test]
    fn a_part_of_one_person_is_kept_to_them() {
        // the part over two faces; the person covers the first fully, the second not at all, a third cell at a quarter
        let part = [1.0, 1.0, 0.8];
        let person = [1.0, 0.0, 0.25];
        assert_eq!(person_part(&part, &person), vec![1.0, 0.0, 0.4]);
        assert_eq!(VisionKind::parse("person 16 lips"), Some(VisionKind::Person(16, Some(FacePart::Lips))));
        assert_eq!(VisionKind::parse("person 17"), None);
        assert_eq!(VisionKind::Person(16, Some(FacePart::Hair)).text(), "person 16 hair");
    }

    #[test]
    fn a_vision_selection_without_its_pixels_is_pending() {
        let prompt = |text: &str, seg: Option<SegMask>| MaskShape::Prompt { text: text.into(), seg, detail: vec![], edge: 0.0 };
        let seg = SegMask::from_logits(2, &[1.0, -1.0, 1.0, -1.0]);
        let waiting = mask("Whiten Teeth", prompt(FacePart::Teeth.text(), None));
        let done = mask("Whiten Teeth", prompt(FacePart::Teeth.text(), Some(seg)));
        let other = mask("Dog", prompt("a dog", None));
        assert!(is_vision(&waiting) && pending(&waiting));
        assert!(is_vision(&done) && !pending(&done));
        assert!(!is_vision(&other) && !pending(&other), "a described object is SAM 3's, not Vision's");
        assert!(!is_vision(&mask("Sky", MaskShape::Sky)));
    }

    /// [`Selection::from_fine`] as it was on one thread: the reference for the one that makes its masks side by side.
    fn from_fine_one_thread(side: usize, logits: &[f32]) -> Selection {
        let max = lightcraft_develop::segmask::MAX_SIDE;
        let at = |fx: f32, fy: f32| {
            let (fx, fy) = ((fx - 0.5).clamp(0.0, (side - 1) as f32), (fy - 0.5).clamp(0.0, (side - 1) as f32));
            let (x0, y0) = (fx as usize, fy as usize);
            let (x1, y1) = ((x0 + 1).min(side - 1), (y0 + 1).min(side - 1));
            let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
            let top = logits[y0 * side + x0] + (logits[y0 * side + x1] - logits[y0 * side + x0]) * tx;
            let bot = logits[y1 * side + x0] + (logits[y1 * side + x1] - logits[y1 * side + x0]) * tx;
            top + (bot - top) * ty
        };
        let grid = |x0: f32, y0: f32, x1: f32, y1: f32| -> Vec<f32> {
            let mut out = Vec::with_capacity(max * max);
            for y in 0..max {
                let fy = y0 + (y as f32 + 0.5) / max as f32 * (y1 - y0);
                for x in 0..max {
                    out.push(at(x0 + (x as f32 + 0.5) / max as f32 * (x1 - x0), fy));
                }
            }
            out
        };
        let s = side as f32;
        let seg = SegMask::from_logits(max, &grid(0.0, 0.0, s, s));
        let (mut bx0, mut by0, mut bx1, mut by1) = (side, side, 0usize, 0usize);
        for y in 0..side {
            for x in 0..side {
                if logits[y * side + x].abs() < 7.0 {
                    (bx0, by0, bx1, by1) = (bx0.min(x), by0.min(y), bx1.max(x + 1), by1.max(y + 1));
                }
            }
        }
        if bx1 <= bx0 || by1 <= by0 {
            return Selection { seg, detail: vec![] };
        }
        const MARGIN: usize = 24;
        let (bx0, by0, bx1, by1) = (bx0.saturating_sub(MARGIN), by0.saturating_sub(MARGIN), (bx1 + MARGIN).min(side), (by1 + MARGIN).min(side));
        let spans = |a: usize, b: usize| -> Vec<(f32, f32)> {
            if b - a <= max {
                vec![(a as f32, b as f32)]
            } else {
                let mid = (a + b) / 2;
                vec![(a as f32, (mid + 8).min(b) as f32), (mid.saturating_sub(8).max(a) as f32, b as f32)]
            }
        };
        let mut detail = Vec::new();
        for (y0, y1) in spans(by0, by1) {
            for (x0, x1) in spans(bx0, bx1) {
                let rect = [f64::from(x0 / s), f64::from(y0 / s), f64::from(x1 / s), f64::from(y1 / s)];
                detail.push(SegMask::from_logits_in(max, &grid(x0, y0, x1, y1), rect));
            }
        }
        Selection { seg, detail }
    }

    #[test]
    fn a_fine_selection_is_the_one_a_single_thread_makes() {
        let side = FINE_SIDE;
        // a disc off centre (one patch), a ramp across the frame (four), a speck in a corner, nothing at all, and a
        // ragged edge with stray unsure cells far apart (the box spans them)
        let disc: Vec<f32> = (0..side * side)
            .map(|i| {
                let (x, y) = ((i % side) as f32 + 0.5, (i / side) as f32 + 0.5);
                ((300.0 - ((x - 700.0).powi(2) + (y - 1200.0).powi(2)).sqrt()) * 6.0).clamp(-12.0, 12.0)
            })
            .collect();
        let ramp: Vec<f32> = (0..side * side).map(|i| (((i % side) as f32 - side as f32 / 2.0) / 200.0).clamp(-12.0, 12.0)).collect();
        let mut speck = vec![-12.0f32; side * side];
        speck[3 * side + 2] = 0.5;
        let mut ragged = disc.clone();
        ragged[17 * side + 2000] = 1.0;
        ragged[2040 * side + 5] = f32::NAN;
        ragged[1900 * side + 30] = -6.5;
        for (name, logits) in [("disc", disc), ("ramp", ramp), ("speck", speck), ("none", vec![-12.0; side * side]), ("ragged", ragged)] {
            assert_eq!(Selection::from_fine(side, &logits), from_fine_one_thread(side, &logits), "{name}");
        }
    }

    #[test]
    fn a_fine_selection_keeps_its_edge_at_full_resolution() {
        // a disc on the fine grid: surely in, surely out, a two-cell ramp between
        let side = FINE_SIDE;
        let (c, r) = (side as f32 * 0.4, side as f32 * 0.15);
        let logits: Vec<f32> = (0..side * side)
            .map(|i| {
                let (x, y) = ((i % side) as f32 + 0.5, (i / side) as f32 + 0.5);
                ((r - ((x - c).powi(2) + (y - c).powi(2)).sqrt()) * 6.0).clamp(-12.0, 12.0)
            })
            .collect();
        let sel = Selection::from_fine(side, &logits);
        assert_eq!(sel.seg.side as usize, SIDE);
        assert_eq!(sel.detail.len(), 1, "the disc's edge fits one patch");
        let patch = &sel.detail[0];
        let rect = patch.bounds().expect("a rectangle");
        // the patch covers the disc with a margin and no more than a stored grid of fine cells
        assert!(rect[0] < 0.25 && rect[2] > 0.55 && rect[2] - rect[0] <= 0.5 + 1e-9, "{rect:?}");
        // a fine cell on the edge reads the same from the patch
        let got = patch.logits().expect("logits");
        let (px, py) = (c + r, c);
        let u = ((f64::from(px) / side as f64 - rect[0]) / (rect[2] - rect[0]) * SIDE as f64) as usize;
        let v = ((f64::from(py) / side as f64 - rect[1]) / (rect[3] - rect[1]) * SIDE as f64) as usize;
        assert!(got[v * SIDE + u].abs() < 4.0, "the edge is where it was: {}", got[v * SIDE + u]);
        // a wide edge is split in four, and nothing at all gives no patches
        let wide: Vec<f32> = (0..side * side).map(|i| (((i % side) as f32 - side as f32 / 2.0) / 200.0).clamp(-12.0, 12.0)).collect();
        assert_eq!(Selection::from_fine(side, &wide).detail.len(), 4);
        assert!(Selection::from_fine(side, &vec![-12.0; side * side]).detail.is_empty());
    }
}
