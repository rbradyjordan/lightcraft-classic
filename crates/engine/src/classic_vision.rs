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
/// Long edge of the picture the helper looks at.
const INPUT_EDGE: usize = 1008;

/// What Vision can select.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisionKind {
    Subject,
    People,
    Background,
    /// A part of every face found (Vision face landmarks).
    Part(FacePart),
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
            "background" | "select background" => Some(VisionKind::Background),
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
            VisionKind::Part(p) => p.text(),
            VisionKind::Scene(k) => k.text(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            VisionKind::Subject => "Subject",
            VisionKind::People => "People",
            VisionKind::Background => "Background",
            VisionKind::Part(p) => p.label(),
            VisionKind::Scene(k) => k.label(),
        }
    }
}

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
fn run_helper(helper: &std::path::Path, mode: &str, rgb: &[u8], width: usize, height: usize, id: PhotoId, attempt: usize) -> Result<Option<Vec<u8>>, String> {
    run_helper_with(helper, mode, rgb, width, height, id, attempt, None)
}

/// The depth map of `rgb` from the Core ML model at `model`: `SIDE × SIDE` bytes, 255 nearest.
pub(crate) fn run_depth(model: &std::path::Path, rgb: &[u8], width: usize, height: usize, id: PhotoId) -> Result<Vec<u8>, String> {
    let helper = helper().ok_or("the depth map needs the lcc-vision helper next to the app (macOS only)")?;
    let mut last = String::new();
    for attempt in 0..2 {
        match run_helper_with(&helper, "depth", rgb, width, height, id, attempt, Some(model)) {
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
    let child = command
        .arg(mode)
        .arg(&src)
        .arg(width.to_string())
        .arg(height.to_string())
        .arg(&dst)
        .arg(SIDE.to_string())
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
    found.filter(|c| c.len() == SIDE * SIDE).map(Some).ok_or_else(|| "lcc-vision wrote no selection".to_string())
}

impl Session {
    /// The Vision selection `kind` of photo `id`: `Ok(None)` when nothing was found.
    pub fn vision_seg(&mut self, id: PhotoId, kind: VisionKind) -> Result<Option<SegMask>, String> {
        if let VisionKind::Scene(k) = kind {
            return Ok(self.scene_segs(id, &[k])?.pop().flatten());
        }
        let helper = helper().ok_or("Select Subject needs the lcc-vision helper next to the app (macOS only)")?;
        let (_, d) = self.segment_key(id).ok_or("no such photo")?;
        let job = self.preview_job(id, INPUT_EDGE, INPUT_EDGE, false, &d).ok_or("no such photo")?;
        let img = job.run().rendered.map_err(|e| format!("couldn't render the photo for Select Subject: {e}"))?.image;
        let rgb: Vec<u8> = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        if img.width == 0 || img.height == 0 || rgb.len() != img.width * img.height * 3 {
            return Err("couldn't render the photo for Select Subject".into());
        }
        let mode = match kind {
            VisionKind::People => "person",
            VisionKind::Part(p) => p.mode(),
            VisionKind::Subject | VisionKind::Background | VisionKind::Scene(_) => "subject",
        };
        // Vision now and then fails a first request (its model is still loading, the machine is busy): a failed
        // run is tried once more before the error is the answer. "Nothing found" is an answer, not a failure.
        let mut last = String::new();
        let mut cov = None;
        for attempt in 0..2 {
            match run_helper(&helper, mode, &rgb, img.width, img.height, id, attempt) {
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
        let mut logits: Vec<f32> = cov
            .iter()
            .map(|&v| {
                let a = (f32::from(v) / 255.0).clamp(0.002, 0.998);
                (a / (1.0 - a)).ln() * 2.0
            })
            .collect();
        // Vision's matte now and then has stray specks around the subject and pinholes in it: the selection is
        // made one solid shape (the small parts of a face are left as they are)
        #[cfg(feature = "sam")]
        match kind {
            VisionKind::Subject | VisionKind::Background => lightcraft_segment::mask::despeckle(&mut logits, SIDE, &[], 12),
            VisionKind::People => lightcraft_segment::mask::despeckle(&mut logits, SIDE, &[], 60),
            VisionKind::Part(_) | VisionKind::Scene(_) => {}
        }
        logits.iter_mut().for_each(|v| *v *= sign);
        Ok(Some(SegMask::from_logits(SIDE, &logits)))
    }

    /// The mask shape of a Vision selection of photo `id`.
    pub fn vision_shape(&mut self, id: PhotoId, kind: VisionKind) -> Result<Option<MaskShape>, String> {
        Ok(self.vision_seg(id, kind)?.map(|seg| MaskShape::Prompt { text: kind.text().into(), seg: Some(seg), detail: vec![], edge: 0.0 }))
    }

    /// Fills in the masks of `masks` that describe a Vision selection without having one (an adaptive
    /// preset's "subject" / "people" / "background" masks), for photo `id`. Masks Vision finds
    /// nothing for are dropped. Returns how many were filled in.
    pub fn vision_resolve(&mut self, id: PhotoId, masks: &mut Vec<Mask>) -> usize {
        if !available() {
            return 0;
        }
        let mut cache: Vec<(VisionKind, Result<Option<SegMask>, String>)> = Vec::new();
        let mut filled = 0;
        let mut drop = Vec::new();
        for (mi, m) in masks.iter_mut().enumerate() {
            for c in &mut m.components {
                let MaskShape::Prompt { text, seg, .. } = &mut c.shape else { continue };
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
                        *seg = Some(s);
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
        let good = script("good", &format!("head -c {} /dev/zero > \"$5\"", SIDE * SIDE));
        assert_eq!(run_helper(&good, "subject", &rgb, 4, 4, PhotoId(1), 0).map(|c| c.map(|c| c.len())), Ok(Some(SIDE * SIDE)));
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
}
