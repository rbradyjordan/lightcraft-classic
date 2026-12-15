//! LightCraft Classic: colour temperature and tint as the DNG SDK (`dng_temperature`) and Camera Raw read them.
//!
//! Robertson's isotemperature lines (31 lines from 0 to 600 mired, with the SDK's corrected u = 0.24792 at
//! 325 mired), interpolated linearly in mired; tint is the distance along the interpolated line in CIE 1960 (u, v)
//! times -3000 (`kTintScale`), so a positive tint is a magenta correction of a green white. A raw's Kelvin scale
//! (Temperature / Tint on a raw whose colour model gives its white balance) reads and writes through these, so its
//! numbers mean what they mean in Camera Raw and Lightroom: D65 is 6504 K / +9.8, illuminant A 2856 K / 0.
//!
//! The rendered and relative scales (JPEGs, fitted looks) keep [`crate::cct`]. The develop pipeline has its own copy
//! (`craft_develop::dng_temp`, in the vendored crate); keep the two the same.

use crate::Xy;

/// `(mired, u, v, slope)` of each isotemperature line.
const LINES: [(f64, f64, f64, f64); 31] = [
    (0.0, 0.18006, 0.26352, -0.24341),
    (10.0, 0.18066, 0.26589, -0.25479),
    (20.0, 0.18133, 0.26846, -0.26876),
    (30.0, 0.18208, 0.27119, -0.28539),
    (40.0, 0.18293, 0.27407, -0.30470),
    (50.0, 0.18388, 0.27709, -0.32675),
    (60.0, 0.18494, 0.28021, -0.35156),
    (70.0, 0.18611, 0.28342, -0.37915),
    (80.0, 0.18740, 0.28668, -0.40955),
    (90.0, 0.18880, 0.28997, -0.44278),
    (100.0, 0.19032, 0.29326, -0.47888),
    (125.0, 0.19462, 0.30141, -0.58204),
    (150.0, 0.19962, 0.30921, -0.70471),
    (175.0, 0.20525, 0.31647, -0.84901),
    (200.0, 0.21142, 0.32312, -1.0182),
    (225.0, 0.21807, 0.32909, -1.2168),
    (250.0, 0.22511, 0.33439, -1.4512),
    (275.0, 0.23247, 0.33904, -1.7298),
    (300.0, 0.24010, 0.34308, -2.0637),
    (325.0, 0.24792, 0.34655, -2.4681),
    (350.0, 0.25591, 0.34951, -2.9641),
    (375.0, 0.26400, 0.35200, -3.5814),
    (400.0, 0.27218, 0.35407, -4.3633),
    (425.0, 0.28039, 0.35577, -5.3762),
    (450.0, 0.28863, 0.35714, -6.7262),
    (475.0, 0.29685, 0.35823, -8.5955),
    (500.0, 0.30505, 0.35907, -11.324),
    (525.0, 0.31320, 0.35968, -15.628),
    (550.0, 0.32129, 0.36011, -23.325),
    (575.0, 0.32931, 0.36038, -40.770),
    (600.0, 0.33724, 0.36051, -116.45),
];

/// Tint units per unit of distance along an isotemperature line (`kTintScale`).
pub const TINT_SCALE: f64 = -3000.0;

/// Unit vector along line `i`.
fn dir(i: usize) -> (f64, f64) {
    let t = LINES[i].3;
    let len = (1.0 + t * t).sqrt();
    (1.0 / len, t / len)
}

/// The white of temperature `t` (K) and tint `tint` (`dng_temperature::Get_xy_coord`).
pub fn temp_tint_to_xy(t: f64, tint: f64) -> Xy {
    let r = 1.0e6 / t.max(1.0);
    let offset = tint / TINT_SCALE;
    let i = (0..30).find(|&i| r < LINES[i + 1].0).unwrap_or(29);
    let f = (LINES[i + 1].0 - r) / (LINES[i + 1].0 - LINES[i].0);
    let mut u = LINES[i].1 * f + LINES[i + 1].1 * (1.0 - f);
    let mut v = LINES[i].2 * f + LINES[i + 1].2 * (1.0 - f);
    let ((u1, v1), (u2, v2)) = (dir(i), dir(i + 1));
    let (mut u3, mut v3) = (u1 * f + u2 * (1.0 - f), v1 * f + v2 * (1.0 - f));
    let len = u3.hypot(v3);
    u3 /= len;
    v3 /= len;
    u += u3 * offset;
    v += v3 * offset;
    let d = u - 4.0 * v + 2.0;
    Xy::new(1.5 * u / d, v / d)
}

/// The temperature (K) and tint of white `xy` (`dng_temperature::Set_xy_coord`).
pub fn xy_to_temp_tint(xy: Xy) -> (f64, f64) {
    let d = 1.5 - xy.x + 6.0 * xy.y;
    let (u, v) = (2.0 * xy.x / d, 3.0 * xy.y / d);
    let (mut last_dt, mut last_du, mut last_dv) = (0.0, 0.0, 0.0);
    for i in 1..=30 {
        let (du, dv) = dir(i);
        let (uu, vv) = (u - LINES[i].1, v - LINES[i].2);
        let dt = -uu * dv + vv * du;
        if dt <= 0.0 || i == 30 {
            let dt = -dt.min(0.0);
            let f = if i == 1 { 0.0 } else { dt / (last_dt + dt) };
            let temp = 1.0e6 / (LINES[i - 1].0 * f + LINES[i].0 * (1.0 - f));
            let uu = u - (LINES[i - 1].1 * f + LINES[i].1 * (1.0 - f));
            let vv = v - (LINES[i - 1].2 * f + LINES[i].2 * (1.0 - f));
            let (mut du, mut dv) = (du * (1.0 - f) + last_du * f, dv * (1.0 - f) + last_dv * f);
            let len = du.hypot(dv);
            du /= len;
            dv /= len;
            return (temp, (uu * du + vv * dv) * TINT_SCALE);
        }
        (last_dt, last_du, last_dv) = (dt, du, dv);
    }
    (5000.0, 0.0)
}

/// Camera Raw's Temperature slider: (track position, Kelvin) knots, linear between them (measured in Lightroom
/// Classic 15, Dec 2026: 50 K a step up to 7900 K, then 100, 250 and 1000 K).
const SLIDER_KNOTS: [(f64, f64); 5] = [(0.0, 2000.0), (118.0, 7900.0), (139.0, 10000.0), (167.0, 17000.0), (200.0, 50000.0)];

/// A temperature as Camera Raw shows and stores a raw's As Shot one: on its slider's nearest step ([`SLIDER_KNOTS`];
/// 7930 K reads 7900, 10140 K 10250, 19620 K 20000), whole kelvin below the slider's 2000 K, 50000 K at most.
/// (Measured on edited DNG copies of a Canon raw opened in Camera Raw 19.)
pub fn camera_raw_temperature(t: f64) -> f64 {
    if !t.is_finite() || t < SLIDER_KNOTS[0].1 {
        return t.round();
    }
    let at = SLIDER_KNOTS
        .windows(2)
        .find(|w| t <= w[1].1)
        .map_or(SLIDER_KNOTS[4].0, |w| w[0].0 + (t - w[0].1) / (w[1].1 - w[0].1) * (w[1].0 - w[0].0))
        .round();
    SLIDER_KNOTS
        .windows(2)
        .find(|w| at <= w[1].0)
        .map_or(SLIDER_KNOTS[4].1, |w| w[0].1 + (at - w[0].0) / (w[1].0 - w[0].0) * (w[1].1 - w[0].1))
        .round()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_whites_read_as_the_dng_sdk_reads_them() {
        // D65 and illuminant A (CIE 15 xy) as the SDK's dng_temperature gives them
        let (t, tint) = xy_to_temp_tint(Xy::new(0.31271, 0.32902));
        assert!((t - 6504.0).abs() < 2.0 && (tint - 9.77).abs() < 0.1, "{t} {tint}");
        let (t, tint) = xy_to_temp_tint(Xy::new(0.44757, 0.40745));
        assert!((t - 2856.0).abs() < 2.0 && tint.abs() < 0.2, "{t} {tint}");
        let (t, tint) = xy_to_temp_tint(Xy::new(0.3457, 0.3585));
        assert!((t - 5001.0).abs() < 3.0 && (tint - 9.56).abs() < 0.2, "{t} {tint}");
    }

    #[test]
    fn temperature_and_tint_round_trip() {
        for t in [1800.0, 2000.0, 2850.0, 3200.0, 4000.0, 5000.0, 5500.0, 6500.0, 8000.0, 12000.0, 25000.0, 50000.0] {
            for tint in [-150.0, -40.0, 0.0, 12.0, 150.0] {
                let (t2, tint2) = xy_to_temp_tint(temp_tint_to_xy(t, tint));
                // (the SDK's two directions are not exact inverses away from the locus: within 0.05 K and 0.001 tint here)
                assert!((t2 - t).abs() < 0.05 && (tint2 - tint).abs() < 1e-3, "{t} {tint} → {t2} {tint2}");
            }
        }
    }

    #[test]
    fn a_positive_tint_is_a_green_white() {
        let (n, g) = (temp_tint_to_xy(5000.0, 0.0), temp_tint_to_xy(5000.0, 30.0));
        assert!(g.y > n.y);
        assert!(temp_tint_to_xy(3000.0, 0.0).x > temp_tint_to_xy(6000.0, 0.0).x);
    }

    #[test]
    fn as_shot_temperatures_land_on_camera_raws_slider_steps() {
        // what Camera Raw 19 showed for As Shot whites of these temperatures (edited DNG copies, Dec 2026)
        for (t, shown) in [
            (1902.0, 1902.0),
            (2010.0, 2000.0),
            (2030.0, 2050.0),
            (2160.0, 2150.0),
            (7670.0, 7650.0),
            (7730.0, 7750.0),
            (7870.0, 7850.0),
            (7930.0, 7900.0),
            (7970.0, 8000.0),
            (8070.0, 8100.0),
            (9870.0, 9900.0),
            (10110.0, 10000.0),
            (10140.0, 10250.0),
            (12160.0, 12250.0),
            (16780.0, 16750.0),
            (17300.0, 17000.0),
            (19620.0, 20000.0),
            (23700.0, 24000.0),
            (45300.0, 45000.0),
            (61000.0, 50000.0),
        ] {
            assert_eq!(camera_raw_temperature(t), shown, "{t}");
        }
    }
}
