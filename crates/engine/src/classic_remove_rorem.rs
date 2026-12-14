//! LightCraft Classic: the RORem fill engine for generative Remove, the generative tier above LaMa. RORem is an SDXL
//! inpainting model trained for object removal; the `generate` model pack (`classic_models`) holds it as a 4-bit
//! GGUF UNet with the SDXL inpainting VAE and text encoders, and `lcc-generate` (stable-diffusion.cpp's command-line
//! program, MIT) runs it. It sits behind the same [`Inpainter`] as LaMa and the built-in fill.
//!
//! RORem is registered as [`ROREM`] the first time an engine is looked up ([`register`]). It can run when the helper
//! is there (`LIGHTCRAFT_GENERATE_HELPER`, else `lcc-generate` next to the app) and every model file is there at its
//! pinned size (`LIGHTCRAFT_GENERATE_MODEL_DIR`, a folder holding the pack's files for testing without installing it,
//! else the installed pack). Otherwise looking it up says why, and Remove uses the next engine.
//!
//! A Generate is one helper run: the context box goes in as an 8-bit PNG (the model domain's values as sRGB code
//! values, like LaMa's), fitted into a square of [`working_size`] with mirror padding (`classic_remove_helper::plan`),
//! with a mask PNG (white = fill) grown by about a tenth of the hole ([`grow_radius`]): RORem leaves a ghost of the
//! object's edge with a tight mask. The helper makes every variation in that one run (`--batch-count`), seeded from
//! the batch's first seed: stable-diffusion.cpp gives image `k` the seed `s + k`, so the variations differ and a
//! batch is made again exactly from its first seed ([`sd_seed`]). The answers are scaled back onto the context box;
//! the composite still uses only the spot's own hole and feather, so the grown mask never reaches past it.
//!
//! The run is polled every [`POLL`]: a cancel kills the helper and waits for it, and so does [`TIMEOUT`]. Its step
//! lines give the progress. Its files live in a folder of their own that goes when the fill ends, however it ends;
//! folders left by an app that was killed mid-run are deleted when RORem is registered ([`sweep_scratch`]).
//!
//! Only one helper runs at a time in the app ([`TURN`]): each loads its own copy of the 3.8 GB weights and several GB
//! of working memory, so a second Generate waits for the first (saying so in its Activity row, and still cancellable).

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use lightcraft_develop::GenModelPin;

use crate::classic_remove::{FillInput, Inpainter, ModelImage, ROREM};
use crate::classic_remove_helper as helper;

/// The pack the model comes from.
const PACK: &str = "generate";
/// What is saved with a spot filled by it: the model, its quantization and the runtime's release; the UNet's
/// SHA-256 names the weights exactly.
const VERSION: &str = "rorem-mixed-q4k-sdcpp-999f489";
const UNET_SHA256: &str = "f62820f13a14485c50fe03daf5ce29ad5bf14b82d0d508764eee9b50fb5a5f2c";
/// [`GenModelPin::version`] of fills made with the files in `LIGHTCRAFT_GENERATE_MODEL_DIR`.
pub const OVERRIDE_VERSION: &str = "test-override (LIGHTCRAFT_GENERATE_MODEL_DIR)";

/// The pack's files as the helper is given them.
pub const UNET: &str = "rorem-mixed-unet-q4_K.gguf";
pub const MARKER: &str = "sdxl-version-marker.safetensors";
pub const VAE: &str = "vae.fp16.safetensors";
pub const CLIP_L: &str = "clip_l.fp16.safetensors";
pub const CLIP_G: &str = "clip_g.fp16.safetensors";

/// RORem's authors' prompts and settings (guidance 1, strength 0.99, 20 Euler steps).
const PROMPT: &str = "4K, high quality, masterpiece, Highly detailed, Sharp focus, Professional, photorealistic, realistic";
const NEGATIVE: &str = "low quality, worst, bad proportions, blurry, extra finger, Deformed, disfigured, unclear background";
const STEPS: u32 = 20;

/// The two sizes RORem-mixed was trained at; the small one serves context boxes up to [`SMALL_UP_TO`] pixels.
pub const SMALL: usize = 512;
pub const LARGE: usize = 1024;
const SMALL_UP_TO: usize = 640;
/// The mask grows by this share of the hole's longer side, and at least [`MIN_GROW`] pixels (working size).
const GROW_SHARE: f64 = 0.10;
pub const MIN_GROW: usize = 8;

/// How long one Generate may take before the helper is stopped.
pub const TIMEOUT: Duration = Duration::from_secs(600);
/// How often a run checks for a cancel.
pub const POLL: Duration = Duration::from_millis(100);
/// Lines of the helper's output kept for an error message.
const LOG_LINES: usize = 4;

/// What the Activity row says while a Generate waits for another one's helper to finish.
pub const WAITING: &str = "Waiting for another Generate to finish";
/// The process-wide turn to run the helper: one RORem run at a time.
pub static TURN: Mutex<()> = Mutex::new(());
/// The start of the name of a fill's scratch folder (`lcc-generate-<pid>-…`).
const SCRATCH_PREFIX: &str = "lcc-generate-";

/// Make RORem available to generative Remove (once, before engines are looked up), and delete the scratch folders
/// a killed app left behind.
pub fn register() {
    sweep_scratch(&std::env::temp_dir());
    crate::classic_remove::register_engine(ROREM, provider);
}

/// Delete the fill folders in `root` (`lcc-generate-<pid>-…`) whose process is gone: an app killed mid-Generate
/// leaves its crop of the photo there. Returns how many went.
pub fn sweep_scratch(root: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else { return 0 };
    let me = std::process::id();
    let mut n = 0;
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.strip_prefix(SCRATCH_PREFIX)).and_then(|r| r.split('-').next()).and_then(|p| p.parse::<u32>().ok())
        else {
            continue;
        };
        if pid != me && !process_alive(pid) && e.file_type().is_ok_and(|t| t.is_dir()) && std::fs::remove_dir_all(e.path()).is_ok() {
            n += 1;
        }
    }
    n
}

/// Whether process `pid` is running (asked with `kill -0`; a process that can't be asked counts as running).
fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // (kill -0 fails for a process that is gone; for one of another user's it fails too, but the folder
        // then isn't ours to delete either, and remove_dir_all fails on it)
        Command::new("kill").args(["-0", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status().map_or(true, |s| s.success())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

/// The turn to run the helper in `turn`, once the run before it ends; while it waits, `note` says so once and a
/// cancel ends the wait.
fn wait_turn<'t>(turn: &'t Mutex<()>, cancelled: &(dyn Fn() -> bool + Sync), note: &(dyn Fn(&str) + Sync)) -> Result<MutexGuard<'t, ()>, String> {
    let mut told = false;
    let guard = loop {
        match turn.try_lock() {
            Ok(g) => break g,
            Err(TryLockError::Poisoned(e)) => break e.into_inner(),
            Err(TryLockError::WouldBlock) => {}
        }
        if cancelled() {
            return Err("cancelled".into());
        }
        if !told {
            note(WAITING);
            told = true;
        }
        std::thread::sleep(POLL);
    };
    if told {
        // (back to what the row said before)
        note("");
    }
    Ok(guard)
}

/// The helper's path: `LIGHTCRAFT_GENERATE_HELPER`, else `lcc-generate` next to this binary; or why there is none.
pub fn helper_path() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("LIGHTCRAFT_GENERATE_HELPER").map(PathBuf::from) {
        return if p.is_file() { Ok(p) } else { Err(format!("LIGHTCRAFT_GENERATE_HELPER names no file ({})", p.display())) };
    }
    let p = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("lcc-generate")));
    match p {
        Some(p) if p.is_file() => Ok(p),
        _ => Err("The generative helper (lcc-generate) isn't next to the app, so RORem can't run".into()),
    }
}

/// The folder with the model files and whether it came from `LIGHTCRAFT_GENERATE_MODEL_DIR`; or why there is none.
pub fn model_dir() -> Result<(PathBuf, bool), String> {
    let pack = crate::classic_models::pack(PACK).ok_or("The Generative Remove pack isn't known to this build")?;
    if let Some(d) = std::env::var_os("LIGHTCRAFT_GENERATE_MODEL_DIR").map(PathBuf::from) {
        return check_files(&d, pack).map(|()| (d, true)).map_err(|e| format!("LIGHTCRAFT_GENERATE_MODEL_DIR: {e}"));
    }
    if !pack.installed() {
        return Err("The Generative Remove (RORem) model pack isn't installed".into());
    }
    pack.folder().map(|d| (d, false)).ok_or_else(|| "this computer has no folder for the app's models".into())
}

/// Whether every file of `pack` is in `dir` at its size, or the first that isn't.
pub fn check_files(dir: &Path, pack: &crate::classic_models::Pack) -> Result<(), String> {
    for f in pack.files {
        let p = dir.join(f.folder).join(f.name);
        match std::fs::metadata(&p) {
            Ok(m) if m.len() == f.size => {}
            Ok(m) => return Err(format!("{} is {} bytes, not {}", f.name, m.len(), f.size)),
            Err(_) => return Err(format!("{} isn't in {}", f.name, dir.display())),
        }
    }
    Ok(())
}

/// RORem, ready to run, or why it can't: what [`register`] hands the engine registry.
fn provider() -> Result<Arc<dyn Inpainter>, String> {
    let (models, overridden) = model_dir()?;
    let helper = helper_path()?;
    Ok(Arc::new(Rorem::new(helper, models, overridden)))
}

/// What fills made with RORem record as their model: the pinned pack's version and UNet hash; with
/// `LIGHTCRAFT_GENERATE_MODEL_DIR` (`overridden`) files that may be any build, so no hash is claimed.
pub fn model_pin(overridden: bool) -> GenModelPin {
    if overridden {
        GenModelPin { pack: PACK.into(), version: OVERRIDE_VERSION.into(), sha256: String::new() }
    } else {
        GenModelPin { pack: PACK.into(), version: VERSION.into(), sha256: UNET_SHA256.into() }
    }
}

/// The square side the model works at for a `w x h` context crop (the crop is already scaled to at most
/// [`LARGE`]): [`SMALL`] for a small one, else [`LARGE`].
pub fn working_size(w: usize, h: usize) -> usize {
    if w.max(h) <= SMALL_UP_TO { SMALL } else { LARGE }
}

/// How far the mask grows past `mask`'s pixels (`side` wide): a tenth of its longer side, at least [`MIN_GROW`].
pub fn grow_radius(mask: &[bool], side: usize) -> usize {
    let extent = helper::hole_bounds(mask, side).map_or(0, |[x0, y0, x1, y1]| (x1 - x0).max(y1 - y0));
    ((extent as f64 * GROW_SHARE).round() as usize).max(MIN_GROW)
}

/// The seed stable-diffusion.cpp is given for a batch whose first seed is `seed` (it takes a non-negative 64-bit
/// number and gives image `k` the seed `s + k`).
pub fn sd_seed(seed: u64) -> i64 {
    (seed & i64::MAX as u64) as i64
}

/// `fi` laid out on a `side x side` square: the plan, the picture (its hole not blanked: the model masks its own
/// condition) and the mask, grown by [`grow_radius`]. The square's padding mirrors the picture, object and all, so the
/// mask covers the padding that mirrors the hole too: the model never sees an unmasked copy of what it removes.
pub fn layout(fi: &helper::FillInput<'_>, side: usize) -> Result<(helper::Plan, helper::Picture, Vec<bool>), String> {
    let bounds = helper::hole_bounds(fi.hole, fi.width).ok_or("there is nothing to fill")?;
    let plan = helper::plan(fi.width, fi.height, bounds, side, side, 0);
    let none = vec![false; fi.width * fi.height];
    let (picture, _) = helper::to_model(&helper::FillInput { hole: &none, ..*fi }, &plan, side, side);
    // (grown by the helper's own margin already)
    let (_, mut mask) = helper::to_model(fi, &plan, side, side);
    let [ox, oy, cw, ch] = plan.content;
    let inside: Vec<bool> = (0..side * side).map(|i| (ox..ox + cw).contains(&(i % side)) && (oy..oy + ch).contains(&(i / side))).collect();
    // (the same reflection the picture's padding got)
    let mut mirrored: Vec<f32> = mask.iter().map(|m| if *m { 1.0 } else { 0.0 }).collect();
    helper::mirror_fill(&mut mirrored, side, side, 1, &inside);
    for ((m, v), inside) in mask.iter_mut().zip(&mirrored).zip(&inside) {
        *m |= !*inside && *v > 0.5;
    }
    let more = grow_radius(&mask, side).saturating_sub(helper::HOLE_GROW);
    helper::grow(&mut mask, side, side, more);
    Ok((plan, picture, mask))
}

/// The helper's arguments: the model files in `models`, the picture and mask, a `side x side` run of `count`
/// variations from seed `seed`, written to `output` (a `%d` pattern).
pub fn arguments(models: &Path, image: &Path, mask: &Path, output: &Path, side: usize, seed: i64, count: usize) -> Vec<OsString> {
    let file = |n: &str| models.join(n).into_os_string();
    let pairs: [(&str, OsString); 18] = [
        ("-m", file(MARKER)),
        ("--diffusion-model", file(UNET)),
        ("--vae", file(VAE)),
        ("--clip_l", file(CLIP_L)),
        ("--clip_g", file(CLIP_G)),
        ("--init-img", image.into()),
        ("--mask", mask.into()),
        ("-p", PROMPT.into()),
        ("-n", NEGATIVE.into()),
        ("-W", side.to_string().into()),
        ("-H", side.to_string().into()),
        ("--steps", STEPS.to_string().into()),
        ("--cfg-scale", "1".into()),
        ("--strength", "0.99".into()),
        ("--sampling-method", "euler".into()),
        ("-s", seed.to_string().into()),
        ("-b", count.to_string().into()),
        ("-o", output.into()),
    ];
    pairs.into_iter().flat_map(|(k, v)| [OsString::from(k), v]).collect()
}

/// The file the helper writes variation `k` to, for the output pattern `<dir>/out_%d.png`.
fn output_file(dir: &Path, k: usize) -> PathBuf {
    dir.join(format!("out_{k}.png"))
}

/// `pic` as an 8-bit RGB PNG (its values as sRGB code values).
pub fn write_picture(path: &Path, pic: &helper::Picture) -> Result<(), String> {
    let bytes: Vec<u8> = pic.rgb.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
    write_png(path, pic.width, pic.height, 3, &bytes)
}

/// `mask` (`side` wide) as an 8-bit grey PNG, white where the model fills.
pub fn write_mask(path: &Path, mask: &[bool], side: usize) -> Result<(), String> {
    let bytes: Vec<u8> = mask.iter().map(|m| if *m { 255 } else { 0 }).collect();
    write_png(path, side, mask.len() / side.max(1), 1, &bytes)
}

fn write_png(path: &Path, w: usize, h: usize, channels: u8, bytes: &[u8]) -> Result<(), String> {
    use lightcraft_codecs::{EncodeImage, Samples, encode_png};
    let png = encode_png(&EncodeImage::new(w as u32, h as u32, channels, Samples::U8(bytes)), &Default::default())
        .map_err(|e| format!("couldn't encode {}: {e}", path.display()))?;
    std::fs::write(path, png).map_err(|e| format!("couldn't write {}: {e}", path.display()))
}

/// A PNG the helper wrote, as sRGB code values in 0..1.
pub fn read_picture(path: &Path) -> Result<helper::Picture, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("the helper wrote no {} ({e})", path.display()))?;
    let decoded = lightcraft_codecs::decode(&bytes, Default::default()).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    let srgb = decoded.to_srgb8();
    let rgb = srgb.data.iter().flat_map(|p| [p[0], p[1], p[2]]).map(|v| f32::from(v) / 255.0).collect();
    Ok(helper::Picture { width: srgb.width, height: srgb.height, rgb })
}

/// How far a run is, from the helper's output: each image starts with a `sampling started … steps=N` line and its
/// steps show as `| k/N - 1.2it/s` bar updates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    images: u64,
    step: u64,
    steps: u64,
}

impl Progress {
    /// Take one line (or bar update) of the helper's output for a run of `count` images; `(done, total)` steps
    /// when it moved.
    pub fn feed(&mut self, line: &str, count: u64) -> Option<(u64, u64)> {
        if line.contains("sampling started") {
            self.images += 1;
            self.step = 0;
            if let Some(n) = line.split("steps=").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).and_then(|n| n.parse().ok()) {
                self.steps = n;
            }
        } else if line.contains("it/s") || line.contains("s/it") {
            let fraction = line.rsplit('|').next()?.split_whitespace().next()?;
            let (k, n) = fraction.split_once('/')?;
            (self.step, self.steps) = (k.parse().ok()?, n.parse().ok()?);
        } else {
            return None;
        }
        let total = self.steps.max(1) * count.max(1);
        Some(((self.images.saturating_sub(1) * self.steps.max(1) + self.step).min(total), total))
    }
}

/// The helper's process, killed and waited for when dropped before it exits: never left running or a zombie.
struct Running(Child);

impl Running {
    fn stop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A folder of a fill's files, deleted with everything in it when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(root: &Path) -> Result<Scratch, String> {
        static N: AtomicU64 = AtomicU64::new(0);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = root.join(format!("{SCRATCH_PREFIX}{}-{}-{now}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(root).and_then(|()| std::fs::create_dir(&dir)).map_err(|e| format!("couldn't make {}: {e}", dir.display()))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Sends the lines (and `\r` bar updates) of `r` to `tx` until it ends.
fn pump(mut r: impl Read, tx: &mpsc::Sender<String>) {
    let mut buf = [0u8; 4096];
    let mut line = Vec::new();
    loop {
        let n = match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &b in &buf[..n] {
            if b == b'\n' || b == b'\r' {
                if !line.is_empty() {
                    let _ = tx.send(String::from_utf8_lossy(&line).into_owned());
                    line.clear();
                }
            } else {
                line.push(b);
            }
        }
    }
    if !line.is_empty() {
        let _ = tx.send(String::from_utf8_lossy(&line).into_owned());
    }
}

/// The RORem engine: one helper run per Generate, every variation in it.
pub struct Rorem {
    helper: PathBuf,
    models: PathBuf,
    /// The files came from `LIGHTCRAFT_GENERATE_MODEL_DIR`, not the installed pack ([`model_pin`]).
    overridden: bool,
    /// Where each fill's folder of files is made.
    scratch: PathBuf,
    timeout: Duration,
    /// Taken while the helper runs ([`TURN`]).
    turn: &'static Mutex<()>,
}

impl Rorem {
    pub fn new(helper: PathBuf, models: PathBuf, overridden: bool) -> Rorem {
        Rorem { helper, models, overridden, scratch: std::env::temp_dir(), timeout: TIMEOUT, turn: &TURN }
    }

    /// The same, taking turns on `turn` instead of the app's [`TURN`] (tests).
    pub fn with_turn(mut self, turn: &'static Mutex<()>) -> Rorem {
        self.turn = turn;
        self
    }

    /// The same with its scratch folder and time limit set (tests).
    pub fn with_limits(mut self, scratch: PathBuf, timeout: Duration) -> Rorem {
        (self.scratch, self.timeout) = (scratch, timeout);
        self
    }

    /// Runs the helper with `args` until it exits, is cancelled or runs out of time; its progress for a run of
    /// `count` images goes to `progress`.
    fn run_helper(
        &self,
        args: &[OsString],
        count: u64,
        cancelled: &(dyn Fn() -> bool + Sync),
        progress: &(dyn Fn(u64, u64) + Sync),
    ) -> Result<(), String> {
        let child = Command::new(&self.helper)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("couldn't start {}: {e}", self.helper.display()))?;
        let mut child = Running(child);
        let (tx, rx) = mpsc::channel();
        let mut readers = Vec::new();
        if let Some(out) = child.0.stdout.take() {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || pump(out, &tx)));
        }
        if let Some(err) = child.0.stderr.take() {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || pump(err, &tx)));
        }
        drop(tx);
        let mut state = Progress::default();
        let mut log: std::collections::VecDeque<String> = std::collections::VecDeque::new();
        let mut take = |line: String| match state.feed(&line, count) {
            Some((done, total)) => progress(done, total),
            None if !line.trim().is_empty() && !line.contains('|') => {
                log.push_back(line.trim().to_string());
                if log.len() > LOG_LINES {
                    log.pop_front();
                }
            }
            None => {}
        };
        let started = Instant::now();
        let status = loop {
            match rx.recv_timeout(POLL) {
                Ok(line) => take(line),
                Err(RecvTimeoutError::Timeout) => {}
                // (both pipes closed: the helper is ending)
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(POLL),
            }
            if cancelled() {
                child.stop();
                break Err("cancelled".to_string());
            }
            if started.elapsed() > self.timeout {
                child.stop();
                break Err(format!("it took longer than {} s", self.timeout.as_secs_f32().round()));
            }
            match child.0.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {}
                Err(e) => {
                    child.stop();
                    break Err(format!("couldn't follow the helper: {e}"));
                }
            }
        };
        // the pipes close with the process, so the readers end
        for r in readers {
            let _ = r.join();
        }
        for line in rx.try_iter() {
            take(line);
        }
        match status? {
            s if s.success() => Ok(()),
            s => {
                let said: Vec<String> = log.into_iter().collect();
                let said = said.join(" / ");
                let said: String = said.chars().take(300).collect();
                Err(if said.is_empty() { format!("the helper stopped ({s})") } else { format!("the helper stopped ({s}): {said}") })
            }
        }
    }
}

impl Inpainter for Rorem {
    fn engine(&self) -> &str {
        ROREM
    }

    fn model(&self) -> Option<GenModelPin> {
        Some(model_pin(self.overridden))
    }

    fn working_edge(&self) -> usize {
        LARGE
    }

    fn fill(&self, input: &FillInput<'_>, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Vec<ModelImage>, String> {
        let ModelImage { w, h, rgb } = input.image;
        let count = input.seeds.len();
        if count == 0 {
            return Ok(Vec::new());
        }
        let flat: Vec<f32> = rgb.iter().flatten().copied().collect();
        if flat.len() != w * h * 3 || input.hole.len() != w * h || input.valid.len() != w * h {
            return Err("the crop, its hole and its valid area aren't the same size".into());
        }
        // context that isn't really there is made too, not read
        let hole: Vec<bool> = input.hole.iter().zip(input.valid).map(|(h, v)| *h || !*v).collect();
        let fi = helper::FillInput { width: *w, height: *h, rgb: &flat, hole: &hole, valid: Some(input.valid) };
        let side = working_size(*w, *h);
        let (plan, picture, mask) = layout(&fi, side)?;
        // one run at a time; nothing is written while this one waits
        let _turn = wait_turn(self.turn, cancelled, input.note)?;
        (input.progress)(0, 0);
        let dir = Scratch::new(&self.scratch)?;
        let (image_png, mask_png) = (dir.0.join("in.png"), dir.0.join("mask.png"));
        write_picture(&image_png, &picture)?;
        write_mask(&mask_png, &mask, side)?;
        let args = arguments(&self.models, &image_png, &mask_png, &dir.0.join("out_%d.png"), side, sd_seed(input.seeds[0]), count);
        self.run_helper(&args, count as u64, cancelled, input.progress)?;
        (0..count)
            .map(|k| {
                let out = read_picture(&output_file(&dir.0, k))?;
                if (out.width, out.height) != (side, side) {
                    return Err(format!("the helper gave back a {}x{} picture for a {side}x{side} run", out.width, out.height));
                }
                let back = helper::from_model(&fi, &plan, &out).map_err(|e| e.to_string())?;
                Ok(ModelImage { w: *w, h: *h, rgb: back.rgb.as_chunks::<3>().0.to_vec() })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder for one test, gone when it ends.
    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("lc-rorem-test-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn value_of<'a>(args: &'a [OsString], flag: &str) -> Option<&'a OsString> {
        args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1))
    }

    #[test]
    fn arguments_name_every_model_file_and_carry_the_run() {
        let models = Path::new("/m");
        let args = arguments(models, Path::new("/t/in.png"), Path::new("/t/mask.png"), Path::new("/t/out_%d.png"), 1024, 77, 3);
        for (flag, file) in [("-m", MARKER), ("--diffusion-model", UNET), ("--vae", VAE), ("--clip_l", CLIP_L), ("--clip_g", CLIP_G)] {
            assert_eq!(value_of(&args, flag), Some(&models.join(file).into_os_string()), "{flag}");
        }
        let v = |f: &str| value_of(&args, f).and_then(|v| v.to_str()).unwrap_or_default().to_string();
        assert_eq!((v("-W"), v("-H"), v("-s"), v("-b")), ("1024".into(), "1024".into(), "77".into(), "3".into()));
        assert_eq!((v("--init-img"), v("--mask"), v("-o")), ("/t/in.png".into(), "/t/mask.png".into(), "/t/out_%d.png".into()));
        assert_eq!(args.len() % 2, 0, "every flag has its value");
    }

    #[test]
    fn seeds_given_to_the_helper_are_never_negative() {
        // (a negative seed asks the helper for a random one, and the batch couldn't be made again)
        for s in [0, 1, u64::MAX, 1 << 63, (1 << 63) - 1] {
            assert!(sd_seed(s) >= 0);
        }
        assert_ne!(sd_seed(5), sd_seed(6));
    }

    #[test]
    fn small_context_boxes_run_small_and_larger_ones_large() {
        assert_eq!(working_size(512, 300), SMALL);
        assert_eq!(working_size(640, 640), SMALL);
        assert_eq!(working_size(641, 200), LARGE);
        assert_eq!(working_size(1024, 900), LARGE);
    }

    /// A `w x h` crop with a `r`-radius disc hole in the middle.
    fn crop(w: usize, h: usize, r: f64) -> (Vec<f32>, Vec<bool>) {
        let rgb = (0..w * h).flat_map(|i| [(i % w) as f32 / w as f32, 0.5, 0.3]).collect();
        let hole = (0..w * h).map(|i| ((i % w) as f64 - w as f64 / 2.0).hypot((i / w) as f64 - h as f64 / 2.0) < r).collect();
        (rgb, hole)
    }

    /// How far `mask` reaches past `hole`'s bounds once both are on the square (in model pixels).
    fn reach(fi: &helper::FillInput<'_>, side: usize) -> (usize, usize, Vec<bool>) {
        let (plan, picture, mask) = layout(fi, side).unwrap();
        assert_eq!(picture.rgb.len(), side * side * 3);
        let tight = helper::to_model(fi, &plan, side, side).1;
        let [tx0, _, tx1, _] = helper::hole_bounds(&tight, side).unwrap();
        let [mx0, _, mx1, _] = helper::hole_bounds(&mask, side).unwrap();
        (tx0 - mx0, mx1 - tx1, mask)
    }

    #[test]
    fn the_mask_grows_by_a_tenth_of_the_hole_and_never_less_than_the_minimum() {
        let side = SMALL;
        for r in [6.0, 120.0] {
            let (rgb, hole) = crop(side, side, r);
            let fi = helper::FillInput { width: side, height: side, rgb: &rgb, hole: &hole, valid: None };
            let (left, right, mask) = reach(&fi, side);
            // past the helper's own margin, by at least a tenth of the hole's width or the minimum
            let want = ((2.0 * r * GROW_SHARE).round() as usize).max(MIN_GROW).saturating_sub(helper::HOLE_GROW);
            assert!(left >= want && right >= want, "r {r}: grew {left}/{right}, want {want}");
            assert!(hole.iter().zip(&mask).all(|(h, m)| !*h || *m), "the mask covers the hole");
        }
        // a big hole grows further than a small one
        assert!(grow_radius(&crop(side, side, 120.0).1, side) > grow_radius(&crop(side, side, 6.0).1, side));
    }

    #[test]
    fn the_picture_goes_to_the_helper_unblanked() {
        let (rgb, hole) = crop(SMALL, SMALL, 40.0);
        let fi = helper::FillInput { width: SMALL, height: SMALL, rgb: &rgb, hole: &hole, valid: None };
        let (_, picture, _) = layout(&fi, SMALL).unwrap();
        let i = hole.iter().position(|h| *h).unwrap();
        assert!(picture.rgb[i * 3 + 1] > 0.4, "the hole keeps its pixels: the model masks its own condition");
    }

    #[test]
    fn padding_that_mirrors_the_object_is_masked_too() {
        // a wide crop with a red object against its bottom edge: the square's padding below mirrors it
        let (w, h) = (300, 60);
        let hole: Vec<bool> = (0..w * h).map(|i| ((i % w) as f64 - 150.0).hypot((i / w) as f64 - 52.0) < 8.0).collect();
        let rgb: Vec<f32> = hole.iter().flat_map(|o| if *o { [1.0, 0.0, 0.0] } else { [0.0, 0.6, 0.2] }).collect();
        let fi = helper::FillInput { width: w, height: h, rgb: &rgb, hole: &hole, valid: None };
        let (plan, picture, mask) = layout(&fi, SMALL).unwrap();
        let [ox, oy, cw, ch] = plan.content;
        assert!(cw < SMALL || ch < SMALL, "the crop leaves padding: {:?}", plan.content);
        let red = |i: usize| picture.rgb[i * 3] > 0.3;
        let outside = |i: usize| !((ox..ox + cw).contains(&(i % SMALL)) && (oy..oy + ch).contains(&(i / SMALL)));
        assert!((0..SMALL * SMALL).any(|i| red(i) && outside(i)), "the padding holds a mirrored copy of the object");
        let shown: Vec<usize> = (0..SMALL * SMALL).filter(|&i| red(i) && !mask[i]).collect();
        assert!(shown.is_empty(), "no unmasked pixel shows the object: {} do, e.g. {:?}", shown.len(), shown.first());
    }

    #[test]
    fn pictures_survive_the_png_round_trip() {
        let d = Dir::new("png");
        let pic = helper::Picture { width: 4, height: 2, rgb: (0..24).map(|i| i as f32 / 23.0).collect() };
        write_picture(&d.0.join("p.png"), &pic).unwrap();
        let back = read_picture(&d.0.join("p.png")).unwrap();
        assert_eq!((back.width, back.height), (4, 2));
        assert!(back.rgb.iter().zip(&pic.rgb).all(|(a, b)| (a - b).abs() <= 0.5 / 255.0 + 1e-6), "{:?}", back.rgb);
        write_mask(&d.0.join("m.png"), &[true, false, false, true], 2).unwrap();
        let m = read_picture(&d.0.join("m.png")).unwrap();
        assert_eq!((m.rgb[0], m.rgb[3]), (1.0, 0.0), "white fills, black keeps");
    }

    #[test]
    fn progress_follows_the_step_lines_of_every_image() {
        let lines = [
            "[I] loading 108/248 tensors from vae.fp16.safetensors --- model_loader.cpp:1226",
            "  |####          |   7/108 -   0.00MB/s",
            "[I] sampling started: method=euler, steps=4 --- sampling.cpp:59",
            "  |=====>        | 1/4 -   1.44it/s\u{1b}[K",
            "  |==========>   | 4/4 -   4.14it/s\u{1b}[K",
            "[I] sampling started: method=euler, steps=4 --- sampling.cpp:59",
            "  |=====>        | 2/4 -   3.95s/it\u{1b}[K",
        ];
        let mut p = Progress::default();
        let seen: Vec<(u64, u64)> = lines.iter().filter_map(|l| p.feed(l, 2)).collect();
        assert!(seen.iter().all(|(_, t)| *t == 8), "{seen:?}");
        assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0), "never goes back: {seen:?}");
        assert_eq!(seen.last(), Some(&(6, 8)));
        assert_eq!(Progress::default().feed("[I] loading tensors completed", 3), None);
    }

    #[test]
    fn a_folder_without_every_file_at_its_size_is_refused() {
        let d = Dir::new("files");
        let pack = crate::classic_models::pack(PACK).unwrap();
        assert!(check_files(&d.0, pack).unwrap_err().contains("isn't in"));
        for f in pack.files {
            std::fs::write(d.0.join(f.name), b"short").unwrap();
        }
        assert!(check_files(&d.0, pack).unwrap_err().contains("bytes, not"));
    }

    #[test]
    fn the_pack_pins_every_file_the_engine_reads() {
        let pack = crate::classic_models::pack(PACK).unwrap();
        let names: Vec<&str> = pack.files.iter().map(|f| f.name).collect();
        for n in [UNET, MARKER, VAE, CLIP_L, CLIP_G] {
            assert!(names.contains(&n), "{n} is in the pack");
        }
        for f in pack.files {
            assert!(f.sha256.is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())), "{} is hashed", f.name);
            // a revision, not a branch: the hashes can't change under it
            let rev = f.url.split("/resolve/").nth(1).and_then(|r| r.split('/').next()).unwrap_or_default();
            assert!(rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()), "{} is pinned: {}", f.name, f.url);
            assert!(f.folder.is_empty(), "flat in the pack's folder");
        }
        let unet = pack.files.iter().find(|f| f.name == UNET).and_then(|f| f.sha256);
        assert_eq!(unet, Some(UNET_SHA256), "fills pin the UNet the pack fetches");
        assert!((3_700_000_000..3_950_000_000).contains(&pack.bytes()), "about 3.83 GB: {}", pack.bytes());
        assert!(pack.notice.is_some_and(|n| n.contains("Apache") && n.contains("RAIL++-M") && n.contains("MIT") && n.contains("openrail++")));
        assert!(pack.notice.is_some_and(|n| n.contains(crate::classic_models::GENERATE_LICENCE_URL)), "the notice links the licence the app shows");
        assert!(pack.terms.contains(crate::classic_models::GENERATE_LICENCE_URL), "the Setup card links it before the download");
    }

    #[cfg(unix)]
    mod helper_process {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        /// A shell script standing in for the helper.
        fn script(dir: &Path, body: &str) -> PathBuf {
            let p = dir.join("fake-generate.sh");
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        }

        /// A 160x120 model-domain crop with a disc hole.
        fn input_parts() -> (ModelImage, Vec<bool>, Vec<bool>) {
            let (w, h) = (160, 120);
            let (rgb, hole) = crop(w, h, 12.0);
            (ModelImage { w, h, rgb: rgb.as_chunks::<3>().0.to_vec() }, hole, vec![true; w * h])
        }

        fn engine(d: &Dir, helper: PathBuf, timeout: Duration) -> Rorem {
            let scratch = d.0.join("scratch");
            // (a turn of its own, so tests running at once don't wait for each other)
            Rorem::new(helper, d.0.join("models"), true).with_limits(scratch, timeout).with_turn(Box::leak(Box::new(Mutex::new(()))))
        }

        fn scratch_is_empty(d: &Dir) -> bool {
            std::fs::read_dir(d.0.join("scratch")).map_or(true, |mut r| r.next().is_none())
        }

        #[test]
        fn a_run_reads_back_one_picture_per_seed_into_the_hole_and_cleans_up() {
            let d = Dir::new("fake-ok");
            // the "model" paints every pixel green
            let green = helper::Picture { width: SMALL, height: SMALL, rgb: [0.0, 1.0, 0.0].repeat(SMALL * SMALL) };
            write_picture(&d.0.join("green.png"), &green).unwrap();
            let body = format!(
                r#"out=""; n=1
while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift;; -b) n="$2"; shift;; esac; shift; done
echo "[I] sampling started: method=euler, steps=2 --- x"
i=0; while [ $i -lt $n ]; do cp "{}" "$(printf "$out" $i)"; i=$((i+1)); done"#,
                d.0.join("green.png").display()
            );
            let e = engine(&d, script(&d.0, &body), TIMEOUT);
            let (image, hole, valid) = input_parts();
            let moved = std::sync::Mutex::new(Vec::new());
            let progress = |a: u64, b: u64| moved.lock().unwrap().push((a, b));
            let input = FillInput { image: &image, hole: &hole, valid: &valid, seeds: &[11, 12, 13], first: 0, progress: &progress, note: &|_| {} };
            let outs = e.fill(&input, &|| false).unwrap();
            assert_eq!(outs.len(), 3);
            for o in &outs {
                assert_eq!((o.w, o.h), (image.w, image.h));
                let i = hole.iter().position(|h| *h).unwrap();
                assert!(o.rgb[i][1] > 0.9 && o.rgb[i][0] < 0.1, "the hole holds the model's answer: {:?}", o.rgb[i]);
            }
            assert!(!moved.lock().unwrap().is_empty(), "its progress was reported");
            assert!(scratch_is_empty(&d), "the fill's files are gone");
        }

        #[test]
        fn a_cancel_kills_the_helper_and_leaves_no_process_behind() {
            let d = Dir::new("fake-cancel");
            let pid_file = d.0.join("pid");
            let e = engine(&d, script(&d.0, &format!("echo $$ > \"{}\"\nexec sleep 30", pid_file.display())), TIMEOUT);
            let (image, hole, valid) = input_parts();
            let start = Instant::now();
            let cancelled = || start.elapsed() > Duration::from_millis(400);
            let input = FillInput { image: &image, hole: &hole, valid: &valid, seeds: &[1, 2, 3], first: 0, progress: &|_, _| {}, note: &|_| {} };
            assert_eq!(e.fill(&input, &cancelled).unwrap_err(), "cancelled");
            assert!(start.elapsed() < Duration::from_secs(5), "stopped promptly: {:?}", start.elapsed());
            let pid = std::fs::read_to_string(&pid_file).unwrap();
            // (a zombie would still answer kill -0)
            let alive = Command::new("kill").args(["-0", pid.trim()]).stderr(Stdio::null()).status().unwrap().success();
            assert!(!alive, "the helper {pid} was killed and waited for");
            assert!(scratch_is_empty(&d));
        }

        #[test]
        fn two_generates_take_turns_and_the_second_says_it_waits() {
            let d = Dir::new("fake-turns");
            // the helper notes when it finds another run of it going
            let busy = d.0.join("busy");
            let overlap = d.0.join("overlap");
            let body = format!(
                "if ! mkdir \"{b}\" 2>/dev/null; then touch \"{o}\"; fi\nsleep 0.4\nrmdir \"{b}\"\nexit 1",
                b = busy.display(),
                o = overlap.display()
            );
            let helper = script(&d.0, &body);
            let turn: &'static Mutex<()> = Box::leak(Box::new(Mutex::new(())));
            let notes = Mutex::new(Vec::<String>::new());
            let start = Instant::now();
            std::thread::scope(|sc| {
                for _ in 0..2 {
                    let e = engine(&d, helper.clone(), TIMEOUT).with_turn(turn);
                    let notes = &notes;
                    sc.spawn(move || {
                        let (image, hole, valid) = input_parts();
                        let note = |t: &str| notes.lock().unwrap().push(t.to_string());
                        let input = FillInput { image: &image, hole: &hole, valid: &valid, seeds: &[1], first: 0, progress: &|_, _| {}, note: &note };
                        assert!(e.fill(&input, &|| false).is_err(), "the fake helper fails");
                    });
                }
            });
            assert!(!overlap.exists(), "the two helpers never ran at once");
            assert!(start.elapsed() >= Duration::from_millis(800), "one after the other: {:?}", start.elapsed());
            assert_eq!(*notes.lock().unwrap(), [WAITING.to_string(), String::new()], "the second said it waited, then stopped saying so");
            assert!(scratch_is_empty(&d));
        }

        #[test]
        fn a_generate_waiting_its_turn_can_be_cancelled() {
            let d = Dir::new("fake-wait-cancel");
            let ran = d.0.join("ran");
            let turn: &'static Mutex<()> = Box::leak(Box::new(Mutex::new(())));
            let e = engine(&d, script(&d.0, &format!("touch \"{}\"", ran.display())), TIMEOUT).with_turn(turn);
            let _held = turn.lock().unwrap();
            let (image, hole, valid) = input_parts();
            let start = Instant::now();
            let waited = std::sync::atomic::AtomicBool::new(false);
            let note = |t: &str| waited.store(waited.load(Ordering::Relaxed) || t == WAITING, Ordering::Relaxed);
            let input = FillInput { image: &image, hole: &hole, valid: &valid, seeds: &[1], first: 0, progress: &|_, _| {}, note: &note };
            assert_eq!(e.fill(&input, &|| start.elapsed() > Duration::from_millis(300)).unwrap_err(), "cancelled");
            assert!(waited.load(Ordering::Relaxed), "it said it was waiting");
            assert!(!ran.exists(), "the helper never started");
            assert!(scratch_is_empty(&d));
        }

        #[test]
        fn scratch_folders_of_gone_processes_are_swept_and_live_ones_kept() {
            let d = Dir::new("sweep");
            // a pid that is gone: a finished child's
            let mut gone = Command::new("true").spawn().unwrap();
            let gone_pid = gone.id();
            gone.wait().unwrap();
            let dead = d.0.join(format!("{SCRATCH_PREFIX}{gone_pid}-0-1"));
            let mine = d.0.join(format!("{SCRATCH_PREFIX}{}-0-1", std::process::id()));
            let other = d.0.join("lcc-remove-something");
            for p in [&dead, &mine, &other] {
                std::fs::create_dir_all(p).unwrap();
                std::fs::write(p.join("in.png"), b"x").unwrap();
            }
            assert_eq!(sweep_scratch(&d.0), 1);
            assert!(!dead.exists(), "the killed app's crop is gone");
            assert!(mine.exists() && other.exists(), "a running app's folder and other names are left alone");
        }

        #[test]
        fn a_helper_that_runs_too_long_is_stopped() {
            let d = Dir::new("fake-slow");
            let e = engine(&d, script(&d.0, "exec sleep 30"), Duration::from_millis(300));
            let (image, hole, valid) = input_parts();
            let input = FillInput { image: &image, hole: &hole, valid: &valid, seeds: &[1], first: 0, progress: &|_, _| {}, note: &|_| {} };
            let start = Instant::now();
            assert!(e.fill(&input, &|| false).unwrap_err().contains("longer"));
            assert!(start.elapsed() < Duration::from_secs(5));
        }

        #[test]
        fn a_failing_helper_says_what_it_said() {
            let d = Dir::new("fake-fail");
            let e = engine(&d, script(&d.0, "echo '[E] failed to load model' >&2\nexit 3"), TIMEOUT);
            let (image, hole, valid) = input_parts();
            let input = FillInput { image: &image, hole: &hole, valid: &valid, seeds: &[1], first: 0, progress: &|_, _| {}, note: &|_| {} };
            let err = e.fill(&input, &|| false).unwrap_err();
            assert!(err.contains("failed to load model"), "{err}");
            assert!(scratch_is_empty(&d));
        }
    }
}
