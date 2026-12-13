//! LightCraft Classic: Machine Learning Presets.
//!
//! For the photo being edited, presets worked out from this library's own edits: what the owner did to photos
//! taken in the same situation (camera, lens, ISO, time of day, flash), what they do to most photos, what they have
//! been doing lately, and a starting point from general practice for that kind of photo. Each is a partial set of
//! Develop settings (the taste controls only: never white balance, crop, masks or corrections), named from what it
//! does ("Night · Punchy & Faded"). It is nearest-neighbour statistics over the catalog, computed on this computer
//! each time it is asked for; nothing is trained elsewhere and nothing leaves.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, Weak};

use lightcraft_catalog::Photo;
use lightcraft_develop::DevelopSettings;
use serde_json::{Map, Value, json};

use crate::Session;

/// The group saved suggestions go to in the Presets panel.
pub const GROUP: &str = "Machine Learning Presets";

/// The sections whose numbers are taste (what a preset should carry).
const TASTE: [&str; 12] =
    ["light.", "color.", "curve.", "effects.", "grain.", "vignette.", "grading.", "calibration.", "mixer.", "bw_mix.", "detail.", "profile.amount"];

/// The situation a photo was taken in.
#[derive(Clone, Debug, PartialEq)]
struct Context {
    camera: String,
    lens: String,
    /// 0 low (under 800), 1 middle, 2 high (3200 and up); `None` unknown.
    iso: Option<u8>,
    /// 0 night, 1 golden hour, 2 day.
    hour: Option<u8>,
    /// 0 wide (under 35 mm), 1 normal, 2 long (85 mm and up).
    focal: Option<u8>,
    flash: bool,
}

fn context(p: &Photo) -> Context {
    let hour = p.captured.as_deref().and_then(|c| c.get(11..13)).and_then(|h| h.parse::<u8>().ok()).map(|h| match h {
        21..=23 | 0..=5 => 0,
        6..=8 | 17..=20 => 1,
        _ => 2,
    });
    Context {
        camera: p.meta.camera.clone(),
        lens: p.meta.lens.clone(),
        iso: p.meta.iso.map(|i| if i < 800 { 0 } else if i < 3200 { 1 } else { 2 }),
        hour,
        focal: p.meta.focal_mm.map(|f| if f < 35.0 { 0 } else if f < 85.0 { 1 } else { 2 }),
        flash: p.meta.flash == Some(true),
    }
}

impl Context {
    /// How alike two situations are, 0..9.
    fn alike(&self, o: &Context) -> u32 {
        let band = |a: Option<u8>, b: Option<u8>, full: u32| match (a, b) {
            (Some(a), Some(b)) if a == b => full,
            (Some(a), Some(b)) if a.abs_diff(b) == 1 => full / 2,
            _ => 0,
        };
        (!self.camera.is_empty() && self.camera == o.camera) as u32 * 2
            + (!self.lens.is_empty() && self.lens == o.lens) as u32
            + band(self.iso, o.iso, 2)
            + band(self.hour, o.hour, 2)
            + band(self.focal, o.focal, 1)
            + (self.flash == o.flash) as u32
    }

    /// The situation in a word or two, for a name.
    fn word(&self) -> &'static str {
        match (self.flash, self.hour, self.iso) {
            (true, _, _) => "Flash",
            (_, Some(0), _) => "Night",
            (_, _, Some(2)) => "Low Light",
            (_, Some(1), _) => "Golden Hour",
            (_, Some(2), _) => "Daylight",
            _ => "This Camera",
        }
    }

    fn words(&self) -> Vec<String> {
        let mut v = Vec::new();
        if !self.camera.is_empty() {
            v.push(self.camera.clone());
        }
        match self.hour {
            Some(0) => v.push("night".into()),
            Some(1) => v.push("golden hour".into()),
            Some(2) => v.push("daylight".into()),
            _ => {}
        }
        match self.iso {
            Some(0) => v.push("low ISO".into()),
            Some(1) => v.push("middle ISO".into()),
            Some(2) => v.push("high ISO".into()),
            _ => {}
        }
        match self.focal {
            Some(0) => v.push("wide".into()),
            Some(2) => v.push("long lens".into()),
            _ => {}
        }
        if self.flash {
            v.push("flash".into());
        }
        v
    }
}

/// What the owner changed on a photo, the taste controls only: `(path, value)` leaves and the profile.
type Taste = (Vec<(String, f64)>, Value);

/// What the owner changed from `base` to `develop`, the taste controls only; `None` when nothing changed.
fn taste(develop: &DevelopSettings, base: &DevelopSettings) -> Option<Taste> {
    if *develop == *base {
        return None;
    }
    let v = serde_json::to_value(develop).ok()?;
    let b = serde_json::to_value(base).ok()?;
    let (mut path, mut leaves) = (String::new(), Vec::new());
    crate::classic_style::moved(&v, &b, &mut path, &mut leaves);
    leaves.retain(|(k, _)| TASTE.iter().any(|t| k.starts_with(t)) && k != "grain.seed");
    Some((leaves, v["profile"].clone()))
}

/// The diffs worked out so far, by photo: kept while the photo's settings (and import look) are the same
/// allocations. Settings are immutable behind their `Arc`, and a `Weak` keeps its allocation from being reused, so
/// a pointer match means the same settings (the pattern of `media/settings_hash.rs`).
type Memo = HashMap<u64, (Weak<DevelopSettings>, Option<Weak<DevelopSettings>>, Option<Arc<Taste>>)>;
static TASTE_MEMO: Mutex<Option<Memo>> = Mutex::new(None);

fn same(w: &Weak<DevelopSettings>, a: &Arc<DevelopSettings>) -> bool {
    std::ptr::eq(w.as_ptr(), Arc::as_ptr(a))
}

/// One edited photo, as the worker needs it: no reference into the session.
struct Edited {
    id: u64,
    ctx: Context,
    lately: bool,
    work: Work,
}

enum Work {
    /// diffed before, with these very settings
    Known(Option<Arc<Taste>>),
    /// to diff: the settings, the import look (if any) and the base they are compared with
    Diff { develop: Arc<DevelopSettings>, look: Option<Arc<DevelopSettings>>, base: Arc<DevelopSettings> },
}

/// Everything [`classic_suggest_run`] needs, gathered cheaply from the session ([`Session::classic_suggest_input`]):
/// `Send`, so the statistics can run off the UI thread.
pub struct SuggestInput {
    id: u64,
    here: Context,
    edited: Vec<Edited>,
}

impl SuggestInput {
    /// The photo the suggestions are for.
    pub fn photo(&self) -> u64 {
        self.id
    }
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Set `path` (`a.b.c`) in `obj`.
fn set(obj: &mut Map<String, Value>, path: &str, x: f64) {
    match path.split_once('.') {
        None => {
            obj.insert(path.to_string(), json!((x * 1000.0).round() / 1000.0));
        }
        Some((head, rest)) => {
            if let Value::Object(m) = obj.entry(head.to_string()).or_insert_with(|| Value::Object(Map::new())) {
                set(m, rest, x);
            }
        }
    }
}

/// The preset a set of edits has in common: each control at least `share` of them move, at its median; and the
/// profile most of them use. `None` when they have nothing in common.
fn common(edits: &[&Taste], share: f64) -> Option<Value> {
    let n = edits.len();
    let mut by: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for (leaves, _) in edits {
        for (k, x) in leaves {
            by.entry(k.as_str()).or_default().push(*x);
        }
    }
    let need = ((n as f64 * share).ceil() as usize).max(if n >= 6 { 3 } else { 2 }).min(n.max(1));
    let mut out = Map::new();
    for (k, v) in &mut by {
        if v.len() >= need {
            set(&mut out, k, median(v));
        }
    }
    // the profile most of them use
    let mut profiles: BTreeMap<String, (usize, &Value)> = BTreeMap::new();
    for (_, p) in edits {
        if let Some(name) = p["look"]["name"].as_str().or_else(|| p["name"].as_str()) {
            profiles.entry(name.to_string()).or_insert((0, p)).0 += 1;
        }
    }
    if let Some((_, (count, p))) = profiles.iter().max_by_key(|(_, (c, _))| *c)
        && *count * 2 > n
        && let Value::Object(p) = p
    {
        let amount = out.get("profile").and_then(|a| a.get("amount")).cloned();
        let mut p = p.clone();
        if let Some(a) = amount {
            p.insert("amount".into(), a);
        }
        out.insert("profile".into(), Value::Object(p));
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// What a preset does, in a word or two ("Punchy & Faded").
fn adjectives(p: &Value) -> String {
    let f = |a: &str, b: &str| p[a][b].as_f64().unwrap_or(0.0);
    let mut words: Vec<(f64, &str)> = Vec::new();
    let mut add = |x: f64, scale: f64, up: &'static str, down: &'static str| {
        if x.abs() >= scale {
            words.push((x.abs() / scale, if x > 0.0 { up } else { down }));
        }
    };
    add(f("light", "contrast"), 8.0, "Punchy", "Soft");
    add(f("color", "vibrance") + f("color", "saturation"), 10.0, "Vivid", "Muted");
    add(f("light", "blacks"), 10.0, "Faded", "Deep");
    add(f("light", "shadows"), 18.0, "Open", "Dark");
    add(f("light", "highlights"), 25.0, "Bright", "Gentle");
    add(f("light", "exposure"), 0.3, "Airy", "Moody");
    add(f("effects", "clarity") + f("effects", "texture"), 10.0, "Crisp", "Smooth");
    add(f("effects", "dehaze"), 8.0, "Clear", "Hazy");
    add(f("grain", "amount"), 8.0, "Grainy", "Grainy");
    add(f("vignette", "amount"), 10.0, "Bright Edge", "Vignette");
    if p["treatment"] == "bw" {
        words.push((9.0, "Mono"));
    }
    words.sort_by(|a, b| b.0.total_cmp(&a.0));
    match words.as_slice() {
        [] => "Clean".into(),
        [a] => a.1.into(),
        [a, b, ..] => format!("{} & {}", a.1, b.1),
    }
}

/// A starting point from general practice for the situation, when the library has too little to go on (and beside
/// what it has): mild, and only what that kind of photo usually wants.
fn craft(c: &Context) -> (&'static str, Value) {
    match (c.flash, c.hour, c.iso) {
        (true, _, _) => ("Flash Balance", json!({"light": {"highlights": -25.0, "shadows": 20.0, "contrast": -4.0}, "color": {"vibrance": 6.0}})),
        (_, _, Some(2)) => (
            "Clean High ISO",
            json!({"detail": {"nr_luminance": 28.0, "nr_color": 30.0, "sharpen_amount": 30.0, "sharpen_masking": 40.0}, "light": {"shadows": 12.0, "blacks": -6.0}, "effects": {"texture": -4.0}}),
        ),
        (_, Some(0), _) => ("Night Lift", json!({"light": {"highlights": -30.0, "shadows": 24.0, "blacks": -8.0, "contrast": 6.0}, "effects": {"dehaze": 4.0}, "color": {"vibrance": 8.0}})),
        (_, Some(1), _) => ("Golden Hour Glow", json!({"light": {"highlights": -20.0, "shadows": 14.0, "contrast": 6.0}, "color": {"vibrance": 12.0}, "effects": {"clarity": 4.0}})),
        _ => ("Daylight Pop", json!({"light": {"highlights": -18.0, "shadows": 12.0, "contrast": 8.0, "blacks": -4.0}, "color": {"vibrance": 10.0}, "effects": {"texture": 6.0}})),
    }
}

fn suggestion(key: &str, kind: &str, name: String, why: String, photos: usize, settings: Value) -> Value {
    json!({"key": key, "kind": kind, "name": name, "why": why, "photos": photos, "settings": settings})
}

impl Session {
    /// The Machine Learning Presets for photo `id`: `{photo, context: [word], suggestions: [{key, kind: similar |
    /// usual | lately | craft, name, why, photos, settings}]}`.
    pub fn classic_suggest(&self, id: lightcraft_catalog::PhotoId) -> Value {
        match self.classic_suggest_input(id) {
            Some(input) => classic_suggest_run(input),
            None => json!({"suggestions": []}),
        }
    }

    /// What [`classic_suggest_run`] needs for photo `id`: the other edited photos' situations and settings (shared,
    /// not copied), with the diffs already known from earlier runs. Cheap enough for the UI thread; `None` when the
    /// photo is not in the catalog.
    pub fn classic_suggest_input(&self, id: lightcraft_catalog::PhotoId) -> Option<SuggestInput> {
        let photo = self.catalog.photo(id)?;
        let here = context(photo);
        let recent_from = {
            let today = crate::classic_style::today();
            crate::classic_style::days_before(&today, 90)
        };
        let memo = TASTE_MEMO.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut edited = Vec::new();
        for p in self.catalog.photos() {
            if p.deleted || p.id == id || p.edited.is_none() {
                continue;
            }
            let known = memo.as_ref().and_then(|m| m.get(&p.id.0)).filter(|(d, look, _)| {
                same(d, &p.develop)
                    && match (look, &p.import_look) {
                        (None, None) => true,
                        (Some(w), Some(a)) => same(w, a),
                        _ => false,
                    }
            });
            let work = match known {
                Some((_, _, t)) => Work::Known(t.clone()),
                None => {
                    let base = p.import_look.clone().unwrap_or_else(|| Arc::new(p.camera_defaults()));
                    Work::Diff { develop: p.develop.clone(), look: p.import_look.clone(), base }
                }
            };
            let lately = p.edited.as_deref().and_then(|e| e.get(..10)).is_some_and(|d| d >= recent_from.as_str());
            edited.push(Edited { id: p.id.0, ctx: context(p), lately, work });
        }
        Some(SuggestInput { id: id.0, here, edited })
    }
}

/// Works out the Machine Learning Presets from [`Session::classic_suggest_input`]: the statistics over the edited
/// photos. Runs anywhere (the Classic shell runs it on a worker thread); diffs are remembered for the next run.
pub fn classic_suggest_run(input: SuggestInput) -> Value {
    let SuggestInput { id, here, edited } = input;
    // every other edited photo: how alike its situation is, what was changed, whether lately
    let mut edits: Vec<(u32, bool, Arc<Taste>)> = Vec::new();
    let mut learned: Vec<(u64, Weak<DevelopSettings>, Option<Weak<DevelopSettings>>, Option<Arc<Taste>>)> = Vec::new();
    for e in edited {
        let t = match e.work {
            Work::Known(t) => t,
            Work::Diff { develop, look, base } => {
                let t = taste(&develop, &base).map(Arc::new);
                learned.push((e.id, Arc::downgrade(&develop), look.as_ref().map(Arc::downgrade), t.clone()));
                t
            }
        };
        if let Some(t) = t
            && !t.0.is_empty()
        {
            edits.push((here.alike(&e.ctx), e.lately, t));
        }
    }
    if !learned.is_empty() {
        let mut memo = TASTE_MEMO.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let m = memo.get_or_insert_with(HashMap::new);
        // (settings no photo holds any more: dropped, so the memo stays the size of the catalog)
        m.retain(|_, (d, _, _)| d.strong_count() > 0);
        for (pid, d, look, t) in learned {
            m.insert(pid, (d, look, t));
        }
    }
    let mut out = Vec::new();
    let mut seen: Vec<Value> = Vec::new();
    let mut push = |out: &mut Vec<Value>, v: Value, settings: &Value| {
        if !seen.contains(settings) {
            seen.push(settings.clone());
            out.push(v);
        }
    };
    // photos like this one: the most alike first, at most 60 of them
    let mut like: Vec<&(u32, bool, Arc<Taste>)> = edits.iter().filter(|e| e.0 >= 6).collect();
    like.sort_by_key(|a| std::cmp::Reverse(a.0));
    like.truncate(60);
    if like.len() >= 3 {
        let set: Vec<&Taste> = like.iter().map(|e| &*e.2).collect();
        if let Some(s) = common(&set, 0.4) {
            let name = format!("{} · {}", here.word(), adjectives(&s));
            let why = format!("From {} photos you edited in the same situation ({}).", like.len(), here.words().join(", "));
            push(&mut out, suggestion("similar", "similar", name, why, like.len(), s.clone()), &s);
        }
    }
    if edits.len() >= 5 {
        let all: Vec<&Taste> = edits.iter().map(|e| &*e.2).collect();
        if let Some(s) = common(&all, 0.34) {
            let why = format!("What you do to most photos: the controls a third or more of your {} edited photos move, at your typical values.", edits.len());
            push(&mut out, suggestion("usual", "usual", format!("Signature · {}", adjectives(&s)), why, edits.len(), s.clone()), &s);
        }
        let late: Vec<&Taste> = edits.iter().filter(|e| e.1).map(|e| &*e.2).collect();
        if late.len() >= 5
            && late.len() < edits.len()
            && let Some(s) = common(&late, 0.34)
        {
            let why = format!("How you have been editing in the last 90 days ({} photos).", late.len());
            push(&mut out, suggestion("lately", "lately", format!("Lately · {}", adjectives(&s)), why, late.len(), s.clone()), &s);
        }
    }
    let (name, s) = craft(&here);
    let why = format!("A gentle starting point for this kind of photo ({}), from general practice rather than your own edits.", here.words().join(", "));
    push(&mut out, suggestion("craft", "craft", name.to_string(), why, 0, s.clone()), &s);
    json!({"photo": id, "context": here.words(), "edited": edits.len(), "suggestions": out})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_say_what_a_preset_does() {
        assert_eq!(adjectives(&json!({"light": {"contrast": 20.0, "blacks": 12.0}})), "Punchy & Faded");
        assert_eq!(adjectives(&json!({"color": {"vibrance": -14.0}})), "Muted");
        assert_eq!(adjectives(&json!({"detail": {"sharpen_amount": 50.0}})), "Clean");
    }

    #[test]
    fn what_edits_have_in_common_is_their_median_where_enough_move_it() {
        let a = (vec![("light.contrast".to_string(), 10.0), ("grain.amount".to_string(), 30.0)], Value::Null);
        let b = (vec![("light.contrast".to_string(), 14.0)], Value::Null);
        let c = (vec![("light.contrast".to_string(), 20.0)], Value::Null);
        let s = common(&[&a, &b, &c], 0.4).unwrap();
        assert_eq!(s, json!({"light": {"contrast": 14.0}}), "one photo's grain is not a habit");
    }

    #[test]
    fn situations_are_compared_band_by_band() {
        let a = Context { camera: "R5".into(), lens: "50".into(), iso: Some(2), hour: Some(0), focal: Some(1), flash: false };
        let mut b = a.clone();
        assert_eq!(a.alike(&b), 9);
        b.iso = Some(1);
        b.camera = "X100".into();
        assert_eq!(a.alike(&b), 6);
        assert_eq!(a.word(), "Night");
    }
}
