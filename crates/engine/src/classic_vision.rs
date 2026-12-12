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
            other => FacePart::ALL.into_iter().find(|p| p.text() == other).map(VisionKind::Part),
        }
    }

    /// The description stored with the selection.
    pub fn text(self) -> &'static str {
        match self {
            VisionKind::Subject => "subject",
            VisionKind::People => "people",
            VisionKind::Background => "background",
            VisionKind::Part(p) => p.text(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            VisionKind::Subject => "Subject",
            VisionKind::People => "People",
            VisionKind::Background => "Background",
            VisionKind::Part(p) => p.label(),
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

/// Whether Vision selections are available here.
pub fn available() -> bool {
    cfg!(target_os = "macos") && helper().is_some()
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
        if !available() || !next.masks.iter().any(is_vision) {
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
        let Some(d) = self.develop_of(id).filter(|d| d.masks.iter().any(pending)) else { return false };
        let mut d = (*d).clone();
        self.vision_resolve(id, &mut d.masks);
        let Some(op) = self.develop_op(id, d, "Update AI Masks") else { return false };
        self.commit("Update AI Masks", op).is_ok()
    }
}

impl Session {
    /// The Vision selection `kind` of photo `id`: `Ok(None)` when nothing was found.
    pub fn vision_seg(&mut self, id: PhotoId, kind: VisionKind) -> Result<Option<SegMask>, String> {
        let helper = helper().ok_or("Select Subject needs the lcc-vision helper next to the app (macOS only)")?;
        let (_, d) = self.segment_key(id).ok_or("no such photo")?;
        let job = self.preview_job(id, INPUT_EDGE, INPUT_EDGE, false, &d).ok_or("no such photo")?;
        let img = job.run().rendered.map_err(|e| format!("couldn't render the photo for Select Subject: {e}"))?.image;
        let rgb: Vec<u8> = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        let dir = std::env::temp_dir();
        let tag = format!("lcc-vision-{}-{}", std::process::id(), id.0);
        let (src, dst) = (dir.join(format!("{tag}.rgb")), dir.join(format!("{tag}.gray")));
        std::fs::write(&src, &rgb).map_err(|e| e.to_string())?;
        let mode = match kind {
            VisionKind::People => "person",
            VisionKind::Part(p) => p.mode(),
            VisionKind::Subject | VisionKind::Background => "subject",
        };
        let out = std::process::Command::new(&helper)
            .arg(mode)
            .arg(&src)
            .arg(img.width.to_string())
            .arg(img.height.to_string())
            .arg(&dst)
            .arg(SIDE.to_string())
            .output();
        let _ = std::fs::remove_file(&src);
        let out = out.map_err(|e| format!("couldn't run lcc-vision: {e}"))?;
        let found = std::fs::read(&dst).ok();
        let _ = std::fs::remove_file(&dst);
        match out.status.code() {
            Some(0) => {}
            Some(2) => return Ok(None),
            _ => return Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        }
        let cov = found.filter(|c| c.len() == SIDE * SIDE).ok_or("lcc-vision wrote no selection")?;
        let sign = if kind == VisionKind::Background { -1.0 } else { 1.0 };
        let logits: Vec<f32> = cov
            .iter()
            .map(|&v| {
                let a = (f32::from(v) / 255.0).clamp(0.002, 0.998);
                sign * (a / (1.0 - a)).ln() * 2.0
            })
            .collect();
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
        let mut cache: Vec<(VisionKind, Option<SegMask>)> = Vec::new();
        let mut filled = 0;
        let mut drop = Vec::new();
        for (mi, m) in masks.iter_mut().enumerate() {
            for c in &mut m.components {
                let MaskShape::Prompt { text, seg, .. } = &mut c.shape else { continue };
                if seg.is_some() {
                    continue;
                }
                let Some(kind) = VisionKind::parse(text) else { continue };
                let found = match cache.iter().find(|(k, _)| *k == kind) {
                    Some((_, s)) => s.clone(),
                    None => {
                        let s = self.vision_seg(id, kind).ok().flatten();
                        cache.push((kind, s.clone()));
                        s
                    }
                };
                match found {
                    Some(s) => {
                        *seg = Some(s);
                        filled += 1;
                    }
                    None => drop.push(mi),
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

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_develop::{MaskComponent, MaskOp};

    fn mask(name: &str, shape: MaskShape) -> Mask {
        Mask { id: 1, name: name.into(), components: vec![MaskComponent { name: None, op: MaskOp::Add, invert: false, shape }], ..Default::default() }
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
