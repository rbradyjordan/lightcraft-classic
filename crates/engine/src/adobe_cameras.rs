//! (LightCraft Classic) Camera Raw's own per-camera exposure data, read at run time.
//!
//! Camera Raw gives each camera a `BaselineExposure` and adjusts it per raw format. Adobe ships no data file for it:
//! the values are code in Adobe DNG Converter. `packaging/macos/classic-adobe-cameras.py` reads the converter installed
//! on the owner's Mac in place and writes them to `~/Library/Application Support/LightCraft Classic/adobe-cameras.json`
//! (`LIGHTCRAFT_ADOBE_CAMERAS` names another file; empty or `off` turns this off; tests read none,
//! [`crate::host_data_off`]). The values are
//! Adobe's: they stay on that Mac and are never part of the repository or of a packaged app. Without the file the
//! engine uses the values measured on our rig (`files::load`), then an estimate from the camera's own JPEGs
//! ([`crate::exposure_estimate`]).
//!
//! What Camera Raw adds to a raw's exposure, from the converter's code (checked against its DNGs, Dec 2026):
//! - Fujifilm, the bodies whose RAFs record `RawExposureBias` (the table marks them): the camera's value plus the
//!   rule's offset less the bias. The decoder already turns the bias into the file's baseline exposure, so only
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

/// A model name with Canon's "m2" .. "m5" suffix written as Adobe writes it ("Canon EOS R6m2" → "Canon EOS R6 Mark II");
/// `None` without one.
fn mark_name(model: &str) -> Option<String> {
    let model = model.trim();
    [("m2", "II"), ("m3", "III"), ("m4", "IV"), ("m5", "V")].iter().find_map(|(n, roman)| {
        model.strip_suffix(n).filter(|h| h.ends_with(|c: char| c.is_ascii_digit())).map(|head| format!("{head} Mark {roman}"))
    })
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
        // Canon writes "EOS R6m2" where the converter's name test (and Adobe's name) has the "EOS R6 Mark II"
        if let Some(&i) = mark_name(model).and_then(|m| self.index.get(&key(&b, &m))) {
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
/// Support on macOS; nowhere in tests ([`crate::host_data_off`]).
pub fn path() -> Option<PathBuf> {
    match std::env::var_os("LIGHTCRAFT_ADOBE_CAMERAS") {
        Some(v) if v.is_empty() || v == "off" => None,
        Some(v) => Some(PathBuf::from(v)),
        None if crate::host_data_off() || !cfg!(target_os = "macos") => None,
        None => Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support/LightCraft Classic/adobe-cameras.json")),
    }
}

struct State {
    checked: Option<Instant>,
    stamp: Option<(u64, SystemTime)>,
    table: Option<Arc<Table>>,
    /// A hash of the table file's text (0: none): the same table written again (Setup's Read Again) keeps it.
    content: u64,
}

static STATE: Mutex<State> = Mutex::new(State { checked: None, stamp: None, table: None, content: 0 });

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
        st.content = 0;
        return None;
    };
    let stamp = std::fs::metadata(&p).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
    if stamp != st.stamp {
        st.stamp = stamp;
        let text = stamp.and_then(|_| std::fs::read_to_string(&p).ok());
        st.table = text.as_deref().and_then(Table::parse).map(Arc::new);
        st.content = match (&st.table, &text) {
            (Some(_), Some(t)) => lightcraft_preview::Hasher128::new().str("adobe-cameras-v2").str(t).finish().0 as u64 | 1,
            _ => 0,
        };
    }
    st.table.clone()
}

/// Look at the file again now (the app calls this when it has written it).
pub fn reload() {
    STATE.lock().unwrap_or_else(PoisonError::into_inner).checked = None;
}

/// Identity of the table in use (0: none): a hash of its text, so writing the same table again changes nothing.
/// Only the smart previews' folder check takes it whole ([`folded`]); renders take their own camera's part
/// ([`camera_key`], through `files::camera_raw_key`).
pub(crate) fn cache_key() -> u64 {
    let _ = table();
    STATE.lock().unwrap_or_else(PoisonError::into_inner).content
}

/// What the table says about one camera (0: nothing), for the render keys of that camera's photos alone: a table that
/// newly covers, or changes, one camera re-renders that camera's photos and no others.
pub(crate) fn camera_key(make: Option<&str>, model: &str) -> u64 {
    let Some(t) = table() else { return 0 };
    let Some(c) = t.find(make, model).filter(|c| c.rule(make).is_some()) else { return 0 };
    lightcraft_preview::Hasher128::new().str("adobe-camera-v1").str(&format!("{c:?}")).finish().0 as u64 | 1
}

/// `key` with all the Camera Raw data in use folded in ([`cache_key`] and the JPEG estimates); `key` itself when there
/// is none, so a build without it keeps every key it had. For the smart previews' folder check: a change sends it
/// through the folder again, where only the proxies of the cameras that changed are rebuilt.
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
        (Rule::Canon { iso, nominal_white }, RawFormat::Cr3) => {
            let ev = canon_cr3(v, iso, nominal_white, raw.metadata.iso, black, white, raw.color.baseline_exposure)?;
            Some(if keeps_stated_white(&cam.name) { ev - declared_nominal(nominal_white, black, white, raw.color.baseline_exposure) } else { ev })
        }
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

/// Canon bodies whose CR3s Adobe DNG Converter writes with the raw's own stated white level rather than the body's
/// nominal one (the `BaselineExposure` follows the same rule as the others). Found by converting raws on our rig, Dec 14
/// 2026: the EOS R (ISO 125 and 800: whites 14008 and 14448 kept) and the EOS R6 Mark II (ISO 100: 14008 kept), where the
/// R5, R5 Mark II, R5 C, R6, R7 and R50 V declare 16384 at every ISO tried. Camera Raw's own renders of these raws sit at
/// the stated white too (0.12 and 0.23 EV brighter than at the nominal one, which the app's renders were by).
fn keeps_stated_white(name: &str) -> bool {
    matches!(name.trim(), "Canon EOS R" | "Canon EOS R6 Mark II")
}

/// The second term of [`canon_cr3`]: log2 of the stated white over the nominal one (above black), which a body that keeps
/// its stated white ([`keeps_stated_white`]) does not take; 0 without a nominal white or with levels that make no sense.
fn declared_nominal(nominal: Option<f64>, black: f64, white: f64, file_ev: f64) -> f64 {
    let stated = black + (white - black) / 2f64.powf(file_ev);
    match nominal {
        Some(n) if n > black && stated > black && stated.is_finite() => ((stated - black) / (n - black)).log2(),
        _ => 0.0,
    }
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
            let stderr = String::from_utf8_lossy(&out.stderr);
            log::warn!("Adobe DNG Converter camera data tool failed:\n{}", stderr.trim());
            // the tool's last line says what went wrong in words
            let last = stderr.trim().lines().last().unwrap_or("the tool failed");
            Err(last.strip_prefix("classic-adobe-cameras: ").unwrap_or(last).to_string())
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

    /// A table as the tool writes it, with made-up cameras and values (Adobe's own stay on the owner's Mac: the
    /// ignored test below checks them against our measurements, reading the converter at run time).
    fn sample() -> Table {
        Table::parse(
            r#"{"format": "lightcraft-classic-adobe-cameras", "version": 1, "cameras": [
              {"id": 1, "name": "Canon EOS Test", "baseline_exposure": 0.5, "exif": [{"make": "Canon", "model": "Canon EOS Tst"}],
               "canon_cr3": {"iso": [[50, -0.5], [80, 0.0], [500, -0.25]], "nominal_white": 16000}},
              {"id": 2, "name": "Canon EOS Test C", "baseline_exposure": 0.4, "exif": [{"make": "Canon", "model": "Canon EOS Test C"}],
               "canon_cr3": {"iso": [[50, -0.5], [80, 0.0], [200, 0.1]], "nominal_white": 16000}},
              {"id": 3, "name": "Fujifilm X-Test", "baseline_exposure": -0.3, "exif": [{"make": "FUJIFILM", "model": "X-Test"}], "fujifilm_bias": {"offset": -0.4}},
              {"id": 4, "name": "Fujifilm X-Plain", "baseline_exposure": 0.2, "exif": [{"make": "FUJIFILM", "model": "X-Plain"}]},
              {"id": 5, "name": "Sony ILCE-TEST", "baseline_exposure": 0.3},
              {"id": 6, "name": "Nikon Z Test", "baseline_exposure": 0.0, "exif": [{"make": "NIKON CORPORATION", "model": "NIKON Z Test"}]},
              {"id": 7, "name": "Canon EOS Prefix", "baseline_exposure": 0.1, "exif": [{"make": "Canon", "model": "Canon EOS Prefix", "prefix": true}]}
            ]}"#,
        )
        .expect("sample table")
    }

    #[test]
    fn a_table_finds_cameras_by_their_exif_names_and_adobes_names() {
        let t = sample();
        let name = |make: &str, model: &str| t.find(Some(make), model).map(|c| c.name.as_str());
        assert_eq!(name("Canon", "Canon EOS Tst"), Some("Canon EOS Test"));
        assert_eq!(name("FUJIFILM", "X-Test"), Some("Fujifilm X-Test"));
        assert_eq!(name("SONY", "ILCE-TEST"), Some("Sony ILCE-TEST"), "by Adobe's name: the converter picks Sony bodies by number");
        assert_eq!(name("Canon", "Canon EOS Test C"), Some("Canon EOS Test C"));
        assert_eq!(name("Canon", "Canon EOS Prefix Mark IV"), Some("Canon EOS Prefix"), "a prefix test");
        assert_eq!(name("SONY", "X-Test"), None, "the make must be the camera's");
        assert_eq!(t.find(None, "X-Test").map(|c| c.name.as_str()), None);
        assert!(Table::parse(r#"{"format": "other", "version": 1, "cameras": []}"#).is_none());
        assert!(Table::parse(r#"{"format": "lightcraft-classic-adobe-cameras", "version": 2, "cameras": [{"name": "A B", "baseline_exposure": 0}]}"#).is_none());
    }

    #[test]
    fn a_mark_shortened_in_exif_finds_adobes_mark_name() {
        assert_eq!(mark_name("Canon EOS R6m2").as_deref(), Some("Canon EOS R6 Mark II"));
        assert_eq!(mark_name("Canon EOS R5m2 ").as_deref(), Some("Canon EOS R5 Mark II"));
        assert_eq!(mark_name("Canon EOS-1D X m3").as_deref(), None, "only right after the model number");
        assert_eq!(mark_name("Canon EOS R6").as_deref(), None);
        assert_eq!(mark_name("m2").as_deref(), None);
        let t = Table::parse(
            r#"{"format": "lightcraft-classic-adobe-cameras", "version": 1, "cameras": [
              {"id": 1, "name": "Canon EOS R6 Mark II", "baseline_exposure": 0.0, "exif": [{"make": "Canon", "model": "Canon EOS R6 Mark II"}]}
            ]}"#,
        )
        .expect("table");
        assert_eq!(t.find(Some("Canon"), "Canon EOS R6m2").map(|c| c.name.as_str()), Some("Canon EOS R6 Mark II"));
        assert!(t.find(Some("Canon"), "Canon EOS R6m3").is_none());
    }

    #[test]
    fn the_eos_r_and_r6_mark_ii_keep_their_stated_white() {
        assert!(keeps_stated_white("Canon EOS R") && keeps_stated_white("Canon EOS R6 Mark II"));
        assert!(!keeps_stated_white("Canon EOS R5 Mark II") && !keeps_stated_white("Canon EOS R6") && !keeps_stated_white("Canon EOS RP"));
        // EOS R, ISO 125: decoded white 16383 at a file exposure of 0.234 (stated 14008), black 509.75, nominal 16383:
        // DNG Converter writes BaselineExposure 0.38 = the camera's value alone, the nominal term dropped
        let (black, white, file_ev) = (509.75, 16383.0, 0.234);
        let term = declared_nominal(Some(16383.0), black, white, file_ev);
        assert!((term + 0.234).abs() < 1e-9, "{term}");
        assert_eq!(declared_nominal(None, black, white, file_ev), 0.0);
        assert_eq!(declared_nominal(Some(100.0), black, white, file_ev), 0.0, "a nominal white below black");
        assert_eq!(declared_nominal(Some(16383.0), black, white, 0.0), 0.0, "stated at the nominal white");
    }

    #[test]
    fn only_the_rules_read_from_the_converter_apply() {
        let t = sample();
        let rule = |make: &str, model: &str| t.find(Some(make), model).and_then(|c| c.rule(Some(make))).map(|r| matches!(r, Rule::Fujifilm { .. }));
        assert_eq!(rule("FUJIFILM", "X-Test"), Some(true));
        assert_eq!(rule("FUJIFILM", "X-Plain"), None, "a body without the bias rule");
        assert_eq!(rule("NIKON CORPORATION", "NIKON Z Test"), None, "a make whose rules were not read");
        assert_eq!(rule("SONY", "ILCE-TEST"), Some(false));
    }

    /// The rules' arithmetic, on made-up values.
    #[test]
    fn the_rules_add_up() {
        let steps = [(50, -0.5), (80, 0.0), (500, -0.25)];
        let c = |iso, black, white, ev| canon_cr3(0.5, &steps, Some(16000.0), Some(iso), black, white, ev).unwrap();
        // the camera's value, the ISO's step and the stated white over the nominal one, rounded as the converter
        // rounds, then the stated white over the nominal once more
        let expect = |step: f64, black: f64, white: f64| {
            let ratio = (white - black) / (16000.0 - black);
            hundredths(0.5 + step + ratio.log2()) + ratio.log2()
        };
        assert!((c(100, 500.0, 14000.0, 0.0) - expect(0.0, 500.0, 14000.0)).abs() < 1e-12);
        assert!((c(800, 2000.0, 15000.0, 0.0) - expect(-0.25, 2000.0, 15000.0)).abs() < 1e-12);
        assert!((c(40, 500.0, 14000.0, 0.0) - expect(-0.5, 500.0, 14000.0)).abs() < 1e-12, "below the first step: the first");
        // the decoder's raised white (and the stops it added for it) give the same
        let raised = 500.0 + (14000.0 - 500.0) * 2f64.powf(0.2);
        assert!((c(100, 500.0, raised, 0.2) - c(100, 500.0, 14000.0, 0.0)).abs() < 1e-9);
        // a stated white above the nominal one is capped at it in the rounded part
        assert!((c(100, 500.0, 17000.0, 0.0) - (0.5 + (16500.0f64 / 15500.0).log2())).abs() < 1e-9);
        assert_eq!(canon_cr3(0.5, &steps, Some(16000.0), None, 500.0, 14000.0, 0.0), None, "stepped by ISO: the ISO is needed");
        assert_eq!(canon_cr3(0.5, &[], None, None, 500.0, 14000.0, 0.0), Some(0.5));
        assert!((fujifilm(-0.3, -0.4) - -0.70).abs() < 1e-12);
        assert!((sony(0.3, true, 1024.0, 16896.0) - (0.3 + (15872.0f64 / 15360.0).log2())).abs() < 1e-12);
        assert_eq!(sony(0.3, false, 512.0, 16383.0), 0.3);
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
        // what the converter's values give reproduces what we measured on the rig (`files::load`'s table): the R5
        // Mark II from its raws' levels (ISO 100: black 512, stated white 14008; ISO 125: black 512, white 14888;
        // ISO 800: black 2048, white 14888), the X100VI and X-T30 II at −0.70 / −0.60, the ILCE-7M4's linear raws at
        // 0.397
        let r5 = t.find(Some("Canon"), "Canon EOS R5m2").expect("R5 Mark II");
        let Some(Rule::Canon { iso, nominal_white }) = r5.rule(Some("Canon")) else { panic!("R5 Mark II rule") };
        let c = |at, black, white| canon_cr3(r5.baseline_exposure, iso, nominal_white, Some(at), black, white, 0.0).unwrap();
        assert!((c(100, 512.0, 14008.0) - 0.196).abs() < 0.006, "{}", c(100, 512.0, 14008.0));
        assert!((c(125, 512.0, 14888.0) - 0.377).abs() < 0.006, "{}", c(125, 512.0, 14888.0));
        assert!((c(800, 2048.0, 14888.0) - 0.191).abs() < 0.006, "{}", c(800, 2048.0, 14888.0));
        for (model, measured) in [("X100VI", -0.70), ("X-T30 II", -0.60)] {
            let cam = t.find(Some("FUJIFILM"), model).expect(model);
            let Some(Rule::Fujifilm { offset }) = cam.rule(Some("FUJIFILM")) else { panic!("{model} rule") };
            assert!((fujifilm(cam.baseline_exposure, offset) - measured).abs() < 0.02, "{model}");
        }
        let a7 = t.find(Some("SONY"), "ILCE-7M4").expect("ILCE-7M4");
        assert!((sony(a7.baseline_exposure, true, 1024.0, 16895.0) - 0.397).abs() < 0.01);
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
