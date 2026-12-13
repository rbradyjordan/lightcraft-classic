//! LightCraft Classic: Select Sky and the Landscape masks (Mountains, Architecture, Vegetation, Water, Natural
//! Ground, Artificial Ground) from a scene model that runs on this computer, and the depth map behind Lens Blur.
//!
//! The scene model (SegFormer, [`lightcraft_segment::segformer`]) lives in `<config>/models/scene`, the depth model
//! (Depth Anything V2 as a Core ML package, run by the `lcc-vision` helper) in `<config>/models/depth`. Both are
//! fetched only when the person asks ([`crate::classic_models`]); a photo never leaves the computer. Selections are
//! stored with the mask like every AI selection, so renders and exports need no model.

use std::path::PathBuf;

use lightcraft_catalog::PhotoId;
use lightcraft_develop::SegMask;

use crate::Session;

/// What the scene model selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneKind {
    Sky,
    Mountains,
    Architecture,
    Vegetation,
    Water,
    NaturalGround,
    ArtificialGround,
}

impl SceneKind {
    pub const ALL: [SceneKind; 7] = [
        SceneKind::Sky,
        SceneKind::Mountains,
        SceneKind::Architecture,
        SceneKind::Vegetation,
        SceneKind::Water,
        SceneKind::NaturalGround,
        SceneKind::ArtificialGround,
    ];
    /// The Landscape masks (everything but Sky).
    pub const LANDSCAPE: [SceneKind; 6] = [
        SceneKind::Mountains,
        SceneKind::Architecture,
        SceneKind::Vegetation,
        SceneKind::Water,
        SceneKind::NaturalGround,
        SceneKind::ArtificialGround,
    ];

    /// The description stored with the selection.
    pub fn text(self) -> &'static str {
        match self {
            SceneKind::Sky => "sky",
            SceneKind::Mountains => "mountains",
            SceneKind::Architecture => "architecture",
            SceneKind::Vegetation => "vegetation",
            SceneKind::Water => "water",
            SceneKind::NaturalGround => "natural ground",
            SceneKind::ArtificialGround => "artificial ground",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SceneKind::Sky => "Sky",
            SceneKind::Mountains => "Mountains",
            SceneKind::Architecture => "Architecture",
            SceneKind::Vegetation => "Vegetation",
            SceneKind::Water => "Water",
            SceneKind::NaturalGround => "Natural Ground",
            SceneKind::ArtificialGround => "Artificial Ground",
        }
    }

    /// From a description or a Lightroom landscape class name, spaces and case aside.
    pub fn parse(s: &str) -> Option<SceneKind> {
        let k: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        SceneKind::ALL.into_iter().find(|v| v.text().replace(' ', "") == k).or(match k.as_str() {
            "selectsky" => Some(SceneKind::Sky),
            "mountain" => Some(SceneKind::Mountains),
            "naturalground" | "ground" => Some(SceneKind::NaturalGround),
            "artificialground" => Some(SceneKind::ArtificialGround),
            _ => None,
        })
    }

    #[cfg(feature = "sam")]
    fn scene(self) -> lightcraft_segment::segformer::Scene {
        use lightcraft_segment::segformer::Scene;
        match self {
            SceneKind::Sky => Scene::Sky,
            SceneKind::Mountains => Scene::Mountains,
            SceneKind::Architecture => Scene::Architecture,
            SceneKind::Vegetation => Scene::Vegetation,
            SceneKind::Water => Scene::Water,
            SceneKind::NaturalGround => Scene::NaturalGround,
            SceneKind::ArtificialGround => Scene::ArtificialGround,
        }
    }
}

/// Where the scene model is kept: `$LIGHTCRAFT_SCENE_DIR`, else `<config>/models/scene`.
pub fn scene_dir() -> Option<PathBuf> {
    std::env::var_os("LIGHTCRAFT_SCENE_DIR").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| crate::config::config_dir().map(|d| d.join("models").join("scene")))
}

/// Whether the scene model is installed (and this build can run it).
pub fn scene_installed() -> bool {
    #[cfg(feature = "sam")]
    {
        !cfg!(test) && scene_dir().is_some_and(|d| lightcraft_segment::segformer::SegFormer::installed(&d))
    }
    #[cfg(not(feature = "sam"))]
    {
        false
    }
}

/// The Core ML depth model: `$LIGHTCRAFT_DEPTH_MODEL`, else `<config>/models/depth/DepthAnythingV2SmallF16.mlpackage`.
pub fn depth_model() -> Option<PathBuf> {
    std::env::var_os("LIGHTCRAFT_DEPTH_MODEL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::config::config_dir().map(|d| d.join("models").join("depth").join("DepthAnythingV2SmallF16.mlpackage")))
}

/// Whether depth maps can be made here: the model's files and the helper that runs it.
pub fn depth_installed() -> bool {
    !cfg!(test)
        && crate::classic_vision::helper().is_some()
        && depth_model().is_some_and(|d| d.join("Manifest.json").is_file() && d.join("Data/com.apple.CoreML/weights/weight.bin").is_file())
}


#[cfg(feature = "sam")]
fn model() -> Result<std::sync::Arc<lightcraft_segment::segformer::SegFormer>, String> {
    use lightcraft_segment::segformer::SegFormer;
    static MODEL: std::sync::Mutex<Option<(PathBuf, std::sync::Arc<SegFormer>)>> = std::sync::Mutex::new(None);
    let dir = scene_dir().ok_or("the scene model has no folder here")?;
    let mut held = MODEL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((d, m)) = held.as_ref()
        && *d == dir
    {
        return Ok(m.clone());
    }
    let m = std::sync::Arc::new(SegFormer::load(&dir).map_err(|e| e.to_string())?);
    *held = Some((dir, m.clone()));
    Ok(m)
}

impl Session {
    /// The scene selections `kinds` of photo `id`, one model run for all of them; `None` for one the photo has none of.
    pub fn scene_segs(&mut self, id: PhotoId, kinds: &[SceneKind]) -> Result<Vec<Option<crate::classic_vision::Selection>>, String> {
        self.scene_job(id, kinds.to_vec())?()
    }

    /// [`Session::scene_segs`] in two halves: the photo's render job is taken now; the render and the model run (and
    /// loading the model the first time) are the returned work, for another thread.
    pub fn scene_job(&mut self, id: PhotoId, kinds: Vec<SceneKind>) -> Result<SceneWork, String> {
        #[cfg(feature = "sam")]
        {
            let (_, d) = self.segment_key(id).ok_or("no such photo")?;
            // (the model reads the picture at its own size; the finer picture is what the edges are fitted to)
            let fine = crate::classic_vision::FINE_EDGE;
            let job = self.preview_job(id, fine, fine, false, &d).ok_or("no such photo")?;
            Ok(Box::new(move || scene_work(job, &kinds)))
        }
        #[cfg(not(feature = "sam"))]
        {
            let _ = (id, kinds);
            Err("this build has no scene model".into())
        }
    }
}

/// The part of the scene selections that needs no session ([`Session::scene_job`]).
pub type SceneWork = Box<dyn FnOnce() -> Result<Vec<Option<crate::classic_vision::Selection>>, String> + Send>;

#[cfg(feature = "sam")]
fn scene_work(job: crate::media::RenderJob, kinds: &[SceneKind]) -> Result<Vec<Option<crate::classic_vision::Selection>>, String> {
    {
        {
            let model = model()?;
            let img = job.run().rendered.map_err(|e| format!("couldn't render the photo for the scene masks: {e}"))?.image;
            let rgb: Vec<u8> = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
            let wanted: Vec<_> = kinds.iter().map(|k| k.scene()).collect();
            let side = crate::classic_vision::FINE_SIDE;
            let found = model.select(&rgb, img.width, img.height, &wanted, side).map_err(|e| e.to_string())?;
            Ok(found
                .into_iter()
                .map(|cov| {
                    cov.map(|cov| {
                        let logits: Vec<f32> = cov
                            .iter()
                            .map(|v| {
                                let a = v.clamp(0.002, 0.998);
                                (a / (1.0 - a)).ln() * 2.0
                            })
                            .collect();
                        crate::classic_vision::Selection::from_fine(side, &logits)
                    })
                })
                .collect())
        }
    }
}

impl Session {
    /// The depth map of photo `id` (nearest = 1), stored like a selection: a `side × side` grid over the whole photo.
    pub fn depth_map(&mut self, id: PhotoId) -> Result<SegMask, String> {
        self.depth_job(id)?().map(|f| f.depth)
    }

    /// The work of making photo `id`'s depth map and finding its subject's range in it ([`DepthFound`]), to run on
    /// any thread.
    pub(crate) fn depth_job(&mut self, id: PhotoId) -> Result<impl FnOnce() -> Result<DepthFound, String> + Send + 'static, String> {
        let model = depth_model().filter(|_| depth_installed()).ok_or("the depth model isn't installed (Setup Assistant, in the Help menu)")?;
        let helper = crate::classic_vision::helper().ok_or("the Vision helper isn't installed")?;
        let (_, mut d) = self.segment_key(id).ok_or("no such photo")?;
        // the depth of the photo itself: not of its blur or its glow
        d.lens_blur = Default::default();
        d.glow = Default::default();
        d.mask_glow.clear();
        let job = self.preview_job(id, 1008, 1008, false, &d).ok_or("no such photo")?;
        Ok(move || {
            let img = job.run().rendered.map_err(|e| format!("couldn't render the photo for its depth map: {e}"))?.image;
            let rgb: Vec<u8> = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
            let cov = crate::classic_vision::run_depth(&model, &rgb, img.width, img.height, id)?;
            // the helper's grid, averaged down to the stored one
            let from = crate::classic_vision::HELPER_SIDE;
            let mut depth = vec![0f32; DEPTH_SIDE * DEPTH_SIDE];
            for y in 0..DEPTH_SIDE {
                let (y0, y1) = (y * from / DEPTH_SIDE, ((y + 1) * from / DEPTH_SIDE).max(y * from / DEPTH_SIDE + 1));
                for x in 0..DEPTH_SIDE {
                    let (x0, x1) = (x * from / DEPTH_SIDE, ((x + 1) * from / DEPTH_SIDE).max(x * from / DEPTH_SIDE + 1));
                    let mut sum = 0u32;
                    for yy in y0..y1 {
                        for xx in x0..x1 {
                            sum += u32::from(cov[yy * from + xx]);
                        }
                    }
                    depth[y * DEPTH_SIDE + x] = sum as f32 / ((y1 - y0) * (x1 - x0)) as f32 / 255.0;
                }
            }
            let mask = SegMask::from_depth(DEPTH_SIDE, &depth);
            // the subject, from the same picture: Lightroom's Subject Range is the depth range it spans. Stored in
            // the map's own (8-bit) values, as renders read them
            let stored = mask.depth().unwrap_or(depth);
            let subject_range = match crate::classic_vision::helper_coverage(&helper, "subject", &rgb, img.width, img.height, id) {
                Ok(Some(c)) => subject_range_in(&stored, &c),
                Ok(None) => None,
                Err(e) => {
                    crate::classic_vision::note_failure(&e);
                    None
                }
            }
            // no subject Vision can name: the saliency estimate's, as renders would find it
            .or_else(|| {
                let decode: Vec<f32> = (0..256).map(|i| lightcraft_color::transfer::srgb_to_linear(i as f32 / 255.0)).collect();
                let lin = lightcraft_raster::Rgb32f::from_fn(img.width, img.height, |x, y| {
                    let p = img.data[y * img.width + x];
                    [decode[p[0] as usize], decode[p[1] as usize], decode[p[2] as usize]]
                });
                lightcraft_pipeline::lens_blur::estimated_subject_range(&lin, &stored, DEPTH_SIDE)
            });
            Ok(DepthFound { depth: mask, subject_range })
        })
    }
}

/// A photo's depth map and its subject's range in it ([`lightcraft_develop::LensBlur::subject_range`]).
pub struct DepthFound {
    pub depth: SegMask,
    pub subject_range: Option<[f64; 2]>,
}

/// The subject's range on the depth map's scale ([`lightcraft_pipeline::lens_blur::DepthScale`]): `depth` is
/// `DEPTH_SIDE` square, `cov` the subject's coverage (0..1) on a square grid of its own, both over the whole photo.
fn subject_range_in(depth: &[f32], cov: &[f32]) -> Option<[f64; 2]> {
    let side = (cov.len() as f64).sqrt() as usize;
    if side == 0 || side * side != cov.len() || depth.len() != DEPTH_SIDE * DEPTH_SIDE {
        return None;
    }
    let scale = lightcraft_pipeline::lens_blur::DepthScale::of(depth);
    let mut us = Vec::new();
    for y in 0..DEPTH_SIDE {
        let cy = (y * side + side / 2) / DEPTH_SIDE;
        for x in 0..DEPTH_SIDE {
            let cx = (x * side + side / 2) / DEPTH_SIDE;
            if cov[cy.min(side - 1) * side + cx.min(side - 1)] >= 0.5 {
                us.push(scale.u(depth[y * DEPTH_SIDE + x]));
            }
        }
    }
    // a speck is not a subject
    if us.len() * 500 < depth.len() {
        return None;
    }
    lightcraft_pipeline::lens_blur::subject_range_of(us)
}

/// Grid a depth map is stored on.
pub const DEPTH_SIDE: usize = 384;

#[cfg(test)]
mod depth_tests {
    use super::*;

    /// The subject's range is read off the depth map under Vision's coverage, on the map's rank scale: a near subject
    /// in a far scene is the nearest share of the photo, its near end snapped to 0.
    #[test]
    fn the_subject_range_is_the_depth_under_its_coverage() {
        let side = 64;
        // the left quarter near (0.8 .. 0.95 down it), the rest far (0.2 .. 0.4 across)
        let depth: Vec<f32> = (0..DEPTH_SIDE * DEPTH_SIDE)
            .map(|i| {
                let (x, y) = (i % DEPTH_SIDE, i / DEPTH_SIDE);
                if x < DEPTH_SIDE / 4 { 0.8 + 0.15 * y as f32 / DEPTH_SIDE as f32 } else { 0.2 + 0.2 * x as f32 / DEPTH_SIDE as f32 }
            })
            .collect();
        let cov: Vec<f32> = (0..side * side).map(|i| if i % side < side / 4 { 1.0 } else { 0.0 }).collect();
        let [lo, hi] = subject_range_in(&depth, &cov).unwrap();
        assert_eq!(lo, 0.0);
        assert!((10.0..=30.0).contains(&hi), "{hi}");
        // nothing covered, or a mismatched grid: no range
        assert_eq!(subject_range_in(&depth, &vec![0.0; side * side]), None);
        assert_eq!(subject_range_in(&depth, &[1.0; 7]), None);
        assert_eq!(subject_range_in(&depth[1..], &cov), None);
    }
}
