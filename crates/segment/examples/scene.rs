//! Runs the scene model on a raw RGB file: `scene <model dir> <rgb file> <w> <h> <out prefix>`. Writes one 1024²
//! coverage file per scene class found (`<prefix>-<class>.gray`) and prints the timings.
use lightcraft_segment::segformer::{Scene, SegFormer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().collect();
    let [_, dir, file, w, h, out] = a.as_slice() else { return Err("usage: scene <model dir> <rgb> <w> <h> <out prefix>".into()) };
    let (w, h): (usize, usize) = (w.parse()?, h.parse()?);
    let rgb = std::fs::read(file)?;
    let t = std::time::Instant::now();
    let m = SegFormer::load(std::path::Path::new(dir))?;
    println!("load {:.2}s, {} classes", t.elapsed().as_secs_f64(), m.labels.len());
    let t = std::time::Instant::now();
    let found = m.select(&rgb, w, h, &Scene::ALL, 1024)?;
    println!("select {:.2}s", t.elapsed().as_secs_f64());
    for (scene, cov) in Scene::ALL.iter().zip(found) {
        let Some(cov) = cov else { continue };
        let area = cov.iter().filter(|v| **v > 0.5).count() as f32 / cov.len() as f32;
        println!("{scene:?} {area:.3}");
        std::fs::write(format!("{out}-{scene:?}.gray"), cov.iter().map(|v| (v * 255.0) as u8).collect::<Vec<u8>>())?;
    }
    Ok(())
}
