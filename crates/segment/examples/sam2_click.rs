//! Runs SAM 2 on a raw RGB file: `sam2_click <model dir> <rgb file> <w> <h> <x> <y> <out.raw> [cpu]` (x, y 0..1;
//! `subject` for x selects the subject). Writes the 288² mask as bytes and prints the score.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().collect();
    let [_, dir, file, w, h, x, y, out, rest @ ..] = a.as_slice() else { return Err("usage".into()) };
    let (w, h): (usize, usize) = (w.parse()?, h.parse()?);
    let rgb = std::fs::read(file)?;
    let t = std::time::Instant::now();
    let dir = std::path::Path::new(dir);
    let mut m = if rest.is_empty() { lightcraft_segment::Sam3::load(dir)? } else { lightcraft_segment::Sam3::load_cpu(dir)? };
    println!("load {:.2}s on {}", t.elapsed().as_secs_f64(), lightcraft_segment::device_name(m.device()));
    let t = std::time::Instant::now();
    let mut enc = m.encode(&rgb, w, h)?;
    println!("encode {:.2}s", t.elapsed().as_secs_f64());
    let t = std::time::Instant::now();
    let p = if x == "subject" {
        m.segment_subject(&mut enc, None, 0.5)?.ok_or("none")?
    } else {
        m.segment_clicks(&mut enc, &[lightcraft_segment::Click { x: x.parse()?, y: y.parse()?, positive: true }])?
    };
    println!("predict {:.2}s score {:.3} area {:.3}", t.elapsed().as_secs_f64(), p.score, p.logits.iter().filter(|v| **v > 0.0).count() as f32 / p.logits.len() as f32);
    std::fs::write(out, p.logits.iter().map(|v| if *v > 0.0 { 255u8 } else { 0 }).collect::<Vec<u8>>())?;
    Ok(())
}
