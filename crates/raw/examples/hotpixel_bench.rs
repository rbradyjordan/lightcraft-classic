//! `cargo run --release -p lightcraft-raw --example hotpixel_bench -- [N] FILE...`
//!
//! Times Remove Hot Pixels (`RawImage::suppress_hot_pixels`, the default limit) on each file's decoded mosaic:
//! the fastest and the median of N runs (default 9), how many photosites were replaced, and a SHA-256 of the
//! mosaic afterwards (to compare two builds bit for bit).

use lightcraft_raw::{RawData, decode};
use sha2::{Digest, Sha256};
use std::time::Instant;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let n = match args.first().and_then(|a| a.parse::<usize>().ok()) {
        Some(n) => {
            args.remove(0);
            n.max(1)
        }
        None => 9,
    };
    for path in &args {
        let bytes = std::fs::read(path).expect("read");
        let raw = decode(&bytes).expect("decode");
        let name = std::path::Path::new(path).file_name().map_or(path.clone(), |s| s.to_string_lossy().into_owned());
        let mut times = Vec::with_capacity(n);
        let mut replaced = 0;
        let mut digest = String::new();
        for i in 0..n {
            let mut r = raw.clone();
            let t = Instant::now();
            replaced = r.suppress_hot_pixels();
            times.push(t.elapsed().as_secs_f64() * 1e3);
            if i == 0 {
                let mut h = Sha256::new();
                if let RawData::U16(d) = &r.data {
                    for v in d {
                        h.update(v.to_le_bytes());
                    }
                }
                digest = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
            }
        }
        times.sort_by(f64::total_cmp);
        println!(
            "{name} {}x{} cfa {:?}: min {:.1} ms, median {:.1} ms, max {:.1} ms over {n}; replaced {replaced}; sha256 {digest}",
            raw.width,
            raw.height,
            raw.cfa.as_ref().map(|c| (c.width, c.height)),
            times[0],
            times[n / 2],
            times[n - 1]
        );
    }
}
