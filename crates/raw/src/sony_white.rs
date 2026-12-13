//! The white balance of Sony's downsized lossless raws (ILCE-7M4 "M" and "S" sizes: compression 7 with photometric
//! YCbCr), which the decoder delivers as linear RGB already scaled by the camera and gives unit multipliers.
//!
//! Measured on 18 ILCE-7M4 files against Adobe DNG Converter's output for the same files (Dec 2026): the camera scaled
//! the samples by its *auto* white balance, and the raw IFD's `0x7039` holds the as-shot gains over those auto gains
//! (about 0.93, 1, 1.19 on every file). The as-shot gains are `WB_RGGBLevels` (`0x7313`, written plain in the raw
//! IFD). DNG Converter writes the auto gains as `AnalogBalance` (`0x7313` / `0x7039`, green 1) and `1 / 0x7039`
//! as `AsShotNeutral`: on DSC08411 that is 2.410 / 1 / 1.666 and 1 / 0.930 / 0.784, which these functions reproduce.

use craft_tiff::{Tiff, tags as t};

/// `WB_RGGBLevels`: the as-shot gains (R, G, G, B).
const WB_RGGB: u16 = 0x7313;
/// The as-shot gains over the auto gains the samples were scaled by (R, G, B).
const SHOT_OVER_AUTO: u16 = 0x7039;
/// TIFF photometric interpretation YCbCr.
const YCBCR: u16 = 6;

/// The DNG colour tags of a Sony linear (YCbCr) raw's white balance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinearWhite {
    /// The gains the camera already applied (green 1): DNG `AnalogBalance`.
    pub analog_balance: [f64; 3],
    /// The as-shot white in the stored samples (largest 1): DNG `AsShotNeutral`.
    pub as_shot_neutral: [f64; 3],
}

/// The white-balance tags of a Sony ARW whose image is linear YCbCr, read from its raw IFD; `None` for any other
/// file, or when either tag is missing or implausible.
pub fn sony_linear_white(bytes: &[u8]) -> Option<LinearWhite> {
    let tiff = Tiff::parse(bytes).ok()?;
    let ifd = tiff.all_ifds().into_iter().find(|i| i.u16(t::PHOTOMETRIC) == Some(YCBCR) && i.contains(WB_RGGB) && i.contains(SHOT_OVER_AUTO))?;
    linear_white(&ifd.f64s(WB_RGGB)?, &ifd.f64s(SHOT_OVER_AUTO)?)
}

/// [`LinearWhite`] from `WB_RGGBLevels` (R, G, G, B) and the as-shot over auto gains (R, G, B).
pub(crate) fn linear_white(levels: &[f64], shot_over_auto: &[f64]) -> Option<LinearWhite> {
    let (&[r, g1, g2, b], &[sr, sg, sb]) = (levels, shot_over_auto) else { return None };
    let g = (g1 + g2) / 2.0;
    let plausible = |v: f64| v.is_finite() && (0.2..=8.0).contains(&v);
    if !(g > 0.0 && sg > 0.0) {
        return None;
    }
    let (shot_r, shot_b) = (r / g, b / g);
    let (ratio_r, ratio_b) = (sr / sg, sb / sg);
    let (auto_r, auto_b) = (shot_r / ratio_r, shot_b / ratio_b);
    if ![shot_r, shot_b, ratio_r, ratio_b, auto_r, auto_b].into_iter().all(plausible) {
        return None;
    }
    // the stored samples' response to the as-shot white is the auto gains over the as-shot ones
    let neutral = [1.0 / ratio_r, 1.0, 1.0 / ratio_b];
    let top = neutral.iter().copied().fold(f64::MIN, f64::max);
    Some(LinearWhite { analog_balance: [auto_r, 1.0, auto_b], as_shot_neutral: neutral.map(|v| v / top) })
}

/// `DNGPrivateData`, which in an ARW points at Sony's `SR2Private` IFD.
const SR2_PRIVATE: u16 = 0xc634;
/// In `SR2Private`: the enciphered `SR2SubIFD`'s offset, length and key.
const SR2_SUB_OFFSET: u16 = 0x7200;
const SR2_SUB_LENGTH: u16 = 0x7201;
const SR2_SUB_KEY: u16 = 0x7221;
/// In `SR2SubIFD`: `WB_RGBLevels6000K` (R, G, B).
const WB_6000K: u16 = 0x782b;
/// The longest `SR2SubIFD` read (they run to about 35 KB).
const MAX_SR2: usize = 1 << 20;

/// The camera's white-balance gains for its 6000 K preset (R, G, B as written), from the enciphered `SR2SubIFD`
/// (`WB_RGBLevels6000K`, `0x782b`); `None` when the file has no such block or tag. Sony writes one set per camera unit
/// (2725 / 1024 / 1508 and 2747 / 1024 / 1502 on one ILCE-7M4 on two days, 2552 / 1024 / 1436 on an ILCE-7), and
/// Camera Raw calibrates each unit by it.
pub fn sony_preset_6000k(bytes: &[u8]) -> Option<[f64; 3]> {
    let tiff = Tiff::parse(bytes).ok()?;
    let order = tiff.order;
    // written as four bytes (DNG's type for the tag) holding a 32-bit offset in the file's byte order
    let ifd0 = tiff.ifds.first()?;
    let private = match ifd0.bytes(SR2_PRIVATE) {
        Some(b) if b.len() == 4 => order.u32([b[0], b[1], b[2], b[3]]),
        _ => ifd0.u32(SR2_PRIVATE)?,
    } as usize;
    let tag = |dir: &[u8], at: usize, want: u16| -> Option<(u16, u32, usize)> {
        let n = order.read_u16(dir, at)? as usize;
        (0..n.min(512)).map(|i| at + 2 + 12 * i).find_map(|e| {
            (order.read_u16(dir, e)? == want).then(|| Some((order.read_u16(dir, e + 2)?, order.read_u32(dir, e + 4)?, e + 8)))?
        })
    };
    let value = |want: u16| tag(bytes, private, want).and_then(|(_, _, at)| order.read_u32(bytes, at));
    let (start, len, key) = (value(SR2_SUB_OFFSET)? as usize, value(SR2_SUB_LENGTH)? as usize, value(SR2_SUB_KEY)?);
    if len < 2 || len > MAX_SR2 {
        return None;
    }
    let mut block = bytes.get(start..start.checked_add(len)?)?.to_vec();
    sony_decrypt(&mut block, key);
    // offsets inside the block are file offsets
    let (kind, count, at) = tag(&block, 0, WB_6000K)?;
    // SHORT or SSHORT (Sony writes the latter)
    if !(kind == 3 || kind == 8) || count != 3 {
        return None;
    }
    let at = (order.read_u32(&block, at)? as usize).checked_sub(start)?;
    let v: Vec<f64> = (0..3).map(|i| order.read_u16(&block, at + 2 * i).map(f64::from)).collect::<Option<_>>()?;
    (v[1] > 0.0 && v.iter().all(|x| (0.2..=8.0).contains(&(x / v[1])))).then(|| [v[0], v[1], v[2]])
}

/// Sony's `SR2SubIFD` cipher (as dcraw's `sony_decrypt` and ExifTool's `Decipher` describe it): a 127-word pad from
/// the key, each 32-bit big-endian word of the block XORed with the next pad word.
fn sony_decrypt(block: &mut [u8], key: u32) {
    let mut pad = [0u32; 128];
    let mut k = key;
    for p in pad.iter_mut().take(4) {
        k = k.wrapping_mul(48_828_125).wrapping_add(1);
        *p = k;
    }
    pad[3] = (pad[3] << 1) | ((pad[0] ^ pad[2]) >> 31);
    for p in 4..127 {
        pad[p] = ((pad[p - 4] ^ pad[p - 2]) << 1) | ((pad[p - 3] ^ pad[p - 1]) >> 31);
    }
    let mut p = 127usize;
    for word in block.chunks_exact_mut(4) {
        p += 1;
        pad[(p - 1) & 127] = pad[p & 127] ^ pad[(p + 64) & 127];
        let v = u32::from_be_bytes([word[0], word[1], word[2], word[3]]) ^ pad[(p - 1) & 127];
        word.copy_from_slice(&v.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tags_give_what_dng_converter_writes() {
        // DSC08411 (ILCE-7M4, M size): WB_RGGBLevels 2295 1024 1024 2024, 0x7039 0.9299027553 1 1.186400938;
        // DNG Converter: AnalogBalance 2.410156 1 1.666016, AsShotNeutral 1 0.929903 0.783801
        let w = linear_white(&[2295.0, 1024.0, 1024.0, 2024.0], &[0.929_902_755_3, 1.0, 1.186_400_938]).unwrap();
        for (got, want) in w.analog_balance.iter().zip([2.410_156, 1.0, 1.666_016]) {
            assert!((got - want).abs() < 1e-3, "{:?}", w.analog_balance);
        }
        for (got, want) in w.as_shot_neutral.iter().zip([1.0, 0.929_903, 0.783_801]) {
            assert!((got - want).abs() < 1e-3, "{:?}", w.as_shot_neutral);
        }
    }

    #[test]
    fn implausible_tags_give_nothing() {
        assert_eq!(linear_white(&[2295.0, 0.0, 0.0, 2024.0], &[0.93, 1.0, 1.19]), None);
        assert_eq!(linear_white(&[2295.0, 1024.0, 1024.0, 2024.0], &[0.0, 1.0, 1.19]), None);
        assert_eq!(linear_white(&[2295.0, 1024.0, 1024.0], &[0.93, 1.0, 1.19]), None);
        assert_eq!(sony_linear_white(b"not a tiff"), None);
        assert_eq!(sony_preset_6000k(b"not a tiff"), None);
    }

    #[test]
    fn the_cipher_undoes_itself() {
        // XOR with the same pad: enciphering twice gives the block back, and the first words change
        let plain: Vec<u8> = (0..64u8).collect();
        let mut b = plain.clone();
        sony_decrypt(&mut b, 0x4433_2211);
        assert_ne!(b, plain);
        sony_decrypt(&mut b, 0x4433_2211);
        assert_eq!(b, plain);
    }

    #[test]
    #[ignore = "needs the owner's ILCE-7M4 raw: LIGHTCRAFT_SONY_ARW=/path/DSC08320.ARW"]
    fn the_6000k_preset_is_read_from_the_enciphered_block() {
        let Ok(path) = std::env::var("LIGHTCRAFT_SONY_ARW") else { return };
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(sony_preset_6000k(&bytes), Some([2725.0, 1024.0, 1508.0]));
    }
}
