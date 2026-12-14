//! LightCraft Classic: the client of `lcc-remove`, the helper that runs the Remove tool's fill models on Core ML (the
//! LaMa eraser today; a generative pack later speaks the same protocol with its own engine id and model).
//!
//! The helper (`packaging/macos/remove/lcc-remove.swift`, shipped next to the app's binary like `lcc-vision`) is
//! started on first use and kept running so the model stays loaded. It quits by itself after [`IDLE_MINUTES`] without
//! work, or when the app does (its stdin closes). One request runs at a time; a second caller waits for the first.
//!
//! [`fill`] takes a context crop around the hole in the model's domain (0..1 per channel), fits it into the model's
//! picture (scaled with its aspect kept, the rest mirror-filled), runs the model and scales the answer back onto the
//! crop. LaMa gives the same answer for the same input, so variations differ by a few pixels of context box and by
//! where the padding goes ([`plan`]). [`run`] is the raw call, at the model's own size, for engines that use seeds.
//!
//! The protocol is described at the top of the Swift file; [`encode_request`], [`read_frame`] and [`decode_event`]
//! are its Rust half. Nothing here is `unsafe`, and nothing is sent anywhere: the model runs on this Mac.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The fill engine a Remove spot names, so the result can be told apart and redone with the same engine. The built-in
/// PatchMatch fill (`lightcraft_inpaint`) needs no helper; the others are models `lcc-remove` loads. A later generative
/// pack adds its own id and model path here; the helper's protocol already carries seeds and several results per run.
pub const ENGINE_PATCHMATCH: &str = "builtin.patchmatch";
/// LaMa as a Core ML model (800 x 800, deterministic).
pub const ENGINE_LAMA: &str = "coreml.lama";

/// The protocol version this side speaks (the helper's Hello must match).
pub const PROTOCOL_VERSION: u32 = 1;
/// The largest frame either side sends or accepts.
pub const MAX_FRAME: usize = 64 << 20;
/// The largest picture side a Run or Result may have.
const MAX_SIDE: usize = 8192;
/// The most seeds one Run may carry.
const MAX_SEEDS: usize = 64;
/// The model picture side when the model takes any size (the test engine): LaMa's.
pub const DEFAULT_SIDE: usize = 800;
/// How far the hole is grown in model pixels before the model sees it: removal models expect a little of the
/// surround in the hole, so the edge of the object isn't kept as context.
pub const HOLE_GROW: usize = 8;
/// Minutes without work after which the helper quits (and gives its memory back).
pub const IDLE_MINUTES: u32 = 5;

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// The first load of a model compiles it, which can take a while.
const LOAD_TIMEOUT: Duration = Duration::from_secs(600);
const RUN_TIMEOUT: Duration = Duration::from_secs(300);
/// How long a cancelled run may take to stop before the helper is killed.
const CANCEL_GRACE: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(25);
/// Model pixels the context box moves per variation.
const VARIATION_STEP: f64 = 3.0;
/// Crop pixels kept between the hole and a side a variation trims.
const MIN_MARGIN: usize = 8;

/// The helper's path: `LIGHTCRAFT_REMOVE_HELPER`, else `lcc-remove` next to this binary.
pub fn helper() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LIGHTCRAFT_REMOVE_HELPER").map(PathBuf::from) {
        return p.is_file().then_some(p);
    }
    let p = std::env::current_exe().ok()?.parent()?.join("lcc-remove");
    p.is_file().then_some(p)
}

/// Whether model fills can run here at all (the model itself may still be missing).
pub fn available() -> bool {
    cfg!(target_os = "macos") && helper().is_some()
}

/// Which processors Core ML may use. LaMa's card says it was converted for all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComputeUnits {
    #[default]
    All,
    CpuOnly,
    CpuAndGpu,
    CpuAndNeuralEngine,
}

impl ComputeUnits {
    fn code(self) -> u8 {
        match self {
            ComputeUnits::All => 0,
            ComputeUnits::CpuOnly => 1,
            ComputeUnits::CpuAndGpu => 2,
            ComputeUnits::CpuAndNeuralEngine => 3,
        }
    }
}

/// How picture samples travel: bytes, or half floats (the default: finer than the 8-bit models need, and ready for
/// models that take floats).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    U8,
    F16,
}

impl SampleFormat {
    fn code(self) -> u8 {
        match self {
            SampleFormat::U8 => 0,
            SampleFormat::F16 => 1,
        }
    }
    fn of(code: u8) -> Option<SampleFormat> {
        match code {
            0 => Some(SampleFormat::U8),
            1 => Some(SampleFormat::F16),
            _ => None,
        }
    }
    fn bytes(self) -> usize {
        match self {
            SampleFormat::U8 => 1,
            SampleFormat::F16 => 2,
        }
    }
}

/// An RGB picture: `width * height * 3` interleaved samples in 0..1, top row first.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<f32>,
}

/// What the helper found in a model: the picture size it takes (0 x 0: any) and a description of its inputs and
/// outputs and which ones it uses, for the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    pub width: usize,
    pub height: usize,
    pub description: String,
}

/// A message to the helper.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Load a model (`.mlpackage`, `.mlmodel` or `.mlmodelc`; `builtin:echo` is the helper's test engine).
    Load {
        model: String,
        units: ComputeUnits,
    },
    /// Fill the hole (`width * height`, true = fill) of `picture`, once per seed (once when there are none).
    Run {
        job: u64,
        picture: Picture,
        hole: Vec<bool>,
        seeds: Vec<u64>,
        format: SampleFormat,
    },
    Cancel {
        job: u64,
    },
    Quit,
}

/// A message from the helper.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Hello {
        version: u32,
    },
    Ready(ModelInfo),
    Progress {
        job: u64,
        done: u32,
        total: u32,
    },
    /// The fill for seed `index` of `job`.
    Result {
        job: u64,
        index: u32,
        picture: Picture,
    },
    /// `job` 0: not about a job (a failed Load).
    Error {
        job: u64,
        text: String,
    },
    Done {
        job: u64,
        cancelled: bool,
    },
}

/// What is wrong with a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The stream or message ends early.
    Truncated,
    /// A frame with no body.
    Empty,
    /// A frame longer than [`MAX_FRAME`] (refused before reading it).
    Oversize(usize),
    UnknownTag(u8),
    Malformed(String),
    Io(String),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::Truncated => write!(f, "a message that ends early"),
            FrameError::Empty => write!(f, "an empty message"),
            FrameError::Oversize(n) => write!(f, "a message of {n} bytes, over the {MAX_FRAME}-byte limit"),
            FrameError::UnknownTag(t) => write!(f, "an unknown message 0x{t:02x}"),
            FrameError::Malformed(s) => write!(f, "a malformed message ({s})"),
            FrameError::Io(s) => write!(f, "a read error ({s})"),
        }
    }
}

/// Why a fill didn't happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoveError {
    /// No `lcc-remove` next to the app (or at `LIGHTCRAFT_REMOVE_HELPER`).
    NoHelper,
    Cancelled,
    /// The helper couldn't be started, stopped, took too long, or couldn't load the model.
    Helper(String),
    /// The model ran and failed on this input.
    Model(String),
    /// The helper sent something this side doesn't understand.
    Protocol(String),
    /// The caller's input is unusable (sizes that don't match, an empty hole).
    BadInput(String),
}

impl std::fmt::Display for RemoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemoveError::NoHelper => write!(f, "the fill model needs the lcc-remove helper next to the app (macOS only)"),
            RemoveError::Cancelled => write!(f, "cancelled"),
            RemoveError::Helper(s) => write!(f, "lcc-remove: {s}"),
            RemoveError::Model(s) => write!(f, "the fill model failed: {s}"),
            RemoveError::Protocol(s) => write!(f, "lcc-remove sent {s}"),
            RemoveError::BadInput(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for RemoveError {}

impl From<FrameError> for RemoveError {
    fn from(e: FrameError) -> RemoveError {
        RemoveError::Protocol(e.to_string())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// half floats (written out: no half-float crate is in this crate's tree)

/// `h` as an f32.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = u32::from((h >> 10) & 0x1f);
    let m = u32::from(h & 0x3ff);
    match e {
        0 => sign * m as f32 * 2f32.powi(-24),
        31 if m == 0 => sign * f32::INFINITY,
        31 => f32::NAN,
        _ => f32::from_bits((u32::from(h & 0x8000) << 16) | ((e + 112) << 23) | (m << 13)),
    }
}

/// `f` as the nearest half float (ties to even).
pub fn f32_to_f16(f: f32) -> u16 {
    let bits = f.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    if f.is_nan() {
        return 0x7e00;
    }
    let a = f.abs();
    if a >= 65520.0 {
        return sign | 0x7c00;
    }
    if a < 2f32.powi(-14) {
        // (a subnormal; rounding up to 0x400 lands exactly on the smallest normal)
        return sign | (a * 2f32.powi(24)).round_ties_even() as u16;
    }
    let mut e = ((bits >> 23) & 0xff) as i32 - 112;
    let mut m = (bits & 0x7f_ffff) >> 13;
    let rest = bits & 0x1fff;
    if rest > 0x1000 || (rest == 0x1000 && m & 1 == 1) {
        m += 1;
        if m == 0x400 {
            m = 0;
            e += 1;
        }
    }
    if e >= 31 {
        return sign | 0x7c00;
    }
    sign | ((e as u16) << 10) | m as u16
}

// ---------------------------------------------------------------------------------------------------------------
// codec

struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn new(b: &'a [u8]) -> Cursor<'a> {
        Cursor { b, at: 0 }
    }
    fn rest(&self) -> usize {
        self.b.len() - self.at
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], FrameError> {
        let s = self.b.get(self.at..self.at.checked_add(n).ok_or(FrameError::Truncated)?).ok_or(FrameError::Truncated)?;
        self.at += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, FrameError> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, FrameError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn u64(&mut self) -> Result<u64, FrameError> {
        let s = self.take(8)?;
        Ok(u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
    }
    fn text(&mut self) -> Result<String, FrameError> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| FrameError::Malformed("text that isn't UTF-8".into()))
    }
    /// A `width x height` size within [`MAX_SIDE`].
    fn size(&mut self) -> Result<(usize, usize), FrameError> {
        let (w, h) = (self.u32()? as usize, self.u32()? as usize);
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return Err(FrameError::Malformed(format!("a {w}x{h} picture")));
        }
        Ok((w, h))
    }
    fn format(&mut self) -> Result<SampleFormat, FrameError> {
        let f = self.u8()?;
        SampleFormat::of(f).ok_or_else(|| FrameError::Malformed(format!("sample format {f}")))
    }
    fn samples(&mut self, count: usize, f: SampleFormat) -> Result<Vec<f32>, FrameError> {
        let raw = self.take(count * f.bytes())?;
        Ok(match f {
            SampleFormat::U8 => raw.iter().map(|&b| f32::from(b) / 255.0).collect(),
            SampleFormat::F16 => raw.as_chunks::<2>().0.iter().map(|&p| f16_to_f32(u16::from_le_bytes(p))).collect(),
        })
    }
    fn end(&self) -> Result<(), FrameError> {
        if self.rest() == 0 { Ok(()) } else { Err(FrameError::Malformed(format!("{} bytes too many", self.rest()))) }
    }
}

#[derive(Default)]
struct Writer {
    b: Vec<u8>,
}

impl Writer {
    fn u8(&mut self, v: u8) {
        self.b.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.b.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.b.extend_from_slice(&v.to_le_bytes());
    }
    fn len32(&mut self, n: usize) {
        self.u32(u32::try_from(n).unwrap_or(u32::MAX));
    }
    fn text(&mut self, s: &str) {
        self.len32(s.len());
        self.b.extend_from_slice(s.as_bytes());
    }
    /// Samples clamped to 0..1 (a non-number as 0).
    fn samples(&mut self, v: &[f32], f: SampleFormat) {
        self.b.reserve(v.len() * f.bytes());
        for &x in v {
            let c = if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) };
            match f {
                SampleFormat::U8 => self.b.push((c * 255.0).round() as u8),
                SampleFormat::F16 => self.b.extend_from_slice(&f32_to_f16(c).to_le_bytes()),
            }
        }
    }
    /// The body with its length in front.
    fn framed(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + self.b.len());
        out.extend_from_slice(&u32::try_from(self.b.len()).unwrap_or(u32::MAX).to_le_bytes());
        out.extend_from_slice(&self.b);
        out
    }
}

/// `r` as a whole frame, ready to write to the helper.
pub fn encode_request(r: &Request) -> Vec<u8> {
    let mut w = Writer::default();
    match r {
        Request::Load { model, units } => {
            w.u8(0x01);
            w.u8(units.code());
            w.text(model);
        }
        Request::Run { job, picture, hole, seeds, format } => {
            w.u8(0x02);
            w.u64(*job);
            w.len32(picture.width);
            w.len32(picture.height);
            w.u8(format.code());
            w.len32(seeds.len());
            for &s in seeds {
                w.u64(s);
            }
            w.samples(&picture.rgb, *format);
            w.b.extend(hole.iter().map(|&h| u8::from(h)));
        }
        Request::Cancel { job } => {
            w.u8(0x03);
            w.u64(*job);
        }
        Request::Quit => w.u8(0x04),
    }
    w.framed()
}

/// The next frame's body from `r`: `None` when `r` ends between frames. A frame over [`MAX_FRAME`] is refused before
/// anything is allocated for it.
pub fn read_frame(r: &mut impl Read) -> Result<Option<Vec<u8>>, FrameError> {
    let mut head = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match r.read(&mut head[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(FrameError::Truncated),
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(FrameError::Io(e.to_string())),
        }
    }
    let n = u32::from_le_bytes(head) as usize;
    if n == 0 {
        return Err(FrameError::Empty);
    }
    if n > MAX_FRAME {
        return Err(FrameError::Oversize(n));
    }
    let mut body = vec![0u8; n];
    r.read_exact(&mut body).map_err(|e| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => FrameError::Truncated,
        _ => FrameError::Io(e.to_string()),
    })?;
    Ok(Some(body))
}

/// The event in a frame's body.
pub fn decode_event(body: &[u8]) -> Result<Event, FrameError> {
    let mut c = Cursor::new(body);
    let tag = c.u8()?;
    let e = match tag {
        0x80 => Event::Hello { version: c.u32()? },
        0x81 => {
            let (width, height) = (c.u32()? as usize, c.u32()? as usize);
            Event::Ready(ModelInfo { width, height, description: c.text()? })
        }
        0x82 => Event::Progress { job: c.u64()?, done: c.u32()?, total: c.u32()? },
        0x83 => {
            let (job, index) = (c.u64()?, c.u32()?);
            let (width, height) = c.size()?;
            let f = c.format()?;
            let rgb = c.samples(width * height * 3, f)?;
            Event::Result { job, index, picture: Picture { width, height, rgb } }
        }
        0x84 => Event::Error { job: c.u64()?, text: c.text()? },
        0x85 => Event::Done { job: c.u64()?, cancelled: c.u8()? != 0 },
        t => return Err(FrameError::UnknownTag(t)),
    };
    c.end()?;
    Ok(e)
}

// ---------------------------------------------------------------------------------------------------------------
// the running helper

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why waiting for an event ended without one.
enum Wait {
    Cancelled,
    TimedOut,
    Gone(String),
}

/// One `lcc-remove` process.
struct Helper {
    child: Child,
    stdin: ChildStdin,
    events: Receiver<Result<Event, String>>,
    /// The end of what the helper wrote to stderr, for error messages.
    said: Arc<Mutex<String>>,
    path: PathBuf,
    cache: PathBuf,
    loaded: Option<(PathBuf, ComputeUnits, ModelInfo)>,
    next_job: u64,
    last_used: Instant,
    /// Set when the process can't be used again (it stopped, or was given up on); it is then replaced.
    dead: bool,
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Helper {
    fn spawn(path: &Path, cache: &Path, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Helper, RemoveError> {
        std::fs::create_dir_all(cache).map_err(|e| RemoveError::Helper(format!("couldn't make the model cache {}: {e}", cache.display())))?;
        let mut child = Command::new(path)
            .arg("--serve")
            .arg("--cache")
            .arg(cache)
            .arg("--idle-minutes")
            .arg(IDLE_MINUTES.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| RemoveError::Helper(format!("couldn't start {}: {e}", path.display())))?;
        let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (Some(stdin), Some(stdout), Some(stderr)) = pipes else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(RemoveError::Helper("couldn't connect to the helper".into()));
        };
        let (tx, events) = std::sync::mpsc::channel();
        let said = Arc::new(Mutex::new(String::new()));
        let log = Arc::clone(&said);
        let threads = std::thread::Builder::new()
            .name("lcc-remove events".into())
            .spawn(move || {
                let mut out = BufReader::new(stdout);
                loop {
                    let next = match read_frame(&mut out) {
                        Ok(Some(body)) => decode_event(&body).map_err(|e| format!("lcc-remove sent {e}")),
                        Ok(None) => Err("lcc-remove stopped".to_string()),
                        Err(e) => Err(format!("lcc-remove sent {e}")),
                    };
                    let end = next.is_err();
                    if tx.send(next).is_err() || end {
                        return;
                    }
                }
            })
            .and_then(|_| {
                std::thread::Builder::new().name("lcc-remove log".into()).spawn(move || {
                    for line in BufReader::new(stderr).lines() {
                        let Ok(line) = line else { return };
                        let mut s = lock(&log);
                        s.push_str(&line);
                        s.push('\n');
                        if s.len() > 4000 {
                            let cut = (s.len() - 4000..s.len()).find(|&i| s.is_char_boundary(i)).unwrap_or(s.len());
                            s.drain(..cut);
                        }
                    }
                })
            });
        let mut h = Helper {
            child,
            stdin,
            events,
            said,
            path: path.to_path_buf(),
            cache: cache.to_path_buf(),
            loaded: None,
            next_job: 1,
            last_used: Instant::now(),
            dead: false,
        };
        threads.map_err(|e| RemoveError::Helper(format!("couldn't start a thread: {e}")))?;
        match h.next_event(Instant::now() + HELLO_TIMEOUT, cancelled) {
            Ok(Event::Hello { version }) if version == PROTOCOL_VERSION => Ok(h),
            Ok(Event::Hello { version }) => {
                Err(RemoveError::Helper(format!("speaks protocol {version}, this app {PROTOCOL_VERSION}: the app and helper don't match")))
            }
            Ok(e) => Err(RemoveError::Protocol(format!("{e:?} before its hello"))),
            Err(w) => Err(h.give_up(w, "didn't start")),
        }
    }

    /// Whether the process has ended (it quits by itself when idle).
    fn exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// The error for a wait that ended without the event; the helper is given up on unless it was only cancelled.
    fn give_up(&mut self, w: Wait, what: &str) -> RemoveError {
        match w {
            Wait::Cancelled => RemoveError::Cancelled,
            Wait::TimedOut => {
                self.dead = true;
                RemoveError::Helper(format!("{what}: it took too long and was stopped"))
            }
            Wait::Gone(s) => {
                self.dead = true;
                // (what it said on the way out arrives on its own pipe)
                std::thread::sleep(Duration::from_millis(100));
                let said = lock(&self.said).trim().to_string();
                RemoveError::Helper(if said.is_empty() { format!("{what}: {s}") } else { format!("{what}: {s}: {said}") })
            }
        }
    }

    fn send(&mut self, r: &Request) -> Result<(), RemoveError> {
        self.last_used = Instant::now();
        let sent = self.stdin.write_all(&encode_request(r)).and_then(|()| self.stdin.flush());
        sent.map_err(|e| {
            self.dead = true;
            RemoveError::Helper(format!("the helper stopped ({e})"))
        })
    }

    fn next_event(&mut self, until: Instant, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Event, Wait> {
        loop {
            if cancelled() {
                return Err(Wait::Cancelled);
            }
            let now = Instant::now();
            if now >= until {
                return Err(Wait::TimedOut);
            }
            match self.events.recv_timeout(POLL.min(until - now)) {
                Ok(Ok(e)) => {
                    self.last_used = Instant::now();
                    return Ok(e);
                }
                Ok(Err(s)) => return Err(Wait::Gone(s)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(Wait::Gone("lcc-remove stopped".into())),
            }
        }
    }

    /// The model at `model` loaded with `units` (loaded now unless it is already).
    fn ensure_model(&mut self, model: &Path, units: ComputeUnits, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<ModelInfo, RemoveError> {
        if let Some((p, u, info)) = &self.loaded
            && p == model
            && *u == units
        {
            return Ok(info.clone());
        }
        self.loaded = None;
        let path = model.to_str().ok_or_else(|| RemoveError::BadInput(format!("the model's path isn't UTF-8: {}", model.display())))?;
        self.send(&Request::Load { model: path.to_string(), units })?;
        let until = Instant::now() + LOAD_TIMEOUT;
        loop {
            match self.next_event(until, cancelled) {
                Ok(Event::Ready(info)) => {
                    eprintln!("lightcraft classic: lcc-remove loaded a fill model ({}x{}):\n{}", info.width, info.height, info.description);
                    self.loaded = Some((model.to_path_buf(), units, info.clone()));
                    return Ok(info);
                }
                Ok(Event::Error { job: 0, text }) => return Err(RemoveError::Helper(text)),
                // (what is left of an earlier, cancelled job)
                Ok(_) => {}
                Err(w) => {
                    // a load can't be stopped half-way: the helper goes, and the next fill starts a new one
                    self.dead = true;
                    return Err(self.give_up(w, "loading the model"));
                }
            }
        }
    }

    /// One Run: a picture per seed (one when `seeds` is empty), each the size of `picture`.
    fn run_job(
        &mut self,
        picture: Picture,
        hole: Vec<bool>,
        seeds: &[u64],
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<Picture>, RemoveError> {
        let job = self.next_job;
        self.next_job += 1;
        let (w, h) = (picture.width, picture.height);
        let mut got: Vec<Option<Picture>> = vec![None; seeds.len().max(1)];
        self.send(&Request::Run { job, picture, hole, seeds: seeds.to_vec(), format: SampleFormat::F16 })?;
        let until = Instant::now() + RUN_TIMEOUT;
        loop {
            match self.next_event(until, cancelled) {
                Ok(Event::Result { job: j, index, picture }) if j == job => {
                    if (picture.width, picture.height) != (w, h) {
                        return Err(RemoveError::Protocol(format!("a {}x{} result for a {w}x{h} picture", picture.width, picture.height)));
                    }
                    if let Some(slot) = got.get_mut(index as usize) {
                        *slot = Some(picture);
                    }
                }
                Ok(Event::Done { job: j, cancelled: c }) if j == job => {
                    if c {
                        return Err(RemoveError::Cancelled);
                    }
                    return got.into_iter().collect::<Option<Vec<_>>>().ok_or_else(|| RemoveError::Protocol("a run without all its results".into()));
                }
                Ok(Event::Error { job: j, text }) if j == job => return Err(RemoveError::Model(text)),
                Ok(_) => {}
                Err(Wait::Cancelled) => {
                    self.cancel(job);
                    return Err(RemoveError::Cancelled);
                }
                Err(w) => return Err(self.give_up(w, "the fill")),
            }
        }
    }

    /// Asks the helper to stop `job`; one prediction can't be interrupted, so if it doesn't end soon the helper is
    /// killed (and replaced on the next fill).
    fn cancel(&mut self, job: u64) {
        if self.send(&Request::Cancel { job }).is_err() {
            return;
        }
        let until = Instant::now() + CANCEL_GRACE;
        loop {
            match self.next_event(until, &|| false) {
                Ok(Event::Done { job: j, .. } | Event::Error { job: j, .. }) if j == job => return,
                Ok(_) => {}
                Err(_) => {
                    self.dead = true;
                    return;
                }
            }
        }
    }
}

/// The helper, started on first use.
static HELPER: Mutex<Option<Helper>> = Mutex::new(None);
/// Models that failed with every compute unit allowed: they run on the CPU and GPU from then on.
static NO_ALL_UNITS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// What a fill runs on: the model, where its compiled copy is kept, and on which processors.
#[derive(Clone, Copy, Debug)]
pub struct ModelSpec<'a> {
    /// `.mlpackage`, `.mlmodel` or `.mlmodelc`.
    pub model: &'a Path,
    /// Where the helper keeps compiled models (e.g. `<config>/models/<pack>/compiled`).
    pub cache: &'a Path,
    pub units: ComputeUnits,
}

fn with_helper<T>(
    spec: &ModelSpec<'_>,
    cancelled: &(dyn Fn() -> bool + Sync),
    work: impl FnOnce(&mut Helper) -> Result<T, RemoveError>,
) -> Result<T, RemoveError> {
    let path = helper().ok_or(RemoveError::NoHelper)?;
    // another fill may hold the helper for a while: Cancel still works while this one waits
    let mut slot = lock_unless_cancelled(&HELPER, cancelled)?;
    // a helper about to quit for being idle, or with another cache, is replaced rather than raced
    let quitting = Duration::from_secs(u64::from(IDLE_MINUTES) * 60).saturating_sub(Duration::from_secs(20));
    if let Some(h) = slot.as_mut()
        && (h.dead || h.path != path || h.cache != spec.cache || h.last_used.elapsed() > quitting || h.exited())
    {
        if !h.dead {
            let _ = h.send(&Request::Quit);
        }
        *slot = None;
    }
    if slot.is_none() {
        *slot = Some(Helper::spawn(&path, spec.cache, cancelled)?);
    }
    let Some(h) = slot.as_mut() else { return Err(RemoveError::Helper("couldn't start".into())) };
    let r = work(h);
    if h.dead {
        *slot = None;
    }
    r
}

/// Loads the model of `spec` (compiling it the first time) and says what the helper found in it.
pub fn load(spec: &ModelSpec<'_>, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<ModelInfo, RemoveError> {
    let units = units_for(spec);
    with_helper(spec, cancelled, |h| h.ensure_model(spec.model, units, cancelled))
}

/// The raw call: fills `hole` (true = fill) of `picture`, which must be the model's size (see [`load`]), once per seed.
/// For engines that use seeds; LaMa gives the same picture for every seed.
pub fn run(
    spec: &ModelSpec<'_>,
    picture: Picture,
    hole: Vec<bool>,
    seeds: &[u64],
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Picture>, RemoveError> {
    if picture.rgb.len() != picture.width * picture.height * 3 || hole.len() != picture.width * picture.height || seeds.len() > MAX_SEEDS {
        return Err(RemoveError::BadInput("the picture, hole and seeds don't fit together".into()));
    }
    let units = units_for(spec);
    with_helper(spec, cancelled, |h| {
        h.ensure_model(spec.model, units, cancelled)?;
        h.run_job(picture, hole, seeds, cancelled)
    })
}

fn units_for(spec: &ModelSpec<'_>) -> ComputeUnits {
    if spec.units == ComputeUnits::All && lock(&NO_ALL_UNITS).iter().any(|p| p == spec.model) { ComputeUnits::CpuAndGpu } else { spec.units }
}

/// `m` locked, waiting while another holds it unless `cancelled` says to stop ([`RemoveError::Cancelled`]).
fn lock_unless_cancelled<'a, T>(m: &'a Mutex<T>, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<std::sync::MutexGuard<'a, T>, RemoveError> {
    loop {
        match m.try_lock() {
            Ok(g) => return Ok(g),
            Err(std::sync::TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) if cancelled() => return Err(RemoveError::Cancelled),
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(15)),
        }
    }
}

/// Lets go of a helper that quit by itself or can't be used again ([`running`]), at most every few
/// seconds; for the app's poll, which runs every frame.
pub fn reap_idle() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = lock(&LAST);
    if last.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
        return;
    }
    *last = Some(Instant::now());
    drop(last);
    running();
}

/// Whether a helper is running now. A helper that quit by itself (idle) or can't be used again is let go
/// here (its process reaped), so it doesn't linger until the next fill.
pub fn running() -> bool {
    HELPER
        .try_lock()
        .map(|mut s| {
            if s.as_mut().is_some_and(|h| h.dead || h.exited()) {
                *s = None;
            }
            s.is_some()
        })
        .unwrap_or(true)
}

/// Stops the helper (at quit, or to give its memory back). A fill that is running keeps it; the helper also stops by
/// itself when the app ends.
pub fn shutdown() {
    if let Ok(mut slot) = HELPER.try_lock() {
        if let Some(h) = slot.as_mut() {
            let _ = h.send(&Request::Quit);
        }
        *slot = None;
    }
}

// ---------------------------------------------------------------------------------------------------------------
// fitting a crop to the model

/// A context crop around a hole, in the model's domain.
#[derive(Clone, Copy, Debug)]
pub struct FillInput<'a> {
    pub width: usize,
    pub height: usize,
    /// `width * height * 3` interleaved samples in 0..1, top row first.
    pub rgb: &'a [f32],
    /// `width * height`, true = fill.
    pub hole: &'a [bool],
    /// `width * height`, false where the crop has no real picture (outside the photo's crop, lens or transform
    /// coverage): those pixels are mirror-filled from the valid ones before the model sees them. `None`: all valid.
    pub valid: Option<&'a [bool]>,
}

/// A model fill of a crop.
#[derive(Clone, Debug, PartialEq)]
pub struct Fill {
    /// The crop with the model's answer inside [`Fill::window`] (all of it, not only the hole, so the caller can
    /// match the seam against the original around the hole); outside the window, the input.
    pub rgb: Vec<f32>,
    /// The part of the crop the model saw: x0, y0, x1, y1 (end exclusive).
    pub window: [usize; 4],
}

/// How a crop is fitted into the model's picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The part of the crop sent to the model: x0, y0, x1, y1 (end exclusive).
    pub window: [usize; 4],
    /// Where it lands in the model's picture, scaled with its aspect kept: x, y, width, height. The rest of the model's
    /// picture is padding (mirror-filled).
    pub content: [usize; 4],
}

/// How the crop `width x height` with its hole inside `hole` (x0, y0, x1, y1, end exclusive) is fitted into a
/// `side_w x side_h` model picture for variation `variation`. Variation 0 sends the whole crop with the padding
/// split evenly. Later ones trim a few model pixels (more each time) off two sides of the crop, never closer than
/// [`MIN_MARGIN`] to the hole, and put the padding after or before the picture instead: a deterministic model then
/// sees other context and answers differently.
pub fn plan(width: usize, height: usize, hole: [usize; 4], side_w: usize, side_h: usize, variation: u32) -> Plan {
    let (mut x0, mut y0, mut x1, mut y1) = (0, 0, width.max(1), height.max(1));
    if variation > 0 {
        let fit = (side_w as f64 / width.max(1) as f64).min(side_h as f64 / height.max(1) as f64);
        let step = (VARIATION_STEP * f64::from(variation) / fit).ceil().max(1.0) as usize;
        let room = |gap: usize| step.min(gap.saturating_sub(MIN_MARGIN));
        let (left, top) = match variation % 4 {
            1 => (true, true),
            2 => (false, false),
            3 => (true, false),
            _ => (false, true),
        };
        if left {
            x0 = room(hole[0]);
        } else {
            x1 = width - room(width.saturating_sub(hole[2]));
        }
        if top {
            y0 = room(hole[1]);
        } else {
            y1 = height - room(height.saturating_sub(hole[3]));
        }
    }
    let (ww, wh) = (x1 - x0, y1 - y0);
    let scale = (side_w as f64 / ww as f64).min(side_h as f64 / wh as f64);
    let cw = ((ww as f64 * scale).round() as usize).clamp(1, side_w);
    let ch = ((wh as f64 * scale).round() as usize).clamp(1, side_h);
    let place = |free: usize| match variation % 3 {
        0 => free / 2,
        1 => 0,
        _ => free,
    };
    Plan { window: [x0, y0, x1, y1], content: [place(side_w - cw), place(side_h - ch), cw, ch] }
}

/// The bounds of the true pixels of `mask` (x0, y0, x1, y1, end exclusive), `None` when there are none.
pub fn hole_bounds(mask: &[bool], width: usize) -> Option<[usize; 4]> {
    let mut b: Option<[usize; 4]> = None;
    for (i, _) in mask.iter().enumerate().filter(|(_, m)| **m) {
        let (x, y) = (i % width.max(1), i / width.max(1));
        b = Some(match b {
            None => [x, y, x + 1, y + 1],
            Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)],
        });
    }
    b
}

/// The source taps and weights for each of `d` samples resized from `s`: an area average when shrinking (no
/// aliasing on fine texture), bilinear when growing.
fn taps(s: usize, d: usize) -> Vec<(usize, Vec<f32>)> {
    (0..d)
        .map(|i| {
            if d < s {
                let k = s as f64 / d as f64;
                let (a, b) = (i as f64 * k, (i + 1) as f64 * k);
                let (j0, j1) = (a.floor() as usize, (b.ceil() as usize).min(s));
                (j0, (j0..j1).map(|j| ((b.min(j as f64 + 1.0) - a.max(j as f64)).max(0.0) / k) as f32).collect())
            } else {
                let x = ((i as f64 + 0.5) * s as f64 / d as f64 - 0.5).clamp(0.0, (s - 1) as f64);
                let j0 = x.floor() as usize;
                let t = (x - j0 as f64) as f32;
                if j0 + 1 < s { (j0, vec![1.0 - t, t]) } else { (j0, vec![1.0]) }
            }
        })
        .collect()
}

/// `src` (`sw x sh`, `ch` channels interleaved) resized to `dw x dh`.
fn resample(src: &[f32], sw: usize, sh: usize, ch: usize, dw: usize, dh: usize) -> Vec<f32> {
    if (sw, sh) == (dw, dh) {
        return src.to_vec();
    }
    let (tx, ty) = (taps(sw, dw), taps(sh, dh));
    let mut mid = vec![0.0f32; dw * sh * ch];
    for y in 0..sh {
        for (x, (j0, ws)) in tx.iter().enumerate() {
            for c in 0..ch {
                mid[(y * dw + x) * ch + c] = ws.iter().enumerate().map(|(k, w)| w * src[(y * sw + j0 + k) * ch + c]).sum();
            }
        }
    }
    let mut out = vec![0.0f32; dw * dh * ch];
    for (y, (j0, ws)) in ty.iter().enumerate() {
        for x in 0..dw {
            for c in 0..ch {
                out[(y * dw + x) * ch + c] = ws.iter().enumerate().map(|(k, w)| w * mid[((j0 + k) * dw + x) * ch + c]).sum();
            }
        }
    }
    out
}

/// Fills the pixels of `img` (`w x h`, `ch` channels) where `known` is false with their mirror image across the
/// nearest known pixel (a reflection at a straight edge; the nearest known pixel itself where the mirror point isn't
/// known). Every copied value comes from a known pixel. False when nothing is known.
pub(crate) fn mirror_fill(img: &mut [f32], w: usize, h: usize, ch: usize, known: &[bool]) -> bool {
    let n = w * h;
    let mut nearest = vec![usize::MAX; n];
    let mut queue = VecDeque::new();
    for (i, _) in known.iter().enumerate().filter(|(_, k)| **k) {
        nearest[i] = i;
        queue.push_back(i);
    }
    if queue.is_empty() {
        return false;
    }
    // breadth first from every known pixel: across a straight edge the first to arrive is straight across
    while let Some(i) = queue.pop_front() {
        let (x, y) = (i % w, i / w);
        let next = [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)];
        for j in next.into_iter().flatten() {
            if nearest[j] == usize::MAX {
                nearest[j] = nearest[i];
                queue.push_back(j);
            }
        }
    }
    for i in 0..n {
        if known[i] {
            continue;
        }
        let q = nearest[i];
        let (px, py, qx, qy) = ((i % w) as isize, (i / w) as isize, (q % w) as isize, (q / w) as isize);
        let (mx, my) = (2 * qx - px, 2 * qy - py);
        let m = (mx >= 0 && my >= 0 && (mx as usize) < w && (my as usize) < h).then(|| my as usize * w + mx as usize);
        let from = m.filter(|&m| known[m]).unwrap_or(q);
        for c in 0..ch {
            img[i * ch + c] = img[from * ch + c];
        }
    }
    true
}

/// Grows the true pixels of `mask` (`w x h`) by `r` pixels each way (a square).
pub(crate) fn grow(mask: &mut [bool], w: usize, h: usize, r: usize) {
    if r == 0 {
        return;
    }
    let pass = |m: &[bool], len: usize, lines: usize, at: &dyn Fn(usize, usize) -> usize| -> Vec<bool> {
        let mut out = vec![false; m.len()];
        let mut sum = vec![0usize; len + 1];
        for l in 0..lines {
            for k in 0..len {
                sum[k + 1] = sum[k] + usize::from(m[at(l, k)]);
            }
            for k in 0..len {
                out[at(l, k)] = sum[(k + r + 1).min(len)] > sum[k.saturating_sub(r)];
            }
        }
        out
    };
    let rows = pass(mask, w, h, &|l, k| l * w + k);
    let both = pass(&rows, h, w, &|l, k| k * w + l);
    mask.copy_from_slice(&both);
}

/// The model's input for `input` laid out by `p` on a `sw x sh` picture: the picture (the hole blanked, as LaMa was
/// trained; harmless for a model that blanks it again) and the hole, grown by [`HOLE_GROW`].
pub fn to_model(input: &FillInput<'_>, p: &Plan, sw: usize, sh: usize) -> (Picture, Vec<bool>) {
    let [x0, y0, x1, y1] = p.window;
    let (ww, wh, w) = (x1 - x0, y1 - y0, input.width);
    let mut win = Vec::with_capacity(ww * wh * 3);
    let mut hole = Vec::with_capacity(ww * wh);
    let mut valid = Vec::with_capacity(ww * wh);
    for y in y0..y1 {
        win.extend_from_slice(&input.rgb[(y * w + x0) * 3..(y * w + x1) * 3]);
        hole.extend(input.hole[y * w + x0..y * w + x1].iter().map(|&b| if b { 1.0f32 } else { 0.0 }));
        valid.extend_from_slice(input.valid.map_or(&[][..], |v| &v[y * w + x0..y * w + x1]));
    }
    if input.valid.is_some() {
        mirror_fill(&mut win, ww, wh, 3, &valid);
    }
    let [ox, oy, cw, ch] = p.content;
    let small = resample(&win, ww, wh, 3, cw, ch);
    let cover = resample(&hole, ww, wh, 1, cw, ch);
    let mut rgb = vec![0.0f32; sw * sh * 3];
    let mut inside = vec![false; sw * sh];
    let mut fill = vec![false; sw * sh];
    for y in 0..ch {
        for x in 0..cw {
            let i = (oy + y) * sw + ox + x;
            rgb[i * 3..i * 3 + 3].copy_from_slice(&small[(y * cw + x) * 3..(y * cw + x) * 3 + 3]);
            inside[i] = true;
            // (any part of a hole pixel makes the model pixel a hole)
            fill[i] = cover[y * cw + x] > 0.01;
        }
    }
    mirror_fill(&mut rgb, sw, sh, 3, &inside);
    grow(&mut fill, sw, sh, HOLE_GROW);
    for i in 0..sw * sh {
        fill[i] &= inside[i];
        if fill[i] {
            rgb[i * 3..i * 3 + 3].fill(0.0);
        }
    }
    (Picture { width: sw, height: sh, rgb }, fill)
}

/// The model's answer `out` (laid out by `p`) scaled back onto the crop of `input`.
pub fn from_model(input: &FillInput<'_>, p: &Plan, out: &Picture) -> Result<Fill, RemoveError> {
    let [x0, y0, x1, y1] = p.window;
    let [ox, oy, cw, ch] = p.content;
    if ox + cw > out.width || oy + ch > out.height || out.rgb.len() != out.width * out.height * 3 {
        return Err(RemoveError::Protocol(format!("a {}x{} answer for a plan that needs {}x{}", out.width, out.height, ox + cw, oy + ch)));
    }
    if out.rgb.iter().any(|v| !v.is_finite()) {
        return Err(RemoveError::Model("it gave non-numbers".into()));
    }
    let mut part = Vec::with_capacity(cw * ch * 3);
    for y in oy..oy + ch {
        part.extend_from_slice(&out.rgb[(y * out.width + ox) * 3..(y * out.width + ox + cw) * 3]);
    }
    let (ww, wh, w) = (x1 - x0, y1 - y0, input.width);
    let back = resample(&part, cw, ch, 3, ww, wh);
    let mut rgb = input.rgb.to_vec();
    for y in 0..wh {
        rgb[((y0 + y) * w + x0) * 3..((y0 + y) * w + x1) * 3].copy_from_slice(&back[y * ww * 3..(y + 1) * ww * 3]);
    }
    for v in &mut rgb {
        *v = v.clamp(0.0, 1.0);
    }
    Ok(Fill { rgb, window: p.window })
}

impl FillInput<'_> {
    fn check(&self) -> Result<[usize; 4], RemoveError> {
        let n = self.width * self.height;
        if n == 0 || self.rgb.len() != n * 3 || self.hole.len() != n || self.valid.is_some_and(|v| v.len() != n) {
            return Err(RemoveError::BadInput("the crop, its hole and its valid area aren't the same size".into()));
        }
        if self.valid.is_some_and(|v| !v.contains(&true)) {
            return Err(RemoveError::BadInput("no part of the crop is valid".into()));
        }
        hole_bounds(self.hole, self.width).ok_or_else(|| RemoveError::BadInput("there is nothing to fill".into()))
    }
}

/// Fills the hole of a crop with the model of `spec`: variation 0, 1, 2… each see a slightly different context box
/// ([`plan`]). Blocks until done; `cancelled` is polled while waiting (a cancel mid-prediction kills the helper, and
/// the next fill starts a new one). When the model fails with every compute unit allowed, it is tried once more on
/// the CPU and GPU, and kept there.
pub fn fill(spec: &ModelSpec<'_>, input: &FillInput<'_>, variation: u32, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Fill, RemoveError> {
    let bounds = input.check()?;
    let attempt = |units: ComputeUnits| {
        with_helper(spec, cancelled, |h| {
            let info = h.ensure_model(spec.model, units, cancelled)?;
            let (sw, sh) = if info.width > 0 && info.height > 0 { (info.width, info.height) } else { (DEFAULT_SIDE, DEFAULT_SIDE) };
            let p = plan(input.width, input.height, bounds, sw, sh, variation);
            let (picture, hole) = to_model(input, &p, sw, sh);
            let mut out = h.run_job(picture, hole, &[u64::from(variation)], cancelled)?;
            let answer = out.pop().ok_or_else(|| RemoveError::Protocol("a run without a result".into()))?;
            from_model(input, &p, &answer)
        })
    };
    let units = units_for(spec);
    match attempt(units) {
        // (LaMa's half-float conversion is reported to fail on the Neural Engine on some devices)
        Err(RemoveError::Model(e)) if units == ComputeUnits::All => {
            eprintln!("lightcraft classic: the fill model failed with every compute unit ({e}); trying the CPU and GPU");
            let r = attempt(ComputeUnits::CpuAndGpu);
            if r.is_ok() {
                lock(&NO_ALL_UNITS).push(spec.model.to_path_buf());
            }
            r
        }
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_for_a_busy_helper_can_be_cancelled() {
        let m = Mutex::new(0);
        let held = m.lock().unwrap();
        let t = Instant::now();
        assert!(matches!(lock_unless_cancelled(&m, &|| t.elapsed() > Duration::from_millis(50)), Err(RemoveError::Cancelled)));
        assert!(t.elapsed() < Duration::from_secs(2));
        drop(held);
        assert!(matches!(lock_unless_cancelled(&m, &|| true), Ok(g) if *g == 0), "a free lock is taken even when cancelled");
        // nothing running here (no helper started): nothing to let go, and the poll is harmless
        reap_idle();
        reap_idle();
    }

    /// (the helper's half of the codec, so both directions can be checked here)
    fn encode_event(e: &Event) -> Vec<u8> {
        let mut w = Writer::default();
        match e {
            Event::Hello { version } => {
                w.u8(0x80);
                w.u32(*version);
            }
            Event::Ready(i) => {
                w.u8(0x81);
                w.len32(i.width);
                w.len32(i.height);
                w.text(&i.description);
            }
            Event::Progress { job, done, total } => {
                w.u8(0x82);
                w.u64(*job);
                w.u32(*done);
                w.u32(*total);
            }
            Event::Result { job, index, picture } => {
                w.u8(0x83);
                w.u64(*job);
                w.u32(*index);
                w.len32(picture.width);
                w.len32(picture.height);
                w.u8(1);
                w.samples(&picture.rgb, SampleFormat::F16);
            }
            Event::Error { job, text } => {
                w.u8(0x84);
                w.u64(*job);
                w.text(text);
            }
            Event::Done { job, cancelled } => {
                w.u8(0x85);
                w.u64(*job);
                w.u8(u8::from(*cancelled));
            }
        }
        w.framed()
    }

    fn decode_request(body: &[u8]) -> Result<Request, FrameError> {
        let mut c = Cursor::new(body);
        let r = match c.u8()? {
            0x01 => {
                let units = match c.u8()? {
                    0 => ComputeUnits::All,
                    1 => ComputeUnits::CpuOnly,
                    2 => ComputeUnits::CpuAndGpu,
                    3 => ComputeUnits::CpuAndNeuralEngine,
                    u => return Err(FrameError::Malformed(format!("units {u}"))),
                };
                Request::Load { model: c.text()?, units }
            }
            0x02 => {
                let job = c.u64()?;
                let (width, height) = c.size()?;
                let format = c.format()?;
                let k = c.u32()? as usize;
                let seeds = (0..k).map(|_| c.u64()).collect::<Result<Vec<_>, _>>()?;
                let rgb = c.samples(width * height * 3, format)?;
                let hole = c.take(width * height)?.iter().map(|&b| b != 0).collect();
                Request::Run { job, picture: Picture { width, height, rgb }, hole, seeds, format }
            }
            0x03 => Request::Cancel { job: c.u64()? },
            0x04 => Request::Quit,
            t => return Err(FrameError::UnknownTag(t)),
        };
        c.end()?;
        Ok(r)
    }

    fn body(frame: &[u8]) -> Vec<u8> {
        read_frame(&mut &frame[..]).unwrap().unwrap()
    }

    /// A smooth picture (exact in half floats: multiples of 1/1024).
    fn picture(w: usize, h: usize) -> Picture {
        let rgb = (0..w * h * 3).map(|i| ((i * 37) % 1025) as f32 / 1024.0).collect();
        Picture { width: w, height: h, rgb }
    }

    #[test]
    fn requests_round_trip() {
        let p = picture(9, 5);
        let hole: Vec<bool> = (0..45).map(|i| i % 7 == 3).collect();
        for format in [SampleFormat::F16, SampleFormat::U8] {
            let r = Request::Run { job: u64::MAX - 3, picture: p.clone(), hole: hole.clone(), seeds: vec![1, 2, 3], format };
            let Request::Run { job, picture: back, hole: bh, seeds, format: f } = decode_request(&body(&encode_request(&r))).unwrap() else {
                panic!("not a run")
            };
            assert_eq!((job, bh, seeds, f), (u64::MAX - 3, hole.clone(), vec![1, 2, 3], format));
            let step = if format == SampleFormat::U8 { 0.5 / 255.0 + 1e-6 } else { 0.0 };
            assert!(back.rgb.iter().zip(&p.rgb).all(|(a, b)| (a - b).abs() <= step), "{format:?}");
        }
        for r in [Request::Load { model: "/x/LaMa.mlpackage".into(), units: ComputeUnits::CpuAndGpu }, Request::Cancel { job: 9 }, Request::Quit] {
            assert_eq!(decode_request(&body(&encode_request(&r))).unwrap(), r);
        }
    }

    #[test]
    fn events_round_trip() {
        let events = [
            Event::Hello { version: PROTOCOL_VERSION },
            Event::Ready(ModelInfo { width: 800, height: 800, description: "inputs: image \"image\" 800x800".into() }),
            Event::Progress { job: 4, done: 1, total: 3 },
            Event::Result { job: 4, index: 2, picture: picture(6, 4) },
            Event::Error { job: 0, text: "no model at /x — é".into() },
            Event::Done { job: 4, cancelled: true },
        ];
        let stream: Vec<u8> = events.iter().flat_map(encode_event).collect();
        let mut r = &stream[..];
        for e in &events {
            assert_eq!(&decode_event(&read_frame(&mut r).unwrap().unwrap()).unwrap(), e);
        }
        assert_eq!(read_frame(&mut r), Ok(None), "the stream ends between frames");
    }

    #[test]
    fn truncated_input_is_refused() {
        let frame = encode_event(&Event::Result { job: 1, index: 0, picture: picture(3, 3) });
        assert_eq!(read_frame(&mut &frame[..frame.len() - 1]), Err(FrameError::Truncated));
        assert_eq!(read_frame(&mut &frame[..2]), Err(FrameError::Truncated));
        let b = body(&frame);
        assert_eq!(decode_event(&b[..b.len() - 1]), Err(FrameError::Truncated));
        let run =
            body(&encode_request(&Request::Run { job: 1, picture: picture(3, 3), hole: vec![true; 9], seeds: vec![], format: SampleFormat::U8 }));
        assert_eq!(decode_request(&run[..run.len() - 1]), Err(FrameError::Truncated));
        let mut extra = b.clone();
        extra.push(0);
        assert!(matches!(decode_event(&extra), Err(FrameError::Malformed(_))));
    }

    #[test]
    fn oversize_and_empty_frames_are_refused() {
        /// A reader that fails the test if more than the header is read.
        struct HeaderOnly(Vec<u8>);
        impl Read for HeaderOnly {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                assert!(!self.0.is_empty(), "read past the header of an oversize frame");
                let n = buf.len().min(self.0.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0.drain(..n);
                Ok(n)
            }
        }
        let big = u32::try_from(MAX_FRAME + 1).unwrap().to_le_bytes().to_vec();
        assert_eq!(read_frame(&mut HeaderOnly(big)), Err(FrameError::Oversize(MAX_FRAME + 1)));
        assert_eq!(read_frame(&mut &[0u8, 0, 0, 0][..]), Err(FrameError::Empty));
        assert_eq!(decode_event(&[0x7f]), Err(FrameError::UnknownTag(0x7f)));
        // a result claiming a picture bigger than any frame
        let mut w = Writer::default();
        w.u8(0x83);
        w.u64(1);
        w.u32(0);
        w.u32(100_000);
        w.u32(100_000);
        assert!(matches!(decode_event(&w.b), Err(FrameError::Malformed(_))));
    }

    #[test]
    fn half_floats_round_trip_within_half_a_step() {
        for k in 0..=4096 {
            let x = k as f32 / 4096.0;
            assert!((f16_to_f32(f32_to_f16(x)) - x).abs() <= 1.0 / 2048.0, "{x}");
        }
        assert_eq!(f32_to_f16(1.0), 0x3c00);
        assert_eq!(f16_to_f32(0x3555), 0.333_251_95);
        assert!(f16_to_f32(f32_to_f16(1e6)).is_infinite());
        assert!(f16_to_f32(f32_to_f16(1e-6)) > 0.0, "a subnormal survives");
    }

    #[test]
    fn plans_keep_the_hole_and_differ_per_variation() {
        let (w, h, hole) = (300, 200, [120, 80, 170, 130]);
        let plans: Vec<Plan> = (0..4).map(|v| plan(w, h, hole, 800, 800, v)).collect();
        for p in &plans {
            let [x0, y0, x1, y1] = p.window;
            assert!(x0 + MIN_MARGIN <= hole[0] && y0 + MIN_MARGIN <= hole[1] && hole[2] + MIN_MARGIN <= x1 && hole[3] + MIN_MARGIN <= y1);
            assert!(x1 <= w && y1 <= h);
            let [ox, oy, cw, ch] = p.content;
            assert!(ox + cw <= 800 && oy + ch <= 800);
            assert!(cw == 800 || ch == 800, "the long side fills the model picture");
            let aspect = (x1 - x0) as f64 / (y1 - y0) as f64;
            assert!((cw as f64 / ch as f64 - aspect).abs() < 0.01, "aspect kept");
        }
        for a in 0..plans.len() {
            for b in a + 1..plans.len() {
                assert_ne!(plans[a], plans[b], "variations {a} and {b}");
            }
        }
        // a hole at the edge: nothing is trimmed off that side
        let edge = plan(w, h, [0, 0, 40, 40], 800, 800, 1);
        assert_eq!(&edge.window[..2], &[0, 0]);
    }

    #[test]
    fn mirror_fill_reflects_across_an_edge() {
        let (w, h) = (8, 3);
        let orig: Vec<f32> = (0..w * h).map(|i| (i % w) as f32).collect();
        let known: Vec<bool> = (0..w * h).map(|i| i % w >= 3).collect();
        let mut img = orig.clone();
        img[..3].fill(-1.0);
        assert!(mirror_fill(&mut img, w, h, 1, &known));
        for y in 0..h {
            // columns 2, 1, 0 mirror 4, 5, 6 across column 3
            assert_eq!(&img[y * w..y * w + 3], &[6.0, 5.0, 4.0]);
            assert_eq!(&img[y * w + 3..(y + 1) * w], &orig[y * w + 3..(y + 1) * w]);
        }
        assert!(!mirror_fill(&mut img, w, h, 1, &[false; 24]));
    }

    #[test]
    fn resampling_keeps_flat_colour_and_the_mean() {
        let flat = vec![0.25f32; 37 * 23 * 3];
        for (dw, dh) in [(10, 7), (80, 50)] {
            assert!(resample(&flat, 37, 23, 3, dw, dh).iter().all(|v| (v - 0.25).abs() < 1e-5));
        }
        let ramp: Vec<f32> = (0..64).map(|i| (i % 8) as f32).collect();
        let small = resample(&ramp, 8, 8, 1, 4, 4);
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        assert!((mean(&small) - mean(&ramp)).abs() < 1e-5);
    }

    #[test]
    fn grow_widens_a_hole_by_its_radius() {
        let (w, h) = (20, 20);
        let mut m = vec![false; w * h];
        m[10 * w + 10] = true;
        grow(&mut m, w, h, 3);
        assert_eq!(hole_bounds(&m, w), Some([7, 7, 14, 14]));
    }

    #[test]
    fn a_crop_survives_the_model_round_trip() {
        let (w, h) = (240, 150);
        let rgb: Vec<f32> = (0..w * h).flat_map(|i| [(i % w) as f32 / w as f32, (i / w) as f32 / h as f32, 0.5]).collect();
        let hole: Vec<bool> = (0..w * h).map(|i| (100..130).contains(&(i % w)) && (60..90).contains(&(i / w))).collect();
        let valid: Vec<bool> = (0..w * h).map(|i| i % w >= 10).collect();
        let input = FillInput { width: w, height: h, rgb: &rgb, hole: &hole, valid: Some(&valid) };
        let bounds = input.check().unwrap();
        for variation in 0..3 {
            let p = plan(w, h, bounds, 800, 800, variation);
            let (pic, fill) = to_model(&input, &p, 800, 800);
            let [ox, oy, cw, ch] = p.content;
            // every crop hole pixel lands on a model hole pixel, and no padding is a hole
            let [x0, y0, x1, y1] = p.window;
            for i in (0..w * h).filter(|&i| hole[i]) {
                let (x, y) = ((i % w - x0) as f64 + 0.5, (i / w - y0) as f64 + 0.5);
                let (mx, my) = (ox + (x * cw as f64 / (x1 - x0) as f64) as usize, oy + (y * ch as f64 / (y1 - y0) as f64) as usize);
                assert!(fill[my * 800 + mx]);
            }
            assert!((0..800 * 800).filter(|&i| fill[i]).all(|i| (ox..ox + cw).contains(&(i % 800)) && (oy..oy + ch).contains(&(i / 800))));
            // a model that hands its input back: away from the hole and the invalid edge, the crop comes back
            let out = from_model(&input, &p, &pic).unwrap();
            assert_eq!(out.window, p.window);
            for y in 0..h {
                for x in 20..w {
                    let near_hole = (90..140).contains(&x) && (50..100).contains(&y);
                    let i = (y * w + x) * 3;
                    if !near_hole {
                        assert!((out.rgb[i] - rgb[i]).abs() < 0.02 && (out.rgb[i + 1] - rgb[i + 1]).abs() < 0.02, "{x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn bad_input_is_refused_before_the_helper() {
        let rgb = vec![0.0; 12];
        let none = [false; 4];
        let input = FillInput { width: 2, height: 2, rgb: &rgb, hole: &none, valid: None };
        assert!(matches!(input.check(), Err(RemoveError::BadInput(_))));
        let short = FillInput { width: 3, height: 2, ..input };
        assert!(matches!(short.check(), Err(RemoveError::BadInput(_))));
    }
}
