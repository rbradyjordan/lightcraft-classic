//! LightCraft Classic: Select Subject / People / Background from macOS Vision.
//!
//! The selection is made by a small helper (`lcc-vision`, built from
//! `packaging/macos/vision/lcc-vision.swift` and shipped next to the app's binary) and stored
//! with the mask as a [`SegMask`], like a SAM 3 selection: renders and exports never need the
//! helper, and nothing is downloaded.

use lightcraft_catalog::PhotoId;
use lightcraft_develop::{DevelopSettings, Mask, MaskShape, SegMask};

use crate::Session;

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
        let s = side as f32;
        let seg = SegMask::from_logits(max, &grid(0.0, 0.0, s, s));
        // the edge's bounding box, in fine cells, with a margin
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
        let mut detail = Vec::new();
        for (y0, y1) in spans(by0, by1) {
            for (x0, x1) in spans(bx0, bx1) {
                let rect = [f64::from(x0 / s), f64::from(y0 / s), f64::from(x1 / s), f64::from(y1 / s)];
                detail.push(SegMask::from_logits_in(max, &grid(x0, y0, x1, y1), rect));
            }
        }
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
    /// One person of the photo (1 = the leftmost of Vision's person instances): all of them, or a part of them.
    Person(u8, Option<FacePart>),
    /// The writing in the photo: signs, labels, lettering (Vision text recognition; the letters themselves).
    Text,
    /// Sky or a Landscape class, from the scene model ([`crate::classic_scene`]).
    Scene(crate::classic_scene::SceneKind),
}

/// The People parts Vision's face landmarks give.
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
}

impl FacePart {
    pub const ALL: [FacePart; 8] =
        [FacePart::FaceSkin, FacePart::Teeth, FacePart::Sclera, FacePart::Iris, FacePart::Eyes, FacePart::Lips, FacePart::Eyebrows, FacePart::Hair];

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

/// The most people of one photo told apart (Vision's person instances give four).
pub const MAX_PEOPLE: usize = 8;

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
    run_helper_with(helper, mode, rgb, width, height, id, attempt, None, FINE_SIDE, None)
}

/// [`run_helper`] for person `person` of the photo only.
#[allow(clippy::too_many_arguments)]
fn run_helper_person(
    helper: &std::path::Path,
    mode: &str,
    rgb: &[u8],
    width: usize,
    height: usize,
    id: PhotoId,
    attempt: usize,
    person: Option<u8>,
) -> Result<Option<Vec<u8>>, String> {
    run_helper_with(helper, mode, rgb, width, height, id, attempt, None, FINE_SIDE, person)
}

/// The depth map of `rgb` from the Core ML model at `model`: `SIDE × SIDE` bytes, 255 nearest.
pub(crate) fn run_depth(model: &std::path::Path, rgb: &[u8], width: usize, height: usize, id: PhotoId) -> Result<Vec<u8>, String> {
    let helper = helper().ok_or("the depth map needs the lcc-vision helper next to the app (macOS only)")?;
    let mut last = String::new();
    for attempt in 0..2 {
        match run_helper_with(&helper, "depth", rgb, width, height, id, attempt, Some(model), SIDE, None) {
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
    person: Option<u8>,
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
    let mut command = std::process::Command::new(helper);
    if let Some(m) = depth_model {
        command.env("LCC_DEPTH_MODEL", m);
    }
    if let Some(n) = person {
        command.env("LCC_PERSON", n.to_string());
    }
    let child = command
        .arg(mode)
        .arg(&src)
        .arg(width.to_string())
        .arg(height.to_string())
        .arg(&dst)
        .arg(side.to_string())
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
    // ("persons": every person's coverage one after the other, then four bytes each for their face)
    found.filter(|c| c.len() == side * side || (mode == "persons" && !c.is_empty() && c.len() % (side * side + 4) == 0)).map(Some).ok_or_else(|| "lcc-vision wrote no selection".to_string())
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
        let (_, d) = self.segment_key(id).ok_or("no such photo")?;
        let job = self.preview_job(id, FINE_EDGE, FINE_EDGE, false, &d).ok_or("no such photo")?;
        Ok(Box::new(move || vision_work(job, helper, id, kind)))
    }
}

/// The part of a Vision selection that needs no session ([`Session::vision_job`]).
pub type VisionWork = Box<dyn FnOnce() -> Result<Option<Selection>, String> + Send>;

fn vision_work(job: crate::media::RenderJob, helper: std::path::PathBuf, id: PhotoId, kind: VisionKind) -> Result<Option<Selection>, String> {
    {
        let img = job.run().rendered.map_err(|e| format!("couldn't render the photo for Select Subject: {e}"))?.image;
        let rgb: Vec<u8> = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        if img.width == 0 || img.height == 0 || rgb.len() != img.width * img.height * 3 {
            return Err("couldn't render the photo for Select Subject".into());
        }
        let mode = match kind {
            VisionKind::People | VisionKind::Person(_, None) => "person",
            VisionKind::Part(p) | VisionKind::Person(_, Some(p)) => p.mode(),
            VisionKind::Text => "text",
            VisionKind::Subject | VisionKind::Background | VisionKind::Scene(_) => "subject",
        };
        // Vision now and then fails a first request (its model is still loading, the machine is busy): a failed
        // run is tried once more before the error is the answer. "Nothing found" is an answer, not a failure.
        let person = match kind {
            VisionKind::Person(n, _) => Some(n),
            _ => None,
        };
        let mut last = String::new();
        let mut cov = None;
        for attempt in 0..2 {
            match run_helper_person(&helper, mode, &rgb, img.width, img.height, id, attempt, person) {
                Ok(Some(c)) => {
                    cov = Some(c);
                    break;
                }
                Ok(None) => return Ok(None),
                Err(e) => last = e,
            }
        }
        let Some(cov) = cov else { return Err(if last.is_empty() { "Select Subject failed".into() } else { last }) };
        let sign = if kind == VisionKind::Background { -1.0 } else { 1.0 };
        let cov: Vec<f32> = cov.iter().map(|&v| f32::from(v) / 255.0).collect();
        // Vision's matte fades over a wide band (about 1.5 % of the frame for a subject, whatever the picture's
        // size): the edge is fitted to the picture's own, which halves what spills past it. The small drawn parts
        // of a face are left as they are.
        #[cfg(feature = "sam")]
        let cov = match kind {
            VisionKind::Part(_) | VisionKind::Person(_, Some(_)) => cov,
            _ => lightcraft_segment::segformer::fit_edges(&rgb, img.width, img.height, &cov, FINE_SIDE, 2.5),
        };
        let mut logits: Vec<f32> = cov
            .iter()
            .map(|&v| {
                let a = v.clamp(0.002, 0.998);
                (a / (1.0 - a)).ln() * 2.0
            })
            .collect();
        // Vision's matte now and then has stray specks around the subject and pinholes in it: the selection is
        // made one solid shape (the small parts of a face are left as they are)
        #[cfg(feature = "sam")]
        match kind {
            VisionKind::Subject | VisionKind::Background => lightcraft_segment::mask::despeckle(&mut logits, FINE_SIDE, &[], 12),
            VisionKind::People | VisionKind::Person(_, None) => lightcraft_segment::mask::despeckle(&mut logits, FINE_SIDE, &[], 60),
            VisionKind::Part(_) | VisionKind::Person(_, Some(_)) | VisionKind::Scene(_) | VisionKind::Text => {}
        }
        logits.iter_mut().for_each(|v| *v *= sign);
        Ok(Some(Selection::from_fine(FINE_SIDE, &logits)))
    }
}

impl Session {

    /// The people of photo `id` one by one, from left to right, for the People panel: where each is and their face.
    /// Empty when Vision finds no one.
    pub fn vision_people(&mut self, id: PhotoId) -> Result<Vec<PersonFound>, String> {
        let helper = helper().ok_or("Select People needs the lcc-vision helper next to the app (macOS only)")?;
        let (_, d) = self.segment_key(id).ok_or("no such photo")?;
        let job = self.preview_job(id, FINE_EDGE, FINE_EDGE, false, &d).ok_or("no such photo")?;
        let img = job.run().rendered.map_err(|e| format!("couldn't render the photo for Select People: {e}"))?.image;
        let rgb: Vec<u8> = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        if img.width == 0 || img.height == 0 || rgb.len() != img.width * img.height * 3 {
            return Err("couldn't render the photo for Select People".into());
        }
        let mut last = String::new();
        let mut all = None;
        for attempt in 0..2 {
            match run_helper_with(&helper, "persons", &rgb, img.width, img.height, id, attempt, None, PEOPLE_SIDE, None) {
                Ok(Some(c)) => {
                    all = Some(c);
                    break;
                }
                Ok(None) => return Ok(Vec::new()),
                Err(e) => last = e,
            }
        }
        let Some(all) = all else { return Err(if last.is_empty() { "Select People failed".into() } else { last }) };
        let one = PEOPLE_SIDE * PEOPLE_SIDE;
        let n = (all.len() / (one + 4)).min(MAX_PEOPLE);
        let total = all.len() / (one + 4);
        Ok((0..n)
            .map(|i| {
                let b = &all[total * one + i * 4..total * one + i * 4 + 4];
                let face = [f32::from(b[0]) / 255.0, f32::from(b[1]) / 255.0, f32::from(b[2]) / 255.0, f32::from(b[3]) / 255.0];
                // their face, averaged down to the panel's picture
                let (x0, y0) = (face[0] * img.width as f32, face[1] * img.height as f32);
                let (fw, fh) = ((face[2] * img.width as f32).max(1.0), (face[3] * img.height as f32).max(1.0));
                let mut thumb = Vec::with_capacity(PEOPLE_THUMB * PEOPLE_THUMB * 4);
                for ty in 0..PEOPLE_THUMB {
                    for tx in 0..PEOPLE_THUMB {
                        let (mut r, mut g, mut bl, mut k) = (0u32, 0u32, 0u32, 0u32);
                        for (sy, sx) in [(0.25f32, 0.25f32), (0.25, 0.75), (0.75, 0.25), (0.75, 0.75)] {
                            let px = ((x0 + (tx as f32 + sx) / PEOPLE_THUMB as f32 * fw) as usize).min(img.width - 1);
                            let py = ((y0 + (ty as f32 + sy) / PEOPLE_THUMB as f32 * fh) as usize).min(img.height - 1);
                            let q = (py * img.width + px) * 3;
                            r += u32::from(rgb[q]);
                            g += u32::from(rgb[q + 1]);
                            bl += u32::from(rgb[q + 2]);
                            k += 1;
                        }
                        thumb.extend([(r / k) as u8, (g / k) as u8, (bl / k) as u8, 255]);
                    }
                }
                PersonFound { cover: all[i * one..(i + 1) * one].to_vec(), face, thumb }
            })
            .collect())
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

impl Session {
    /// Gives photo `id` its depth map when its Lens Blur renders and has none yet (the depth model installed).
    /// Saved as one step. Returns whether anything changed.
    pub fn depth_settle(&mut self, id: PhotoId) -> bool {
        let wants = self.develop_of(id).is_some_and(|d| d.lens_blur.depth.is_none() && lightcraft_pipeline::lens_blur::renders(&d));
        if !wants || !crate::classic_scene::depth_installed() {
            return false;
        }
        let depth = match self.depth_map(id) {
            Ok(d) => d,
            Err(e) => {
                note_failure(&e);
                return false;
            }
        };
        let Some(d) = self.develop_of(id) else { return false };
        let mut d = (*d).clone();
        d.lens_blur.depth = Some(depth);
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

    #[cfg(unix)]
    fn script(name: &str, body: &str) -> std::path::PathBuf {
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
