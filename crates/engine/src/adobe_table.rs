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

#[cfg(test)]
mod tests {
    use super::*;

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
}
