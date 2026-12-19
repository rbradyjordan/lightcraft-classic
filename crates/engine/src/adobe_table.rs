//! LightCraft Classic: the colour table inside a Lightroom "Look" profile (`crs:RGBTable` naming a
//! `crs:Table_<fingerprint>` attribute), read into a `.cube` 3D LUT so the profile can be imported like any
//! other creative profile. The container is the DNG SDK's public "big table" (dng_big_table.cpp): a Z85-like
//! text encoding of a little-endian uncompressed size followed by a zlib stream. Only the user's own files
//! are read; nothing of the other app ships here.

const ALPHABET: &[u8; 85] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?`'|()[]{}@%$#";

fn ascii_to_binary(text: &str) -> Vec<u8> {
    let mut table = [0xFFu8; 128];
    for (i, c) in ALPHABET.iter().enumerate() {
        table[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(text.len() * 4 / 5 + 4);
    let (mut phase, mut value) = (0u32, 0u32);
    for e in text.bytes() {
        if !(32..128).contains(&e) {
            continue;
        }
        let d = table[e as usize];
        if d > 84 {
            continue;
        }
        phase += 1;
        let d = d as u32;
        match phase {
            1 => value = d,
            2 => value = value.wrapping_add(d.wrapping_mul(85)),
            3 => value = value.wrapping_add(d.wrapping_mul(85 * 85)),
            4 => value = value.wrapping_add(d.wrapping_mul(85 * 85 * 85)),
            _ => {
                value = value.wrapping_add(d.wrapping_mul(85 * 85 * 85 * 85));
                out.extend_from_slice(&value.to_le_bytes());
                phase = 0;
            }
        }
    }
    let b = value.to_le_bytes();
    if phase > 1 {
        out.push(b[0]);
    }
    if phase > 2 {
        out.push(b[1]);
    }
    if phase > 3 {
        out.push(b[2]);
    }
    out
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let s = self.b.get(self.at..self.at.checked_add(N)?)?;
        self.at += N;
        s.try_into().ok()
    }
    fn u16(&mut self) -> Option<u16> {
        self.take::<2>().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.take::<4>().map(u32::from_le_bytes)
    }
}

/// A 3D RGB table: `n` divisions a side, samples 0…1 with red outermost and blue innermost.
struct RgbTable {
    n: usize,
    samples: Vec<[f32; 3]>,
    primaries: u32,
    gamma: u32,
}

fn decode(text: &str) -> Option<RgbTable> {
    let bin = ascii_to_binary(text);
    let size = u32::from_le_bytes(bin.get(..4)?.try_into().ok()?) as usize;
    if size == 0 || size > 64 << 20 {
        return None;
    }
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(bin.get(4..)?, size).ok()?;
    let mut r = Reader { b: &raw, at: 0 };
    // kind 1 = RGB table (0 is a hue/saturation/value look table, not handled), version 1, three dimensions
    if r.u32()? != 1 || r.u32()? != 1 || r.u32()? != 3 {
        return None;
    }
    let n = r.u32()? as usize;
    if !(2..=32).contains(&n) {
        return None;
    }
    // samples are stored as wrapping 16-bit differences from the identity
    let nop = |i: usize| ((i * 0xFFFF + (n >> 1)) / (n - 1)) as u16;
    let mut samples = Vec::with_capacity(n * n * n);
    for ri in 0..n {
        for gi in 0..n {
            for bi in 0..n {
                let (a, b, c) = (r.u16()?, r.u16()?, r.u16()?);
                samples.push([
                    a.wrapping_add(nop(ri)) as f32 / 65535.0,
                    b.wrapping_add(nop(gi)) as f32 / 65535.0,
                    c.wrapping_add(nop(bi)) as f32 / 65535.0,
                ]);
            }
        }
    }
    let (primaries, gamma) = (r.u32()?, r.u32()?);
    Some(RgbTable { n, samples, primaries, gamma })
}

type M3 = [f32; 9];
const ID: M3 = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
// linear sRGB to and from the table's primaries (ProPhoto adapted D65 → D50 with Bradford)
const TO: [M3; 5] = [
    ID,
    [0.7151256, 0.2848744, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0411619, 0.9588381],
    [0.5292804, 0.3301530, 0.1405666, 0.0983662, 0.8734640, 0.0281698, 0.0168753, 0.1176594, 0.8654652],
    [0.8224620, 0.1775380, 0.0, 0.0331942, 0.9668058, 0.0, 0.0170826, 0.0723974, 0.9105199],
    [0.6274039, 0.3292830, 0.0433131, 0.0690973, 0.9195404, 0.0113623, 0.0163914, 0.0880133, 0.8955953],
];
const FROM: [M3; 5] = [
    ID,
    [1.3983557, -0.3983557, 0.0, 0.0, 1.0, 0.0, 0.0, -0.0429290, 1.0429290],
    [2.0343675, -0.7276345, -0.3067331, -0.2288268, 1.2317534, -0.0029266, -0.0085584, -0.1532682, 1.1618266],
    [1.2249402, -0.2249402, 0.0, -0.0420570, 1.0420570, 0.0, -0.0196376, -0.0786360, 1.0982736],
    [1.6604910, -0.5876411, -0.0728499, -0.1245505, 1.1328999, -0.0083494, -0.0181508, -0.1005789, 1.1187297],
];

fn mul(m: &M3, v: [f32; 3]) -> [f32; 3] {
    [m[0] * v[0] + m[1] * v[1] + m[2] * v[2], m[3] * v[0] + m[4] * v[1] + m[5] * v[2], m[6] * v[0] + m[7] * v[1] + m[8] * v[2]]
}

fn srgb_encode(x: f32) -> f32 {
    if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.max(0.0).powf(1.0 / 2.4) - 0.055 }
}

fn srgb_decode(x: f32) -> f32 {
    if x <= 0.04045 { x / 12.92 } else { ((x.max(0.0) + 0.055) / 1.055).powf(2.4) }
}

fn encode(x: f32, gamma: u32) -> f32 {
    let x = x.max(0.0);
    match gamma {
        1 => srgb_encode(x),
        2 => x.powf(1.0 / 1.8),
        3 => x.powf(1.0 / 2.2),
        4 => {
            if x < 0.018_053_97 { 4.5 * x } else { 1.099_296_8 * x.powf(0.45) - 0.099_296_83 }
        }
        _ => x,
    }
}

fn decode_gamma(x: f32, gamma: u32) -> f32 {
    let x = x.max(0.0);
    match gamma {
        1 => srgb_decode(x),
        2 => x.powf(1.8),
        3 => x.powf(2.2),
        4 => {
            if x < 0.081_242_86 { x / 4.5 } else { ((x + 0.099_296_83) / 1.099_296_8).powf(1.0 / 0.45) }
        }
        _ => x,
    }
}

impl RgbTable {
    fn at(&self, r: usize, g: usize, b: usize) -> [f32; 3] {
        self.samples.get((r * self.n + g) * self.n + b).copied().unwrap_or([0.0; 3])
    }

    /// Trilinear lookup at `v` (0…1 in the table's own encoding).
    fn lookup(&self, v: [f32; 3]) -> [f32; 3] {
        let top = (self.n - 1) as f32;
        let f = v.map(|x| (x.clamp(0.0, 1.0) * top).min(top));
        let i = f.map(|x| (x as usize).min(self.n - 2));
        let t = [f[0] - i[0] as f32, f[1] - i[1] as f32, f[2] - i[2] as f32];
        let mut out = [0.0f32; 3];
        for (dr, wr) in [(0, 1.0 - t[0]), (1, t[0])] {
            for (dg, wg) in [(0, 1.0 - t[1]), (1, t[1])] {
                for (db, wb) in [(0, 1.0 - t[2]), (1, t[2])] {
                    let s = self.at(i[0] + dr, i[1] + dg, i[2] + db);
                    let w = wr * wg * wb;
                    out = [out[0] + s[0] * w, out[1] + s[1] * w, out[2] + s[2] * w];
                }
            }
        }
        out
    }

    /// The table as `.cube` text over sRGB-encoded input and output (red fastest, as the format has it).
    fn to_cube(&self) -> String {
        const N: usize = 32;
        let p = (self.primaries as usize).min(4);
        let direct = p == 0 && self.gamma == 1;
        let mut text = format!("LUT_3D_SIZE {N}\n");
        let step = 1.0 / (N - 1) as f32;
        for b in 0..N {
            for g in 0..N {
                for r in 0..N {
                    let srgb = [r as f32 * step, g as f32 * step, b as f32 * step];
                    let out = if direct {
                        self.lookup(srgb)
                    } else {
                        let inside = mul(&TO[p], srgb.map(srgb_decode)).map(|x| encode(x, self.gamma));
                        let lin = mul(&FROM[p], self.lookup(inside).map(|x| decode_gamma(x, self.gamma)));
                        lin.map(|x| srgb_encode(x.clamp(0.0, 1.0)))
                    };
                    text.push_str(&format!("{:.6} {:.6} {:.6}\n", out[0].clamp(0.0, 1.0), out[1].clamp(0.0, 1.0), out[2].clamp(0.0, 1.0)));
                }
            }
        }
        text
    }
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn attribute<'a>(xmp: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let from = xmp.find(&key)? + key.len();
    let rest = xmp.get(from..)?;
    rest.get(..rest.find('"')?)
}

/// The default-language text of an `rdf:Alt` element (`crs:Name`, `crs:Group`).
fn alt(xmp: &str, element: &str) -> Option<String> {
    let from = xmp.find(&format!("<{element}>"))?;
    let rest = xmp.get(from..)?;
    let rest = rest.get(..rest.find(&format!("</{element}>"))?)?;
    let li = rest.find("<rdf:li")?;
    let rest = rest.get(li..)?;
    let text = rest.get(rest.find('>')? + 1..)?;
    let text = unescape(text.get(..text.find("</rdf:li>")?)?.trim());
    (!text.is_empty()).then_some(text)
}

/// A Lightroom Look profile's colour table as a `.cube` LUT, with the profile's own name and group when the
/// file gives them. `None`: the XMP carries no 3D RGB table (a preset, or a profile of another kind).
pub fn cube_from_xmp(xmp: &str) -> Option<(Option<String>, Option<String>, String)> {
    let fingerprint = attribute(xmp, "crs:RGBTable")?;
    let table = decode(&unescape(attribute(xmp, &format!("crs:Table_{fingerprint}"))?))?;
    Some((alt(xmp, "crs:Name"), alt(xmp, "crs:Group"), table.to_cube()))
}

/// The `.xmp` files under `dirs` (six folders down) that hold a Look profile's colour table, by the table's fingerprint
/// (`crs:RGBTable`, upper case).
pub fn look_tables_in(dirs: &[std::path::PathBuf]) -> std::collections::HashMap<String, std::path::PathBuf> {
    fn walk(dir: &std::path::Path, depth: usize, out: &mut std::collections::HashMap<String, std::path::PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() && depth > 0 => walk(&p, depth - 1, out),
                Ok(t) if t.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xmp")) => {
                    // (a profile is a few hundred KB; anything far larger isn't one)
                    if e.metadata().is_ok_and(|m| m.len() > 32 << 20) {
                        continue;
                    }
                    let Ok(text) = std::fs::read_to_string(&p) else { continue };
                    if let Some(f) = attribute(&text, "crs:RGBTable")
                        && text.contains(&format!("crs:Table_{f}=\""))
                    {
                        out.entry(f.trim().to_ascii_uppercase()).or_insert(p);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = std::collections::HashMap::new();
    for d in dirs {
        walk(d, 6, &mut out);
    }
    out
}

/// The colour table with fingerprint `fingerprint` from the Look profiles Camera Raw and Lightroom Classic installed
/// on this computer (`~/Library/Application Support/Adobe/CameraRaw/Settings` and `ImportedSettings`, or the folders
/// `LIGHTCRAFT_ADOBE_PROFILE_DIRS` lists, separated by `:`), as `.cube` text. A catalog's develop settings name a
/// photo's Look and its table's fingerprint but don't carry the table. The folders are read once.
pub fn installed_look_cube(fingerprint: &str) -> Option<String> {
    static INDEX: std::sync::OnceLock<std::collections::HashMap<String, std::path::PathBuf>> = std::sync::OnceLock::new();
    let index = INDEX.get_or_init(|| {
        let dirs: Vec<std::path::PathBuf> = match std::env::var("LIGHTCRAFT_ADOBE_PROFILE_DIRS") {
            Ok(list) => list.split(':').filter(|s| !s.is_empty()).map(std::path::PathBuf::from).collect(),
            Err(_) => std::env::var_os("HOME")
                .map(|h| {
                    let raw = std::path::PathBuf::from(h).join("Library/Application Support/Adobe/CameraRaw");
                    vec![raw.join("Settings"), raw.join("ImportedSettings")]
                })
                .unwrap_or_default(),
        };
        look_tables_in(&dirs)
    });
    let path = index.get(&fingerprint.trim().to_ascii_uppercase())?;
    let (_, _, cube) = cube_from_xmp(&std::fs::read_to_string(path).ok()?)?;
    Some(cube)
}

/// The Look a photo's own settings carry (`<crs:Look>` with its `crs:Parameters`): Lightroom writes the whole profile
/// into the photo, so the photo renders the same where the profile isn't installed.
pub struct EmbeddedLook {
    pub name: String,
    pub group: Option<String>,
    /// Percent (`crs:Amount` is a fraction), 0–200.
    pub amount: f64,
    /// The colour table as `.cube` text.
    pub cube: String,
    /// The profile's own develop settings (`crs:Highlights2012`…), as XMP properties.
    pub params: std::collections::BTreeMap<String, Vec<String>>,
}

/// The Look embedded in a photo's XMP, when it carries a 3D colour table.
pub fn embedded_look(xmp: &str) -> Option<EmbeddedLook> {
    let from = xmp.find("<crs:Look")?;
    let block = xmp.get(from..)?;
    let block = block.get(..block.find("</crs:Look>")?)?;
    let at = block.find("<crs:Parameters")?;
    let (head, params) = (block.get(..at)?, block.get(at..)?);
    let params = params.get(..params.find("</crs:Parameters>").unwrap_or(params.len()))?;
    let text = |name: &str| attribute(head, name).map(|v| unescape(v.trim())).filter(|v| !v.is_empty()).or_else(|| alt(head, name));
    let name = text("crs:Name")?;
    let amount = attribute(head, "crs:Amount").and_then(|a| a.trim().parse::<f64>().ok()).filter(|a| a.is_finite()).map_or(100.0, |a| (a * 100.0).clamp(0.0, 200.0));
    let (_, _, cube) = cube_from_xmp(params)?;
    // the settings: every attribute but the table and its bookkeeping
    let mut props = std::collections::BTreeMap::new();
    let mut rest = params;
    while let Some(i) = rest.find("crs:") {
        rest = rest.get(i..)?;
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == ':' || c == '_')).unwrap_or(rest.len());
        let (key, after) = rest.split_at(end);
        rest = after;
        let Some(value) = after.strip_prefix("=\"") else { continue };
        let Some(close) = value.find('"') else { break };
        let skip = key.starts_with("crs:Table_") || matches!(key, "crs:RGBTable" | "crs:LookTable" | "crs:Version" | "crs:ProcessVersion" | "crs:CameraProfile");
        if !skip {
            props.insert(key.to_string(), vec![unescape(&value[..close])]);
        }
        rest = value.get(close + 1..)?;
    }
    // (its point curve is an element)
    if let Some(i) = params.find("<crs:ToneCurvePV2012>")
        && let Some(seq) = params.get(i..).and_then(|r| r.get(..r.find("</crs:ToneCurvePV2012>")?))
    {
        let points: Vec<String> =
            seq.split("<rdf:li>").skip(1).filter_map(|li| li.split("</rdf:li>").next()).map(|t| t.trim().to_string()).collect();
        if points.len() >= 2 {
            props.insert("crs:ToneCurvePV2012".into(), points);
        }
    }
    Some(EmbeddedLook { name, group: text("crs:Group"), amount, cube, params: props })
}

/// A Camera Raw look profile on top of a camera profile: its hue/saturation/value look table and point curve.
pub struct Look {
    /// Applied after the camera profile's own look table (linear ProPhoto HSV, as a DNG `ProfileLookTable`).
    pub table: lightcraft_raw::profile::HsvTable,
    /// `crs:ToneCurvePV2012` as 0…1 pairs from (0, 0) to (1, 1); the identity when the look has none.
    pub curve: Vec<[f32; 2]>,
}

/// The look table (`crs:LookTable` naming a `crs:Table_<fingerprint>`) and point curve of a Camera Raw profile
/// such as Adobe Color. `None` without a look table (an RGB-table look, a preset).
pub fn look_from_xmp(xmp: &str) -> Option<Look> {
    let fingerprint = attribute(xmp, "crs:LookTable")?;
    let bin = ascii_to_binary(&unescape(attribute(xmp, &format!("crs:Table_{fingerprint}"))?));
    let size = u32::from_le_bytes(bin.get(..4)?.try_into().ok()?) as usize;
    if size == 0 || size > 64 << 20 {
        return None;
    }
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(bin.get(4..)?, size).ok()?;
    let mut r = Reader { b: &raw, at: 0 };
    // kind 0 = hue/saturation/value table, version 1, then the hue, saturation and value divisions
    if r.u32()? != 0 || r.u32()? != 1 {
        return None;
    }
    let dims = [u64::from(r.u32()?), u64::from(r.u32()?), u64::from(r.u32()?)];
    let n = usize::try_from(dims[0].checked_mul(dims[1])?.checked_mul(dims[2])?).ok()?;
    if n == 0 || n > 1 << 20 {
        return None;
    }
    let mut data = Vec::with_capacity(n * 3);
    for _ in 0..n * 3 {
        data.push(f64::from(f32::from_le_bytes(r.take::<4>()?)));
    }
    let encoding = u64::from(r.u32().unwrap_or(0));
    let table = lightcraft_raw::profile::HsvTable::from_tags(&dims, &data, encoding)?;
    Some(Look { table, curve: point_curve(xmp).unwrap_or_else(|| vec![[0.0, 0.0], [1.0, 1.0]]) })
}

/// `crs:ToneCurvePV2012` (the master curve) as 0…1 pairs, when it runs from (0, 0) to (255, 255).
fn point_curve(xmp: &str) -> Option<Vec<[f32; 2]>> {
    let from = xmp.find("<crs:ToneCurvePV2012>")?;
    let rest = xmp.get(from..)?;
    let rest = rest.get(..rest.find("</crs:ToneCurvePV2012>")?)?;
    let mut points = Vec::new();
    for li in rest.split("<rdf:li>").skip(1) {
        let (x, y) = li.get(..li.find("</rdf:li>")?)?.split_once(',')?;
        points.push([x.trim().parse::<f32>().ok()? / 255.0, y.trim().parse::<f32>().ok()? / 255.0]);
    }
    let ends = points.first() == Some(&[0.0, 0.0]) && points.last() == Some(&[1.0, 1.0]);
    (ends && (2..=32).contains(&points.len()) && points.windows(2).all(|w| w[1][0] > w[0][0])).then_some(points)
}

/// A photo's `crs:Look` carrying an identity 2×2×2 colour table, the profile's own settings and a point curve.
#[cfg(test)]
pub(crate) fn test_embedded_look_xmp() -> String {
    // the DNG SDK's big table: kind 1 (RGB), version 1, three dimensions, two samples a side, the samples as
    // differences from the identity, then primaries (sRGB) and gamma (sRGB)
    let mut raw = Vec::new();
    for v in [1u32, 1, 3, 2] {
        raw.extend_from_slice(&v.to_le_bytes());
    }
    raw.extend_from_slice(&[0u8; 8 * 3 * 2]);
    for v in [0u32, 1] {
        raw.extend_from_slice(&v.to_le_bytes());
    }
    let mut bin = (raw.len() as u32).to_le_bytes().to_vec();
    bin.extend(miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6));
    let mut table = String::new();
    for group in bin.chunks(4) {
        let mut b = [0u8; 4];
        b[..group.len()].copy_from_slice(group);
        let mut value = u32::from_le_bytes(b);
        for _ in 0..=group.len() {
            table.push(ALPHABET[(value % 85) as usize] as char);
            value /= 85;
        }
    }
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Highlights2012="-70" crs:Shadows2012="0">
<crs:Look><rdf:Description crs:Name="Film &amp; Co" crs:Amount="0.5" crs:UUID="AB12">
<crs:Group><rdf:Alt><rdf:li xml:lang="x-default">Pack</rdf:li></rdf:Alt></crs:Group>
<crs:Parameters><rdf:Description crs:Version="14.0" crs:ProcessVersion="11.0" crs:Highlights2012="-40" crs:Shadows2012="+30"
 crs:RGBTable="AB" crs:Table_AB="{table}">
<crs:ToneCurvePV2012><rdf:Seq><rdf:li>0, 0</rdf:li><rdf:li>128, 140</rdf:li><rdf:li>255, 255</rdf:li></rdf:Seq></crs:ToneCurvePV2012>
</rdf:Description></crs:Parameters></rdf:Description></crs:Look></rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_s_own_look_is_read_with_its_table_and_settings() {
        let look = embedded_look(&test_embedded_look_xmp()).expect("a look");
        assert_eq!((look.name.as_str(), look.group.as_deref(), look.amount), ("Film & Co", Some("Pack"), 50.0));
        assert!(look.cube.starts_with("LUT_3D_SIZE"), "{}", &look.cube[..40.min(look.cube.len())]);
        // the profile's settings, without the table and its bookkeeping (and not the photo's own Highlights)
        assert_eq!(look.params.get("crs:Highlights2012"), Some(&vec!["-40".to_string()]));
        assert_eq!(look.params.get("crs:Shadows2012"), Some(&vec!["+30".to_string()]));
        assert_eq!(look.params.get("crs:ToneCurvePV2012").map(Vec::len), Some(3));
        assert!(!look.params.keys().any(|k| k.contains("Table") || k.ends_with("Version")), "{:?}", look.params.keys());
        // a look that only names its profile, and a Look profile's own file (no `crs:Look`), carry nothing to adopt
        assert!(embedded_look("<crs:Look><rdf:Description crs:Name=\"Adobe Color\"/></crs:Look>").is_none());
        assert!(embedded_look("<rdf:Description crs:PresetType=\"Look\" crs:RGBTable=\"AB\"/>").is_none());
    }

    #[test]
    fn installed_look_profiles_are_found_by_their_table_s_fingerprint() {
        let dir = std::env::temp_dir().join(format!("lc-look-tables-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Pack/Sub")).unwrap();
        std::fs::write(dir.join("Pack/Sub/Film.xmp"), test_embedded_look_xmp()).unwrap();
        // a preset that names the fingerprint without carrying the table isn't a profile
        std::fs::write(dir.join("Pack/Preset.xmp"), "<x crs:RGBTable=\"CD\"/>").unwrap();
        let found = look_tables_in(std::slice::from_ref(&dir));
        assert_eq!(found.keys().collect::<Vec<_>>(), vec!["AB"]);
        assert!(cube_from_xmp(&std::fs::read_to_string(&found["AB"]).unwrap()).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_without_a_table_is_not_a_profile() {
        assert!(cube_from_xmp("<x:xmpmeta crs:Exposure2012=\"+1\"/>").is_none());
        assert!(cube_from_xmp("crs:RGBTable=\"AB\" crs:Table_AB=\"not a table\"").is_none());
    }

    #[test]
    fn the_text_encoding_packs_five_characters_into_four_bytes() {
        assert_eq!(ascii_to_binary("10000"), vec![1, 0, 0, 0]);
        assert_eq!(ascii_to_binary("01000"), vec![85, 0, 0, 0]);
    }

    #[test]
    fn a_look_s_point_curve_is_read_as_fractions() {
        let xmp = "<crs:ToneCurvePV2012><rdf:Seq><rdf:li>0, 0</rdf:li><rdf:li>22, 16</rdf:li><rdf:li>255, 255</rdf:li></rdf:Seq></crs:ToneCurvePV2012>";
        assert_eq!(point_curve(xmp), Some(vec![[0.0, 0.0], [22.0 / 255.0, 16.0 / 255.0], [1.0, 1.0]]));
        // a curve that doesn't end at white, or isn't there
        assert_eq!(point_curve("<crs:ToneCurvePV2012><rdf:Seq><rdf:li>0, 0</rdf:li><rdf:li>200, 255</rdf:li></rdf:Seq></crs:ToneCurvePV2012>"), None);
        assert_eq!(point_curve("<x/>"), None);
        assert!(look_from_xmp("<x/>").is_none(), "no look table: not a look");
    }
}
