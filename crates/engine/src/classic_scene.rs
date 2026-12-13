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
        let model = depth_model().filter(|_| depth_installed()).ok_or("the depth model isn't installed (Help ▸ Setup Assistant…)")?;
        let (_, d) = self.segment_key(id).ok_or("no such photo")?;
        let job = self.preview_job(id, 1008, 1008, false, &d).ok_or("no such photo")?;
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
        Ok(SegMask::from_depth(DEPTH_SIDE, &depth))
    }
}

/// Grid a depth map is stored on.
pub const DEPTH_SIDE: usize = 384;
