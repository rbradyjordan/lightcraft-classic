//! (LightCraft Classic) Camera Raw's own per-camera exposure data, read at run time.
//!
//! Camera Raw gives each camera a `BaselineExposure` and adjusts it per raw format. Adobe ships no data file for it:
//! the values are code in Adobe DNG Converter. `packaging/macos/classic-adobe-cameras.py` reads the converter installed
//! on the owner's Mac in place and writes them to `~/Library/Application Support/LightCraft Classic/adobe-cameras.json`
//! (`LIGHTCRAFT_ADOBE_CAMERAS` names another file; empty or `off` turns this off; unit tests read none). The values are
//! Adobe's: they stay on that Mac and are never part of the repository or of a packaged app. Without the file the
//! engine uses the values measured on our rig (`files::load`), then an estimate from the camera's own JPEGs
//! ([`crate::exposure_estimate`]).
//!
//! What Camera Raw adds to a raw's exposure, from the converter's code (checked against its DNGs, Dec 2026):
//! - Fujifilm, the bodies whose RAFs record `RawExposureBias` (the table marks them): the camera's value plus the
//!   rule's offset (−0.5) less the bias. The decoder already turns the bias into the file's baseline exposure, so only
//!   the camera's value plus the offset is added here ([`fujifilm`]).
//! - Canon CR3: the camera's value plus a step per ISO, plus log2 of the stated white level (capped at the body's
//!   nominal white) over the nominal white, above black, rounded to 0.01 as the converter rounds it; the DNG then
//!   declares the nominal white, so a render that scales by the stated white adds that ratio once more ([`canon_cr3`]).
//! - Sony: the camera's value at every ISO; a raw stored as linear RGB is scaled here by a white 512 above the DNG's
//!   ([`sony`]).
//!
//! Other makes are not used: their formats' rules were not read.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;

/// The table's `format` field.
const FORMAT: &str = "lightcraft-classic-adobe-cameras";
/// The table versions this reads.
const VERSION: u32 = 1;
/// How often the file is looked at again (the app writes it in the background on first launch).
const RECHECK: Duration = Duration::from_secs(2);

/// The table the tool writes.
#[derive(Debug, Deserialize)]
pub struct Table {
    format: String,
    version: u32,
    #[serde(default)]
    cameras: Vec<Camera>,
    #[serde(skip)]
    index: std::collections::HashMap<String, usize>,
    #[serde(skip)]
    prefixes: Vec<(String, String, usize)>,
}

/// One camera of the table.
#[derive(Debug, Deserialize)]
pub struct Camera {
    /// Adobe's name (`UniqueCameraModel`): the maker's name, a space, the model.
    pub name: String,
    pub baseline_exposure: f64,
    /// The Exif make and model strings the converter picks this camera by.
    #[serde(default)]
    exif: Vec<ExifName>,
    #[serde(default)]
    fujifilm_bias: Option<FujifilmBias>,
    #[serde(default)]
    canon_cr3: Option<CanonCr3>,
}

#[derive(Debug, Deserialize)]
struct ExifName {
    make: String,
    model: String,
    #[serde(default)]
    prefix: bool,
}

#[derive(Debug, Deserialize)]
struct FujifilmBias {
    offset: f64,
}

#[derive(Debug, Deserialize)]
struct CanonCr3 {
    /// (from ISO, EV): the step from that ISO up (the first also below it); empty: none.
    #[serde(default)]
    iso: Vec<(u32, f64)>,
    nominal_white: Option<f64>,
}

/// The first word of a make or name, lower case ("NIKON CORPORATION" → "nikon").
fn brand(s: &str) -> String {
    s.split_whitespace().next().unwrap_or("").to_ascii_lowercase()
}

fn key(brand: &str, model: &str) -> String {
    format!("{brand}|{}", model.trim().to_ascii_lowercase())
}

impl Table {
    /// Parse and index a table; `None` for another format or version, or no cameras.
    pub fn parse(text: &str) -> Option<Table> {
        let mut t: Table = serde_json::from_str(text).ok()?;
        if t.format != FORMAT || t.version != VERSION || t.cameras.is_empty() {
            return None;
        }
        let mut index = std::collections::HashMap::new();
        let mut prefixes = Vec::new();
        for (i, c) in t.cameras.iter().enumerate() {
            if !c.baseline_exposure.is_finite() {
                continue;
            }
            for e in &c.exif {
                if e.prefix {
                    prefixes.push((brand(&e.make), e.model.trim().to_ascii_lowercase(), i));
                } else {
                    index.entry(key(&brand(&e.make), &e.model)).or_insert(i);
                }
            }
            // "Sony ILCE-7M4" for make SONY, model ILCE-7M4; "Canon EOS R5" for a model that names its maker
            let b = brand(&c.name);
            if let Some(rest) = c.name.trim().split_once(char::is_whitespace).map(|(_, r)| r) {
                index.entry(key(&b, rest)).or_insert(i);
            }
            index.entry(key(&b, &c.name)).or_insert(i);
        }
        t.index = index;
        t.prefixes = prefixes;
        Some(t)
    }

    /// The camera a raw's Exif `make` and `model` name.
    pub fn find(&self, make: Option<&str>, model: &str) -> Option<&Camera> {
        let b = brand(make.unwrap_or(""));
        if b.is_empty() {
            return None;
        }
        if let Some(&i) = self.index.get(&key(&b, model)) {
            return self.cameras.get(i);
        }
        let m = model.trim().to_ascii_lowercase();
        self.prefixes.iter().find(|(pb, p, _)| *pb == b && m.starts_with(p.as_str())).and_then(|(_, _, i)| self.cameras.get(*i))
    }

    pub fn len(&self) -> usize {
        self.cameras.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cameras.is_empty()
    }
}

/// Where the table is read from: `LIGHTCRAFT_ADOBE_CAMERAS` (empty or `off`: nowhere), else the user's Application
/// Support on macOS; nowhere in unit tests.
pub fn path() -> Option<PathBuf> {
    match std::env::var_os("LIGHTCRAFT_ADOBE_CAMERAS") {
        Some(v) if v.is_empty() || v == "off" => None,
        Some(v) => Some(PathBuf::from(v)),
        None if cfg!(test) || !cfg!(target_os = "macos") => None,
        None => Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support/LightCraft Classic/adobe-cameras.json")),
    }
}

struct State {
    checked: Option<Instant>,
    stamp: Option<(u64, SystemTime)>,
    table: Option<Arc<Table>>,
}

static STATE: Mutex<State> = Mutex::new(State { checked: None, stamp: None, table: None });

/// The table, read again when its file changes (looked at no more than every [`RECHECK`]).
pub fn table() -> Option<Arc<Table>> {
    let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    if st.checked.is_some_and(|t| now.saturating_duration_since(t) < RECHECK) {
        return st.table.clone();
    }
    st.checked = Some(now);
    let Some(p) = path() else {
        st.stamp = None;
        st.table = None;
        return None;
    };
    let stamp = std::fs::metadata(&p).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
    if stamp != st.stamp {
        st.stamp = stamp;
        st.table = stamp.and_then(|_| std::fs::read_to_string(&p).ok()).and_then(|t| Table::parse(&t)).map(Arc::new);
    }
    st.table.clone()
}

/// Look at the file again now (the app calls this when it has written it).
pub fn reload() {
    STATE.lock().unwrap_or_else(PoisonError::into_inner).checked = None;
}

/// Identity of the table in use (0: none), for render cache keys: a render of a camera the table newly covers is
/// not the one cached before it.
pub(crate) fn cache_key() -> u64 {
    let _ = table();
    let st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    match (&st.table, st.stamp) {
        (Some(t), Some((len, at))) => {
            let secs = at.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
            lightcraft_preview::Hasher128::new().str("adobe-cameras-v1").u64(len).u64(secs).u64(t.len() as u64).finish().0 as u64
        }
        _ => 0,
    }
}

/// `key` with the Camera Raw data in use folded in ([`cache_key`] and the JPEG estimates); `key` itself when there is
/// none, so a build without it keeps every key it had.
pub(crate) fn folded(key: u64) -> u64 {
    let (a, e) = (cache_key(), crate::exposure_estimate::cache_key());
    if a == 0 && e == 0 {
        return key;
    }
    lightcraft_preview::Hasher128::new().str("with-camera-raw-data").u64(key).u64(a).u64(e).finish().0 as u64
}

/// What the table says about a raw's camera, for a raw format whose rule the engine applies.
pub(crate) enum Rule<'a> {
    /// A Fujifilm body whose RAFs record `RawExposureBias`.
    Fujifilm { offset: f64 },
    /// A Canon body (CR3 raws).
    Canon { iso: &'a [(u32, f64)], nominal_white: Option<f64> },
    /// A Sony body (ARW raws).
    Sony,
}

impl Camera {
    pub(crate) fn rule(&self, make: Option<&str>) -> Option<Rule<'_>> {
        match brand(make.unwrap_or("")).as_str() {
            "fujifilm" => self.fujifilm_bias.as_ref().map(|f| Rule::Fujifilm { offset: f.offset }),
            "canon" => self.canon_cr3.as_ref().map(|c| Rule::Canon { iso: &c.iso, nominal_white: c.nominal_white }),
            "sony" => Some(Rule::Sony),
            _ => None,
        }
    }
}

/// Whether the table covers this camera with a rule the engine applies.
pub(crate) fn covers(make: Option<&str>, model: &str) -> bool {
    table().is_some_and(|t| t.find(make, model).is_some_and(|c| c.rule(make).is_some()))
}

/// Camera Raw's exposure for a decoded raw over its own white level and baseline exposure ([`crate::files`]'s
/// `camera_raw_exposure`), from the table; `None` when it has no rule for this raw.
pub(crate) fn exposure(raw: &lightcraft_raw::RawImage) -> Option<f64> {
    use lightcraft_raw::RawFormat;
    let t = table()?;
    let model = raw.metadata.model.as_deref()?;
    let make = raw.metadata.make.as_deref();
    let cam = t.find(make, model)?;
    let v = cam.baseline_exposure;
    let (black, white) = (f64::from(raw.black.mean()), f64::from(raw.white_at(0)));
    match (cam.rule(make)?, raw.format) {
        // without the bias recorded the file is from a body or firmware the rule does not describe
        (Rule::Fujifilm { offset }, RawFormat::Raf) if raw.color.baseline_exposure != 0.0 => Some(fujifilm(v, offset)),
        (Rule::Canon { iso, nominal_white }, RawFormat::Cr3) => canon_cr3(v, iso, nominal_white, raw.metadata.iso, black, white, raw.color.baseline_exposure),
        (Rule::Sony, RawFormat::Arw) => Some(sony(v, raw.cpp == 3, black, white)),
        _ => None,
    }
}

/// Fujifilm: the camera's value plus the rule's offset (the file's baseline exposure already holds −`RawExposureBias`).
pub(crate) fn fujifilm(v: f64, offset: f64) -> f64 {
    v + offset
}

/// Rounded to 0.01, as the converter stores `BaselineExposure`.
fn hundredths(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Canon CR3 ([module docs](self)): `black` and `white` are the decoded raw's levels and `file_ev` its own baseline
/// exposure, which holds only the stops the decoder raised a too-low stated white by (the stated white is recovered
/// from them). `None` for a body stepped by ISO when the ISO is unknown, or levels that make no sense.
pub(crate) fn canon_cr3(v: f64, steps: &[(u32, f64)], nominal: Option<f64>, iso: Option<u32>, black: f64, white: f64, file_ev: f64) -> Option<f64> {
    let step = match (steps, iso) {
        ([], _) => 0.0,
        (_, None) => return None,
        (_, Some(iso)) => steps.iter().rev().find(|(at, _)| *at <= iso).or(steps.first()).map_or(0.0, |s| s.1),
    };
    let stated = black + (white - black) / 2f64.powf(file_ev);
    if !(stated > black && stated.is_finite()) {
        return None;
    }
    Some(match nominal {
        Some(n) if n > black => {
            let adobe = hundredths(v + step + ((stated.min(n) - black) / (n - black)).log2());
            adobe + ((stated - black) / (n - black)).log2()
        }
        _ => hundredths(v + step),
    })
}

/// Sony: the camera's value; a raw stored as linear RGB (`linear`) is scaled by a white 512 over the DNG's.
pub(crate) fn sony(v: f64, linear: bool, black: f64, white: f64) -> f64 {
    let dng = white - 512.0;
    if linear && dng > black { v + ((white - black) / (dng - black)).log2() } else { v }
}

/// Where Adobe DNG Converter is installed.
pub const CONVERTER: &str = "/Applications/Adobe DNG Converter.app";

/// The tool that reads it (`packaging/macos/classic-adobe-cameras.py`), built into the app: the code is ours, and what
/// it reads stays on this Mac.
const TOOL: &str = include_str!("../../../packaging/macos/classic-adobe-cameras.py");

/// How reading the converter went, for Settings and the Setup Assistant.
#[derive(Clone, Debug, PartialEq)]
pub enum ReadStatus {
    /// Not looked at yet this run.
    Idle,
    /// No table is wanted (`LIGHTCRAFT_ADOBE_CAMERAS=off`).
    Off,
    /// Adobe DNG Converter is not installed.
    NoConverter,
    /// No Python to run the tool with (the system's needs the command line developer tools).
    NoPython,
    Reading,
    /// The table is there, for this many cameras.
    Done(usize),
    Failed(String),
}

static STATUS: Mutex<ReadStatus> = Mutex::new(ReadStatus::Idle);

fn set_status(s: ReadStatus) {
    *STATUS.lock().unwrap_or_else(PoisonError::into_inner) = s;
}

/// How reading the converter went.
pub fn read_status() -> ReadStatus {
    STATUS.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The converter's program file.
fn converter_binary() -> PathBuf {
    std::path::Path::new(CONVERTER).join("Contents/MacOS/Adobe DNG Converter")
}

/// Whether the table at `out` was written from the converter as it is now installed (`binary`'s size and time).
fn table_is_current(out: &std::path::Path, binary: &std::fs::Metadata) -> Option<usize> {
    let text = std::fs::read_to_string(out).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let src = v.get("source")?;
    let mtime = binary.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    let same = src.get("binary_size")?.as_u64()? == binary.len() && src.get("binary_mtime")?.as_u64()? == mtime;
    same.then(|| Table::parse(&text).map(|t| t.len())).flatten()
}

/// A Python 3 to run the tool with. The system's `/usr/bin/python3` is a stub that asks to install the command line
/// developer tools when they are missing, so it is used only when `xcode-select -p` names a folder that exists.
fn python() -> Option<PathBuf> {
    let dev = std::process::Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()));
    if dev.is_some_and(|d| d.is_dir()) && std::path::Path::new("/usr/bin/python3").exists() {
        return Some("/usr/bin/python3".into());
    }
    ["/opt/homebrew/bin/python3", "/usr/local/bin/python3"].into_iter().map(PathBuf::from).find(|p| p.exists())
}

/// Run the tool once: write the table to `out` from the converter. Returns the number of cameras.
fn run_tool(python: &std::path::Path, out: &std::path::Path) -> Result<usize, String> {
    let script = std::env::temp_dir().join(format!("lightcraft-classic-adobe-cameras-{}.py", std::process::id()));
    std::fs::write(&script, TOOL).map_err(|e| format!("could not write the tool: {e}"))?;
    let child = std::process::Command::new(python)
        .arg("-I")
        .arg(&script)
        .arg("--app")
        .arg(CONVERTER)
        .arg("-o")
        .arg(out)
        .arg("--quiet")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let result = child.map_err(|e| format!("could not start Python: {e}")).and_then(|mut child| {
        // the tool takes a few seconds; one that hangs is stopped
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if started.elapsed() > Duration::from_secs(300) => {
                    let _ = child.kill();
                    return Err("the tool took too long".into());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => return Err(e.to_string()),
            }
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("the tool failed").to_string())
        }
    });
    let _ = std::fs::remove_file(&script);
    result?;
    let text = std::fs::read_to_string(out).map_err(|e| e.to_string())?;
    Table::parse(&text).map(|t| t.len()).ok_or_else(|| "the tool wrote no usable table".into())
}

/// (LightCraft Classic) Read Camera Raw's per-camera data from the owner's Adobe DNG Converter in the background, when
/// the table is missing or was written from another version of the converter (`again`: whatever it holds). Once per
/// run unless `again`. The engine picks the table up as soon as it is written ([`table`]).
pub fn read_in_background(again: bool) {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::AcqRel) && !again {
        return;
    }
    if read_status() == ReadStatus::Reading {
        return;
    }
    let Some(out) = path() else {
        set_status(ReadStatus::Off);
        return;
    };
    let Ok(binary) = std::fs::metadata(converter_binary()) else {
        set_status(ReadStatus::NoConverter);
        return;
    };
    if !again && let Some(n) = table_is_current(&out, &binary) {
        set_status(ReadStatus::Done(n));
        return;
    }
    let Some(python) = python() else {
        set_status(ReadStatus::NoPython);
        return;
    };
    set_status(ReadStatus::Reading);
    let spawned = std::thread::Builder::new().name("adobe-cameras".into()).spawn(move || {
        let status = match run_tool(&python, &out) {
            Ok(n) => ReadStatus::Done(n),
            Err(e) => ReadStatus::Failed(e),
        };
        log::info!("Camera Raw camera data from Adobe DNG Converter: {status:?}");
        set_status(status);
        reload();
    });
    if spawned.is_err() {
        set_status(ReadStatus::Failed("no thread".into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table as the tool writes it, cut to the cameras the tests use (the values are the converter's for them).
    fn sample() -> Table {
        Table::parse(
            r#"{"format": "lightcraft-classic-adobe-cameras", "version": 1, "cameras": [
              {"id": 119, "name": "Canon EOS R5 Mark II", "baseline_exposure": 0.66, "exif": [{"make": "Canon", "model": "Canon EOS R5m2"}],
               "canon_cr3": {"iso": [[50, -0.85], [64, 0.0], [400, -0.15]], "nominal_white": 16384}},
              {"id": 120, "name": "Canon EOS R5 C", "baseline_exposure": 0.75, "exif": [{"make": "Canon", "model": "Canon EOS R5 C"}],
               "canon_cr3": {"iso": [[50, -0.85], [64, 0.0], [100, 0.15], [125, 0.05], [320, 0.0], [1250, -0.15]], "nominal_white": 16384}},
              {"id": 172, "name": "Fujifilm X100VI", "baseline_exposure": -0.2, "exif": [{"make": "FUJIFILM", "model": "X100VI"}], "fujifilm_bias": {"offset": -0.5}},
              {"id": 206, "name": "Fujifilm X-T2", "baseline_exposure": 0.15, "exif": [{"make": "FUJIFILM", "model": "X-T2"}]},
              {"id": 696, "name": "Sony ILCE-7M4", "baseline_exposure": 0.35},
              {"id": 390, "name": "Nikon Z 6_2", "baseline_exposure": 0.0, "exif": [{"make": "NIKON CORPORATION", "model": "NIKON Z 6_2"}]},
              {"id": 9, "name": "Canon EOS 5D", "baseline_exposure": 0.25, "exif": [{"make": "Canon", "model": "Canon EOS 5D", "prefix": true}]}
            ]}"#,
        )
        .expect("sample table")
    }

    #[test]
    fn a_table_finds_cameras_by_their_exif_names_and_adobes_names() {
        let t = sample();
        let name = |make: &str, model: &str| t.find(Some(make), model).map(|c| c.name.as_str());
        assert_eq!(name("Canon", "Canon EOS R5m2"), Some("Canon EOS R5 Mark II"));
        assert_eq!(name("FUJIFILM", "X100VI"), Some("Fujifilm X100VI"));
        assert_eq!(name("SONY", "ILCE-7M4"), Some("Sony ILCE-7M4"), "by Adobe's name: the converter picks Sony bodies by number");
        assert_eq!(name("Canon", "Canon EOS R5 C"), Some("Canon EOS R5 C"));
        assert_eq!(name("Canon", "Canon EOS 5D Mark IV"), Some("Canon EOS 5D"), "a prefix test");
        assert_eq!(name("SONY", "X100VI"), None, "the make must be the camera's");
        assert_eq!(t.find(None, "X100VI").map(|c| c.name.as_str()), None);
        assert!(Table::parse(r#"{"format": "other", "version": 1, "cameras": []}"#).is_none());
        assert!(Table::parse(r#"{"format": "lightcraft-classic-adobe-cameras", "version": 2, "cameras": [{"name": "A B", "baseline_exposure": 0}]}"#).is_none());
    }

    #[test]
    fn only_the_rules_read_from_the_converter_apply() {
        let t = sample();
        let rule = |make: &str, model: &str| t.find(Some(make), model).and_then(|c| c.rule(Some(make))).map(|r| matches!(r, Rule::Fujifilm { .. }));
        assert_eq!(rule("FUJIFILM", "X100VI"), Some(true));
        assert_eq!(rule("FUJIFILM", "X-T2"), None, "a body without the bias rule");
        assert_eq!(rule("NIKON CORPORATION", "NIKON Z 6_2"), None, "a make whose rules were not read");
        assert_eq!(rule("SONY", "ILCE-7M4"), Some(false));
    }

    /// The values the engine measured on the rig for these bodies (`files::load`'s table) come out of Adobe's own:
    /// R5 Mark II levels from its raws (ISO 100: black 512, stated white 14008; ISO 125: black 512, white 14888;
    /// ISO 800: black 2048, white 14888), X100VI and X-T30 II at −0.70 / −0.60, the ILCE-7M4's linear raws at 0.397.
    #[test]
    fn adobes_values_reproduce_the_measured_ones() {
        let r5m2 = [(50, -0.85), (64, 0.0), (400, -0.15)];
        let c = |iso, black, white, ev| canon_cr3(0.66, &r5m2, Some(16384.0), Some(iso), black, white, ev).unwrap();
        assert!((c(100, 512.0, 14008.0, 0.0) - 0.196).abs() < 0.006, "{}", c(100, 512.0, 14008.0, 0.0));
        assert!((c(125, 512.0, 14888.0, 0.0) - 0.377).abs() < 0.006, "{}", c(125, 512.0, 14888.0, 0.0));
        assert!((c(800, 2048.0, 14888.0, 0.0) - 0.191).abs() < 0.006, "{}", c(800, 2048.0, 14888.0, 0.0));
        // the decoder's raised white (and the stops it added for it) give the same
        let raised = 512.0 + (14008.0 - 512.0) * 2f64.powf(0.2);
        assert!((c(100, 512.0, raised, 0.2) - c(100, 512.0, 14008.0, 0.0)).abs() < 1e-9);
        // DNG Converter's BaselineExposure for these files: 0.43 at ISO 100, 0.35 at ISO 800 (white 16384 in the DNG)
        assert!((c(100, 512.0, 14008.0, 0.0) - (0.43 + (13496.0f64 / 15872.0).log2())).abs() < 1e-9);
        assert!((c(800, 2048.0, 14888.0, 0.0) - (0.35 + (12840.0f64 / 14336.0).log2())).abs() < 1e-9);
        assert_eq!(canon_cr3(0.66, &r5m2, Some(16384.0), None, 512.0, 14008.0, 0.0), None, "stepped by ISO: the ISO is needed");
        assert_eq!(canon_cr3(0.5, &[], None, None, 512.0, 14008.0, 0.0), Some(0.5));
        assert!((fujifilm(-0.2, -0.5) - -0.70).abs() < 1e-12);
        assert!((fujifilm(-0.1, -0.5) - -0.60).abs() < 1e-12);
        assert!((fujifilm(-0.15, -0.5) - -0.65).abs() < 1e-12);
        assert!((sony(0.35, true, 1024.0, 16895.0) - 0.397).abs() < 0.001);
        assert_eq!(sony(0.35, false, 512.0, 16383.0), 0.35);
    }

    /// The app's own run of the tool against the installed converter, writing where `LIGHTCRAFT_ADOBE_CAMERAS` says
    /// (never the user's folder: unit tests have no default path). Run by hand:
    /// `LIGHTCRAFT_ADOBE_CAMERAS=/tmp/x.json cargo test -p lightcraft-engine reads_the_installed_converter -- --ignored`.
    #[test]
    #[ignore = "needs Adobe DNG Converter and LIGHTCRAFT_ADOBE_CAMERAS"]
    fn reads_the_installed_converter() {
        let Some(out) = path() else { return };
        if !converter_binary().exists() {
            return;
        }
        let _ = std::fs::remove_file(&out);
        read_in_background(true);
        let started = Instant::now();
        while read_status() == ReadStatus::Reading && started.elapsed() < Duration::from_secs(120) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let ReadStatus::Done(n) = read_status() else { panic!("{:?}", read_status()) };
        assert!(n > 500, "{n} cameras");
        let t = table().expect("the table it wrote");
        assert!(t.find(Some("FUJIFILM"), "X100VI").is_some_and(|c| (c.baseline_exposure - -0.2).abs() < 1e-9));
        assert!(t.find(Some("SONY"), "ILCE-7M4").is_some_and(|c| (c.baseline_exposure - 0.35).abs() < 1e-9));
        // the table records the converter it came from: a later launch finds it current and leaves it alone
        let binary = std::fs::metadata(converter_binary()).unwrap();
        assert_eq!(table_is_current(&out, &binary), Some(n));
    }

    #[test]
    fn no_file_no_table() {
        // unit tests read no file unless LIGHTCRAFT_ADOBE_CAMERAS names one
        if std::env::var_os("LIGHTCRAFT_ADOBE_CAMERAS").is_none() {
            assert!(path().is_none());
            assert!(table().is_none());
            assert_eq!(cache_key(), 0);
            assert_eq!(folded(42), 42);
        }
    }
}
