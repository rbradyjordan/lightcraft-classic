//! Model segmentations stored with a mask ([`SegMask`]), so rendering never needs the model.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize, Serializer};

/// Logits are stored in steps of 1/`SCALE`, clamped to ±127/`SCALE` (≈ ±15.9: a sigmoid of
/// 1 − 1.2e-7, i.e. fully in or out).
const SCALE: f32 = 8.0;
/// Largest grid a stored segmentation may claim (hostile input caps the allocation).
pub const MAX_SIDE: usize = 1024;

/// A segmentation computed by a model (SAM 3 in `lightcraft-segment`): `side × side` logits
/// over the uncropped, oriented image stretched to a square (row `y`, column `x` covers
/// normalized `((x + 0.5) / side, (y + 0.5) / side)`), quantized to `i8`, deflated and base64
/// encoded. Coverage at a point is the sigmoid of the bilinearly sampled logit, so edges stay
/// smooth at any output size.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SegMask {
    pub side: u32,
    /// The grid's bytes (quantized, deflated, base64), unless this is a reference into the
    /// snapshot's shared grid table (`grid` is set and `data` is empty).
    /// Shared, so the masks that refer to one grid of a snapshot hold its bytes once, not a copy each (#5998).
    #[serde(default)]
    pub data: Arc<str>,
    /// The part of the image the grid covers, normalized `[x0, y0, x1, y1]` (`None` = all of
    /// it). A zoomed-in pass over one object covers just its surroundings, at a higher
    /// resolution than a pass over the whole photo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<[f64; 4]>,
    /// Index into the catalog snapshot's shared grid table (`Catalog::grids`) this mask refers
    /// to instead of carrying its own `data`. A serialization detail of snapshots only: the
    /// snapshot writer sets it (through the interner, into its own table), `Catalog::repair`
    /// resolves it when a snapshot is read, and no other serialization writes it. A `grid` that
    /// arrives from any other document (a command, a preset, XMP, a log record) is read but
    /// never written back, so it cannot point a snapshot at another mask's grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<u32>,
}

impl SegMask {
    /// From `side × side` logits over the whole image.
    ///
    /// Cells deep inside or outside the selection (sure, |logit| > [`SNAP_LOGIT`], and so is everything within
    /// [`SNAP_REACH`] cells) are stored as the surest value: the model's noise there changes nothing the mask shows
    /// (its alpha is over 98 % or under 2 % either way) but makes the stored grid larger (up to 4× for a boxed object). The band
    /// along the contour, which the render's sampling and edge filter read, is stored as it came.
    pub fn from_logits(side: usize, logits: &[f32]) -> SegMask {
        let mut q = quantize(side, logits);
        snap_sure_cells(&mut q, side);
        SegMask::from_quantized(side, &q)
    }

    fn from_quantized(side: usize, q: &[u8]) -> SegMask {
        let z = miniz_oxide::deflate::compress_to_vec(q, 8);
        SegMask { side: side as u32, data: base64_encode(&z).into(), rect: None, grid: None }
    }

    /// LightCraft Classic: a depth map (`side × side` over the whole image, 0 far .. 1 near) stored like a selection
    /// (every value kept: a depth map has no inside to simplify).
    pub fn from_depth(side: usize, depth: &[f32]) -> SegMask {
        let logits: Vec<f32> = depth.iter().map(|d| (d.clamp(0.0, 1.0) * 2.0 - 1.0) * 127.0 / SCALE).collect();
        SegMask::from_quantized(side, &quantize(side, &logits))
    }

    /// The depth map [`SegMask::from_depth`] stored (0 far .. 1 near), or `None` when damaged.
    pub fn depth(&self) -> Option<Vec<f32>> {
        Some(self.logits()?.iter().map(|l| ((l * SCALE / 127.0) + 1.0) / 2.0).collect())
    }

    /// From `side × side` logits over the part `rect` of the image.
    pub fn from_logits_in(side: usize, logits: &[f32], rect: [f64; 4]) -> SegMask {
        SegMask { rect: Some(rect), ..SegMask::from_logits(side, logits) }
    }

    /// The covered part, normalized (the whole image without a `rect`); `None` when damaged.
    pub fn bounds(&self) -> Option<[f64; 4]> {
        let r = self.rect.unwrap_or([0.0, 0.0, 1.0, 1.0]);
        (r.iter().all(|v| v.is_finite()) && r[2] > r[0] && r[3] > r[1]).then_some(r)
    }

    /// The logits, or `None` when the data is damaged or claims an absurd size.
    pub fn logits(&self) -> Option<Vec<f32>> {
        let side = self.side as usize;
        if side == 0 || side > MAX_SIDE {
            return None;
        }
        let z = base64_decode(&self.data)?;
        let q = miniz_oxide::inflate::decompress_to_vec_with_limit(&z, side * side).ok()?;
        (q.len() == side * side).then(|| q.iter().map(|b| f32::from(*b as i8) / SCALE).collect())
    }
}

/// Logits beyond this are sure (sigmoid over 98 %): [`SegMask::from_logits`] may store them as ±127 / [`SCALE`].
const SNAP_LOGIT: f32 = 4.0;
/// How far (cells, each way) around a cell must be as sure as it for it to be stored as the surest value: beyond the
/// reach of the render's bilinear sampling and its edge filter (a Gaussian of 1.5 cells) from the contour band.
const SNAP_REACH: usize = 4;

/// `side × side` logits as stored: × [`SCALE`], rounded, as i8.
fn quantize(side: usize, logits: &[f32]) -> Vec<u8> {
    logits.iter().take(side * side).map(|l| ((l * SCALE).round().clamp(-127.0, 127.0) as i8) as u8).collect()
}

/// [`SegMask::from_logits`]'s snapping: each cell whose whole neighbourhood ([`SNAP_REACH`]) is sure the same way
/// becomes ±127.
fn snap_sure_cells(q: &mut [u8], side: usize) {
    if side == 0 || q.len() != side * side {
        return;
    }
    let sure = (SNAP_LOGIT * SCALE) as i16;
    // +1 sure in, −1 sure out, 0 neither
    let sign: Vec<i8> = q.iter().map(|b| i16::from(*b as i8)).map(|v| if v > sure { 1 } else if v < -sure { -1 } else { 0 }).collect();
    // the least and greatest sign over a (2·REACH+1)² box, by rows then columns
    let pass = |src: &[i8], pick: fn(i8, i8) -> i8, rows: bool| -> Vec<i8> {
        let mut out = src.to_vec();
        for a in 0..side {
            for b in 0..side {
                let (lo, hi) = (b.saturating_sub(SNAP_REACH), (b + SNAP_REACH).min(side - 1));
                let at = |k: usize| if rows { a * side + k } else { k * side + a };
                let v = (lo..=hi).map(|k| src.get(at(k)).copied().unwrap_or(0)).reduce(pick).unwrap_or(0);
                if let Some(o) = out.get_mut(at(b)) {
                    *o = v;
                }
            }
        }
        out
    };
    let lo = pass(&pass(&sign, i8::min, true), i8::min, false);
    let hi = pass(&pass(&sign, i8::max, true), i8::max, false);
    for (i, b) in q.iter_mut().enumerate() {
        match (lo.get(i), hi.get(i)) {
            (Some(1), Some(1)) => *b = 127i8 as u8,
            (Some(-1), Some(-1)) => *b = (-127i8) as u8,
            _ => {}
        }
    }
}

// The grid table a snapshot serialization refers to: each distinct grid's data → its index.
thread_local! {
    static INTERNER: RefCell<Option<HashMap<String, u32>>> = const { RefCell::new(None) };
}

/// Serializes masks as references into a shared grid table (`grid` = index, `data` omitted)
/// while `f` runs, one thread at a time (snapshot writes). Nested calls are ignored (`None`):
/// the outermost writer owns the table.
pub fn with_grid_interner<T>(map: HashMap<String, u32>, f: impl FnOnce() -> T) -> Option<T> {
    INTERNER.with(|i| {
        if i.borrow().is_some() {
            return None;
        }
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                INTERNER.with(|j| *j.borrow_mut() = None);
            }
        }
        *i.borrow_mut() = Some(map);
        let _guard = Guard;
        Some(f())
    })
}

impl Serialize for SegMask {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        // While a snapshot is being written with a shared grid table, a mask whose exact bytes
        // are in the table refers to it by index instead of repeating the blob (issue #2154).
        if !self.data.is_empty()
            && let Some(id) = INTERNER.with(|i| i.borrow().as_ref().and_then(|m| m.get(&*self.data).copied()))
        {
            let len = if self.rect.is_some() { 3 } else { 2 };
            let mut map = serializer.serialize_map(Some(len))?;
            map.serialize_entry("side", &self.side)?;
            map.serialize_entry("grid", &id)?;
            if let Some(rect) = self.rect {
                map.serialize_entry("rect", &rect)?;
            }
            return map.end();
        }
        // Without a table hit: exactly the pre-v10 derived form (field order and skips included),
        // so every serialization that doesn't dedup keeps its bytes (`hash64`, cache keys). `grid`
        // is never written here: a value read from some document is dropped on save, and only the
        // interner above can write a reference (into the table of the snapshot being written).
        let len = 2 + usize::from(self.rect.is_some());
        let mut map = serializer.serialize_map(Some(len))?;
        map.serialize_entry("side", &self.side)?;
        map.serialize_entry("data", &self.data)?;
        if let Some(rect) = self.rect {
            map.serialize_entry("rect", &rect)?;
        }
        map.end()
    }
}

/// Most zoomed-in detail patches one AI mask component keeps (the app makes one; each costs a
/// decode per render, so a hostile document can't make rendering explode).
pub const MAX_DETAIL: usize = 4;

/// Deserialize a component's detail patches, keeping at most [`MAX_DETAIL`] (the rest are
/// skipped without being decoded).
pub(crate) fn de_detail<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<SegMask>, D::Error> {
    struct Capped;
    impl<'de> serde::de::Visitor<'de> for Capped {
        type Value = Vec<SegMask>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list of segmentations")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<SegMask>, A::Error> {
            let mut out = Vec::new();
            while out.len() < MAX_DETAIL {
                match seq.next_element::<SegMask>()? {
                    Some(m) => out.push(m),
                    None => return Ok(out),
                }
            }
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(out)
        }
    }
    d.deserialize_seq(Capped)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

use craft_mime::transfer::base64 as base64_encode;

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    let mut padded = false;
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
        if c == b'=' {
            padded = true;
            continue;
        }
        if padded {
            return None;
        }
        let v = B64.iter().position(|b| *b == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    if bits == 6 {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for n in 0..10 {
            let v: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(base64_decode(&base64_encode(&v)).unwrap(), v);
        }
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert!(base64_decode("TW!u").is_none());
        assert!(base64_decode("Z").is_none());
        assert!(base64_decode("Zm9vY").is_none());
        assert!(base64_decode("Zg==!!!not-base64").is_none());
        assert_eq!(base64_decode("Zg==\n").unwrap(), b"f");
    }

    /// The sure inside and outside are stored as the surest values (a smaller grid), while the band along the
    /// contour is kept as it came and what the mask shows elsewhere moves by under 2 %.
    #[test]
    fn sure_cells_are_snapped_and_the_contour_is_kept() {
        let side = 288;
        let sig = |v: f32| 1.0 / (1.0 + (-v).exp());
        // a disc with a soft rim, and the model's noise everywhere
        let mut seed = 7u32;
        let l: Vec<f32> = (0..side * side)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = ((seed >> 8) % 1000) as f32 / 1000.0 * 6.0 - 3.0;
                let (x, y) = ((i % side) as f32 - 144.0, (i / side) as f32 - 144.0);
                (80.0 - (x * x + y * y).sqrt()) * 0.8 + noise
            })
            .collect();
        let plain = SegMask::from_quantized(side, &quantize(side, &l));
        let snapped = SegMask::from_logits(side, &l);
        assert!(snapped.data.len() * 3 < plain.data.len() * 2, "{} vs {}", snapped.data.len(), plain.data.len());
        let (a, b) = (plain.logits().unwrap(), snapped.logits().unwrap());
        let mut changed = 0;
        for (i, (p, s)) in a.iter().zip(&b).enumerate() {
            if p != s {
                changed += 1;
                // only sure cells changed, and not what they show
                assert!(p.abs() > SNAP_LOGIT && p.signum() == s.signum(), "cell {i}: {p} → {s}");
                assert!((sig(*p) - sig(*s)).abs() < 0.02);
                // and none near the contour (radius 80)
                let (x, y) = ((i % side) as f32 - 144.0, (i / side) as f32 - 144.0);
                assert!(((x * x + y * y).sqrt() - 80.0).abs() > SNAP_REACH as f32);
            }
        }
        let surest = b.iter().filter(|v| v.abs() >= 127.0 / SCALE - 1e-6).count();
        assert!(changed > 0 && surest > side * side / 2, "{changed} changed, {surest} surest");
        // a depth map keeps every value
        let depth: Vec<f32> = (0..64).map(|i| i as f32 / 63.0).collect();
        let back = SegMask::from_depth(8, &depth).depth().unwrap();
        assert!(depth.iter().zip(&back).all(|(a, b)| (a - b).abs() < 0.01));
    }

    #[test]
    fn logits_round_trip_quantized() {
        let side = 16;
        let l: Vec<f32> = (0..side * side).map(|i| (i as f32 - 128.0) / 4.0).collect();
        let m = SegMask::from_logits(side, &l);
        let back = m.logits().unwrap();
        for (a, b) in l.iter().zip(&back) {
            assert!((a.clamp(-127.0 / SCALE, 127.0 / SCALE) - b).abs() <= 0.5 / SCALE + 1e-6);
        }
    }

    #[test]
    fn a_hostile_document_keeps_at_most_max_detail_patches() {
        let patch = serde_json::to_value(SegMask::from_logits(4, &[1.0; 16])).unwrap();
        let shape = serde_json::json!({"kind": "object", "hint": [{"x": 0.5, "y": 0.5}], "detail": vec![patch; 10_000]});
        let s: crate::MaskShape = serde_json::from_value(shape).unwrap();
        let crate::MaskShape::Object { detail, .. } = s else { panic!("an Object") };
        assert_eq!(detail.len(), MAX_DETAIL);
        // and a whole develop document with them still loads
        let mut d = crate::DevelopSettings::default();
        d.masks.push(crate::Mask {
            id: 1,
            components: vec![crate::MaskComponent {
                name: None,
                op: crate::MaskOp::Add,
                invert: false,
                shape: crate::MaskShape::Prompt { text: "x".into(), seg: None, detail: vec![SegMask::from_logits(4, &[1.0; 16]); 50], edge: 0.0 },
            }],
            ..Default::default()
        });
        let back: crate::DevelopSettings = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        let crate::MaskShape::Prompt { detail, .. } = &back.masks[0].components[0].shape else { panic!("a Prompt") };
        assert_eq!(detail.len(), MAX_DETAIL);
    }

    #[test]
    fn damaged_data_is_none() {
        let mut m = SegMask::from_logits(8, &[1.0; 64]);
        m.side = 9;
        assert!(m.logits().is_none(), "size mismatch");
        m.side = 100_000;
        assert!(m.logits().is_none(), "absurd size");
        assert!(SegMask { side: 8, data: "not base64 !".into(), rect: None, grid: None }.logits().is_none());
        assert!(SegMask { rect: Some([0.5, 0.0, 0.2, 1.0]), ..SegMask::from_logits(2, &[0.0; 4]) }.bounds().is_none());
    }

    /// A `grid` read from a document is never written outside the snapshot interner, with or
    /// without data: the bytes stay the pre-v10 form, so `hash64` and cache keys don't depend on
    /// a stray value (issue #2154).
    #[test]
    fn stray_grid_is_never_written_outside_the_interner() {
        let empty = SegMask { side: 4, data: "".into(), rect: None, grid: None };
        let stray = SegMask { grid: Some(3), ..empty.clone() };
        assert_eq!(serde_json::to_string(&stray).unwrap(), "{\"side\":4,\"data\":\"\"}");
        assert_eq!(serde_json::to_string(&stray).unwrap(), serde_json::to_string(&empty).unwrap());
        let with_data = SegMask { grid: Some(3), ..SegMask::from_logits(4, &[1.0; 16]) };
        assert!(!serde_json::to_string(&with_data).unwrap().contains("grid"), "no grid key outside the interner");
    }

    /// Without the snapshot interner the JSON is exactly the derived form it always was; with
    /// it, a pooled grid serializes as an index and the data is left to the table (issue #2154).
    #[test]
    fn serialization_refs_only_under_the_interner() {
        let m = SegMask::from_logits(4, &[1.0; 16]);
        let plain = serde_json::to_string(&m).unwrap();
        assert_eq!(plain, format!("{{\"side\":4,\"data\":\"{}\"}}", m.data), "no interner: unchanged bytes");
        let with_rect = SegMask { rect: Some([0.0, 0.0, 0.5, 0.5]), ..m.clone() };
        assert_eq!(serde_json::to_string(&with_rect).unwrap(), format!("{{\"side\":4,\"data\":\"{}\",\"rect\":[0.0,0.0,0.5,0.5]}}", m.data));

        let mut table = std::collections::HashMap::new();
        table.insert(m.data.to_string(), 3u32);
        let referenced = with_grid_interner(table, || serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(referenced, "{\"side\":4,\"grid\":3}", "pooled grid: an index, no data");
        // a grid the table doesn't hold, and an empty-data mask, stay inline
        let other = SegMask::from_logits(2, &[0.0; 4]);
        let mixed = with_grid_interner(std::collections::HashMap::new(), || serde_json::to_string(&other).unwrap()).unwrap();
        assert_eq!(mixed, format!("{{\"side\":2,\"data\":\"{}\"}}", other.data));
        // the interner is gone afterwards: serialization is inline again
        assert_eq!(serde_json::to_string(&m).unwrap(), plain);
        // nested calls are ignored: the outer writer keeps its table
        let outer_table = std::collections::HashMap::from([(m.data.to_string(), 0u32)]);
        let nested = with_grid_interner(outer_table, || {
            let inner_table = std::collections::HashMap::from([(other.data.to_string(), 1u32)]);
            (with_grid_interner(inner_table, || serde_json::to_string(&other).unwrap()), serde_json::to_string(&m).unwrap())
        })
        .unwrap();
        assert_eq!(nested.0, None, "the nested writer is refused");
        assert_eq!(nested.1, "{\"side\":4,\"grid\":0}");
    }
}
