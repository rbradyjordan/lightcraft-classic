//! LightCraft Classic: Lightroom's History list, with amounts.
//!
//! Lightroom's History panel names each step and, for a slider move, shows what it moved by and where it ended
//! ("Exposure  +0.35  0.35"). The catalog keeps each step's label and full settings, so the amounts are worked out by
//! comparing a step with the one before it over the numeric controls. A preset step, or a step that changed several
//! controls at once, keeps its label without numbers.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use lightcraft_catalog::{HistoryStep, PhotoId};
use lightcraft_develop::{DevelopSettings, controls};
use serde_json::{Value, json};

use crate::Session;

/// Labels that are only a placeholder for "some edit": a single slider change under one of them is named after the
/// slider.
const GENERIC: [&str; 4] = ["", "Edit", "Develop", "Adjust"];

/// A signed amount as Lightroom writes it: `+` on a rise too.
fn signed(spec: &controls::ControlSpec, v: f64) -> String {
    let s = spec.format(v);
    if v > 0.0 && !s.starts_with('+') && s.bytes().any(|b| matches!(b, b'1'..=b'9')) { format!("+{s}") } else { s }
}

/// One step of the list: `{label, delta?, value?}`.
fn step(before: Option<&DevelopSettings>, h: &HistoryStep) -> Value {
    let label = h.label.clone();
    let Some(before) = before else { return json!({"label": label}) };
    if label.starts_with("Preset: ") || label.starts_with("ML Preset:") || label.starts_with("Preset:") {
        return json!({"label": label});
    }
    let mut changed: Option<(&controls::ControlSpec, f64, f64)> = None;
    for spec in controls::CONTROLS {
        let (a, b) = (controls::get(before, spec.id), controls::get(&h.settings, spec.id));
        if let (Some(a), Some(b)) = (a, b)
            && (a - b).abs() > 1e-9
        {
            if changed.is_some() {
                // several at once (Auto, a reset, a paste): the label says it
                return json!({"label": label});
            }
            changed = Some((spec, a, b));
        }
    }
    match changed {
        Some((spec, a, b)) => {
            let label = if GENERIC.contains(&label.as_str()) || label == spec.id { spec.label.to_string() } else { label };
            json!({"label": label, "delta": signed(spec, b - a), "value": spec.format(b)})
        }
        None => json!({"label": label}),
    }
}

/// The steps already worked out, by photo: kept while the photo has as many steps and its last is the same
/// allocation (held weakly, so a pointer match can't be a reused address).
type Memo = HashMap<u64, (usize, Weak<DevelopSettings>, Arc<Vec<Value>>)>;
static MEMO: Mutex<Option<Memo>> = Mutex::new(None);

/// The History of photo `id`, oldest first: `[{label, delta?, value?}]`.
pub fn steps(s: &Session, id: PhotoId) -> Arc<Vec<Value>> {
    let Some(p) = s.catalog.photo(id) else { return Arc::new(Vec::new()) };
    let n = p.history.len();
    let last = p.history.last().map(|h| &h.settings);
    let mut memo = MEMO.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let m = memo.get_or_insert_with(HashMap::new);
    if let (Some((len, w, v)), Some(last)) = (m.get(&id.0), last)
        && *len == n
        && std::ptr::eq(w.as_ptr(), Arc::as_ptr(last))
    {
        return v.clone();
    }
    // (the first step is measured from where the photo started: its import look, else its camera's defaults)
    let start = p.import_look.as_deref().cloned().unwrap_or_else(|| p.camera_defaults());
    let v: Vec<Value> =
        p.history.iter().enumerate().map(|(i, h)| step(Some(i.checked_sub(1).map_or(&start, |j| &*p.history[j].settings)), h)).collect();
    let v = Arc::new(v);
    if let Some(last) = last {
        if m.len() > 512 {
            m.retain(|_, (_, w, _)| w.strong_count() > 0);
        }
        m.insert(id.0, (n, Arc::downgrade(last), v.clone()));
    }
    v
}

/// `classic.history {id?}` → `{steps: [{label, delta?, value?}], cursor}`.
pub fn command(s: &mut Session, p: &Value) -> crate::Result<Value> {
    const C: &str = "classic.history";
    let id = match p.get("id").and_then(Value::as_u64) {
        Some(n) => PhotoId(n),
        None => s.active().ok_or_else(|| crate::cmd::bad(C, "no active photo"))?,
    };
    let ph = s.catalog.photo(id).ok_or_else(|| crate::cmd::bad(C, "no such photo"))?;
    let cursor = ph.history_index();
    Ok(json!({"steps": *steps(s, id), "cursor": cursor}))
}

/// The name Lightroom Classic types into New Snapshot: the local date and time, `12/13/26 4:07:31 PM`.
pub fn snapshot_name_now() -> String {
    // (the host's zone, as export's {date}: `import::local_civil`; chrono's own clock is not built in)
    let since = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).unwrap_or_default();
    let secs = i64::try_from(since.as_secs()).unwrap_or(i64::MAX);
    chrono::NaiveDateTime::parse_from_str(&crate::import::local_civil(secs), "%Y-%m-%dT%H:%M:%S")
        .map(|t| t.format("%-m/%-d/%y %-I:%M:%S %p").to_string())
        .unwrap_or_default()
}
