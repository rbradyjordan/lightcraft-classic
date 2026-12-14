//! LightCraft Classic: the models behind the intelligent features, fetched when the person presses Download (the
//! Setup Assistant's Intelligent features page) and never otherwise. Each pack's files are pinned by size and
//! SHA-256 and land in `<config>/models/<pack>`; a file that doesn't match is thrown away. Everything they do runs
//! on this computer: no photo, and nothing about one, is sent anywhere.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// One file of a pack: the folder under the pack's own (empty: the pack's folder), its name, size, SHA-256 where
/// pinned, and where it comes from.
pub struct File {
    pub folder: &'static str,
    pub name: &'static str,
    pub size: u64,
    pub sha256: Option<&'static str>,
    pub url: &'static str,
}

/// A model the app can fetch.
pub struct Pack {
    pub id: &'static str,
    /// Its folder under `<config>/models`.
    pub dir: &'static str,
    pub title: &'static str,
    /// What it gives.
    pub gives: &'static str,
    /// Whose it is and under which terms.
    pub terms: &'static str,
    pub files: &'static [File],
    /// Written to `NOTICE.txt` in the pack's folder once every file is in place: the licences, with links, that
    /// travel with the weights (`None`: nothing to pass on).
    pub notice: Option<&'static str>,
}


pub const PACKS: [Pack; 5] = [
    Pack {
        id: "objects",
        dir: "sam2",
        title: "Object and subject selection",
        gives: "Click or drag over anything to select it, and a sharper Select Subject.",
        terms: "SAM 2.1 by Meta, Apache 2.0",
        files: &[
            File {
                folder: "",
                name: "model.safetensors",
                size: 323_476_296,
                sha256: Some("2012733a0de5d03efd1bba550a2847c4551be9ef2e0d497c83074df66189f780"),
                url: "https://huggingface.co/facebook/sam2.1-hiera-base-plus/resolve/main/model.safetensors",
            },
            File { folder: "", name: "config.json", size: 5705, sha256: None, url: "https://huggingface.co/facebook/sam2.1-hiera-base-plus/resolve/main/config.json" },
        ],
        notice: None,
    },
    Pack {
        id: "scene",
        dir: "scene",
        title: "Sky and Landscape masks",
        gives: "Select Sky, and Mountains, Architecture, Vegetation, Water and Ground in one click, with edges that follow the photo.",
        terms: "SegFormer by NVIDIA, for non-commercial use",
        files: &[
            File {
                folder: "",
                name: "pytorch_model.bin",
                size: 110_000_905,
                sha256: Some("187ca07bea003a5717c63d04ea90b07f33cd033c0ebf44b4b89fce5070d6c8f3"),
                url: "https://huggingface.co/nvidia/segformer-b2-finetuned-ade-512-512/resolve/main/pytorch_model.bin",
            },
            File {
                folder: "",
                name: "config.json",
                size: 6885,
                sha256: Some("ee7400840fdb1e5045f0b2eba78bf053df8e33a309c4acec31705a48c8cc5c00"),
                url: "https://huggingface.co/nvidia/segformer-b2-finetuned-ade-512-512/resolve/main/config.json",
            },
        ],
        notice: None,
    },
    Pack {
        id: "depth",
        dir: "depth",
        title: "Lens Blur depth",
        gives: "A depth map of the photo, so Lens Blur falls off with real distance the way a fast lens does.",
        terms: "Depth Anything V2, Core ML build by Apple, Apache 2.0",
        files: &[
            File {
                folder: "DepthAnythingV2SmallF16.mlpackage/Data/com.apple.CoreML/weights",
                name: "weight.bin",
                size: 49_419_072,
                sha256: Some("fa60d9b6a155734f59029ebb882fd54e549bfaee3539c1a9cbd2cbbab64a0fed"),
                url: "https://huggingface.co/apple/coreml-depth-anything-v2-small/resolve/main/DepthAnythingV2SmallF16.mlpackage/Data/com.apple.CoreML/weights/weight.bin",
            },
            File {
                folder: "DepthAnythingV2SmallF16.mlpackage/Data/com.apple.CoreML",
                name: "model.mlmodel",
                size: 399_433,
                sha256: Some("44ac97a3efcfd52113183fb2862ff59cd0368e9ec2e30a90a54980dd11407042"),
                url: "https://huggingface.co/apple/coreml-depth-anything-v2-small/resolve/main/DepthAnythingV2SmallF16.mlpackage/Data/com.apple.CoreML/model.mlmodel",
            },
            File {
                folder: "DepthAnythingV2SmallF16.mlpackage",
                name: "Manifest.json",
                size: 617,
                sha256: Some("2883ae290c48fe916dc5ececac03a7d847fa277165a49ef5652fa1d2b9cb55f7"),
                url: "https://huggingface.co/apple/coreml-depth-anything-v2-small/resolve/main/DepthAnythingV2SmallF16.mlpackage/Manifest.json",
            },
        ],
        notice: None,
    },
    // the Remove tool's fill model, run by the `lcc-remove` helper (`classic_remove_lama`); the package keeps its
    // folder layout so Core ML can load `<pack>/LaMa.mlpackage`. The files are pinned to one revision of the
    // repository (the hashes are that revision's).
    Pack {
        id: "remove",
        dir: "remove",
        title: "Remove with generative AI",
        gives: "Paint over a distraction and LaMa, a fast fill model, fills it in from its surroundings.",
        terms: "LaMa by Samsung AI, Core ML build by mlboydaisuke, Apache 2.0",
        files: &[
            File {
                folder: "LaMa.mlpackage/Data/com.apple.CoreML/weights",
                name: "weight.bin",
                size: 215_544_960,
                sha256: Some("d0541f6044a94cd4982bfdac074fc1ccfe11d8f1f590c299d6b5071b501fc184"),
                url: "https://huggingface.co/mlboydaisuke/LaMa-CoreML/resolve/5ed76e3799ab4cad31381750d29880c267477e18/LaMa.mlpackage/Data/com.apple.CoreML/weights/weight.bin",
            },
            File {
                folder: "LaMa.mlpackage/Data/com.apple.CoreML",
                name: "model.mlmodel",
                size: 1_101_809,
                sha256: Some("06a100ef99e0fd16326a3a8c4a687d13f7b26f544ea906a75338932d8554f953"),
                url: "https://huggingface.co/mlboydaisuke/LaMa-CoreML/resolve/5ed76e3799ab4cad31381750d29880c267477e18/LaMa.mlpackage/Data/com.apple.CoreML/model.mlmodel",
            },
            File {
                folder: "LaMa.mlpackage",
                name: "Manifest.json",
                size: 617,
                sha256: Some("c814fff3cedf827c044094545ef80b0280b6cb8dd0e5c0bcf69fd31921191e58"),
                url: "https://huggingface.co/mlboydaisuke/LaMa-CoreML/resolve/5ed76e3799ab4cad31381750d29880c267477e18/LaMa.mlpackage/Manifest.json",
            },
        ],
        notice: None,
    },
    // generative Remove's diffusion tier (`classic_remove_rorem`): RORem's SDXL inpainting UNet as a 4-bit GGUF, with
    // the SDXL inpainting VAE and text encoders, run by `lcc-generate` (stable-diffusion.cpp). Flat in the pack's
    // folder under the names the engine looks for; every file pinned to one revision and its SHA-256.
    Pack {
        id: "generate",
        dir: "generate",
        title: "Generative Remove (RORem)",
        gives: "Generates what belongs behind a distraction.",
        // (the licence's link is shown before the download: its use restrictions pass on to the person)
        terms: "Apache 2.0 and Open RAIL++-M, whose use restrictions apply: https://huggingface.co/stabilityai/stable-diffusion-xl-base-1.0/blob/main/LICENSE.md",
        files: &[
            File {
                folder: "",
                name: "rorem-mixed-unet-q4_K.gguf",
                size: 2_024_141_794,
                sha256: Some("f62820f13a14485c50fe03daf5ce29ad5bf14b82d0d508764eee9b50fb5a5f2c"),
                url: "https://huggingface.co/mayocream/RORem-mixed-GGUF/resolve/62c75b3e6f078a19e2698b0f677e8a4aa4c9ea56/rorem-mixed-unet-q4_K.gguf",
            },
            File {
                folder: "",
                name: "sdxl-version-marker.safetensors",
                size: 106,
                sha256: Some("a15a362374a741646d33589fb3269cbbe7639d2f71d3c866f4ee78b7f36af196"),
                url: "https://huggingface.co/mayocream/RORem-mixed-GGUF/resolve/62c75b3e6f078a19e2698b0f677e8a4aa4c9ea56/sdxl-version-marker.safetensors",
            },
            File {
                folder: "",
                name: "vae.fp16.safetensors",
                size: 167_335_338,
                sha256: Some("4ad62825e5c8b31eefb77355ba6693785619bf7d669d9b1a6fd9f19dec6d65b3"),
                url: "https://huggingface.co/diffusers/stable-diffusion-xl-1.0-inpainting-0.1/resolve/115134f363124c53c7d878647567d04daf26e41e/vae/diffusion_pytorch_model.fp16.safetensors",
            },
            File {
                folder: "",
                name: "clip_l.fp16.safetensors",
                size: 246_144_867,
                sha256: Some("fc83cf401d930147807e7c44021c164bcc5508c9d4cc0ff35f4e354685ca9cd0"),
                url: "https://huggingface.co/diffusers/stable-diffusion-xl-1.0-inpainting-0.1/resolve/115134f363124c53c7d878647567d04daf26e41e/text_encoder/model.fp16.safetensors",
            },
            File {
                folder: "",
                name: "clip_g.fp16.safetensors",
                size: 1_389_382_884,
                sha256: Some("a8622bd41f8d359df484fdf9de091edb9337a2fd747f0a5c9c320a62e24d1fd3"),
                url: "https://huggingface.co/diffusers/stable-diffusion-xl-1.0-inpainting-0.1/resolve/115134f363124c53c7d878647567d04daf26e41e/text_encoder_2/model.fp16.safetensors",
            },
        ],
        notice: Some(GENERATE_NOTICE),
    },
];

/// The CreativeML Open RAIL++-M licence the generative pack's weights come under: its use restrictions are passed on
/// to whoever uses them, so the app shows this before the download and where RORem is used.
pub const GENERATE_LICENCE_URL: &str = "https://huggingface.co/stabilityai/stable-diffusion-xl-base-1.0/blob/main/LICENSE.md";

/// What the generative pack's folder says about its weights' licences.
const GENERATE_NOTICE: &str = "Generative Remove (RORem), as downloaded by LightCraft Classic.

rorem-mixed-unet-q4_K.gguf, sdxl-version-marker.safetensors
  RORem by LetsThink, Apache License 2.0: https://huggingface.co/LetsThink/RORem
  GGUF conversion: https://huggingface.co/mayocream/RORem-mixed-GGUF (its model card lists the openrail++ licence:
  CreativeML Open RAIL++-M, below)
  RORem is fine-tuned from Stable Diffusion XL Inpainting 0.1, whose licence and use restrictions apply to it too.

vae.fp16.safetensors, clip_l.fp16.safetensors, clip_g.fp16.safetensors
  Stable Diffusion XL Inpainting 0.1, CreativeML Open RAIL++-M License:
  https://huggingface.co/stabilityai/stable-diffusion-xl-base-1.0/blob/main/LICENSE.md
  The licence's use restrictions (its Attachment A) apply to everyone who uses these weights, including through this app.

They are run by stable-diffusion.cpp (MIT License): https://github.com/leejet/stable-diffusion.cpp
";

impl Pack {
    /// Bytes to fetch.
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Its folder: `<config>/models/<dir>`.
    pub fn folder(&self) -> Option<PathBuf> {
        crate::config::config_dir().map(|d| d.join("models").join(self.dir))
    }

    /// Whether every file is in place at its size.
    pub fn installed(&self) -> bool {
        self.folder().is_some_and(|d| self.files.iter().all(|f| std::fs::metadata(d.join(f.folder).join(f.name)).is_ok_and(|m| m.len() == f.size)))
    }
}

pub fn pack(id: &str) -> Option<&'static Pack> {
    PACKS.iter().find(|p| p.id == id)
}

/// Where a pack's download is.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Idle,
    Running {
        done: u64,
        total: u64,
    },
    Failed(String),
}

struct Job {
    id: &'static str,
    state: Arc<Mutex<State>>,
    cancel: Arc<AtomicBool>,
}

static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());

/// The download state of pack `id`.
pub fn state(id: &str) -> State {
    let jobs = JOBS.lock().unwrap_or_else(PoisonError::into_inner);
    jobs.iter().find(|j| j.id == id).map_or(State::Idle, |j| j.state.lock().unwrap_or_else(PoisonError::into_inner).clone())
}

/// Stops pack `id`'s download; what arrived stays and is resumed by the next [`start`].
pub fn cancel(id: &str) {
    let jobs = JOBS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(j) = jobs.iter().find(|j| j.id == id) {
        j.cancel.store(true, Ordering::Relaxed);
    }
}

/// Bytes on disk of everything under `dir` (0 when it isn't there).
pub fn folder_bytes(dir: &std::path::Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => folder_bytes(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// Bytes the app itself takes on disk (its bundle on macOS, else its binary's folder).
pub fn app_bytes() -> u64 {
    let Ok(exe) = std::env::current_exe() else { return 0 };
    let bundle = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app"));
    match bundle {
        Some(b) => folder_bytes(b),
        // not a bundle (a development build): the program alone
        _ => std::fs::metadata(&exe).map_or(0, |m| m.len()),
    }
}

/// Fetch pack `id` on a background thread (resuming what an earlier try left).
#[cfg(not(target_arch = "wasm32"))]
pub fn start(id: &str) -> Result<(), String> {
    let pack = pack(id).ok_or("no such model")?;
    if matches!(state(id), State::Running { .. }) {
        return Ok(());
    }
    let dir = pack.folder().ok_or("this computer has no folder for the app's models")?;
    let total = pack.bytes();
    let job = Job { id: pack.id, state: Arc::new(Mutex::new(State::Running { done: 0, total })), cancel: Arc::new(AtomicBool::new(false)) };
    let (state, cancel) = (job.state.clone(), job.cancel.clone());
    {
        let mut jobs = JOBS.lock().unwrap_or_else(PoisonError::into_inner);
        jobs.retain(|j| j.id != pack.id);
        jobs.push(job);
    }
    let set = move |s: State| *state.lock().unwrap_or_else(PoisonError::into_inner) = s;
    std::thread::Builder::new()
        .name("classic-model-download".into())
        .spawn(move || {
            let mut before = 0u64;
            for f in pack.files {
                let folder = dir.join(f.folder);
                if let Err(e) = std::fs::create_dir_all(&folder) {
                    return set(State::Failed(format!("couldn't make {}: {e}", folder.display())));
                }
                let spec = lightcraft_fetch::FileSpec { name: f.name, size: Some(f.size), sha256: f.sha256, max: f.size };
                let got = lightcraft_fetch::download_url(&spec, f.url, &folder, &lightcraft_fetch::Options::default(), &cancel, &mut |p| {
                    set(State::Running { done: before + p.done.min(f.size), total });
                });
                match got {
                    Ok(()) => before += f.size,
                    Err(lightcraft_fetch::DownloadError::Cancelled) => return set(State::Idle),
                    Err(e) => return set(State::Failed(e.to_string())),
                }
            }
            // a Core ML package compiled for an earlier copy of the model is made again
            let _ = std::fs::remove_dir_all(dir.join("DepthAnythingV2SmallF16.mlmodelc"));
            let _ = std::fs::remove_dir_all(dir.join("compiled"));
            // the licences that travel with the weights
            if let Some(text) = pack.notice
                && let Err(e) = std::fs::write(dir.join("NOTICE.txt"), text)
            {
                return set(State::Failed(format!("couldn't write the licence notice in {}: {e}", dir.display())));
            }
            set(State::Idle);
        })
        .map(|_| ())
        .map_err(|e| format!("couldn't start the download: {e}"))
}

#[cfg(target_arch = "wasm32")]
pub fn start(_id: &str) -> Result<(), String> {
    Err("models can't be fetched here".into())
}

