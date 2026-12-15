//! (LightCraft Classic) As Shot white balance against Camera Raw on real raws.
/// (LightCraft Classic) As Shot Temperature and Tint against Camera Raw's own, on real raws: every raw in
/// `LIGHTCRAFT_WB_DIR` named in `LIGHTCRAFT_WB_TSV` (lines `name<TAB>As Shot<TAB>temp<TAB>tint…`, as read from Camera
/// Raw's sidecars; rows whose white balance is not As Shot are skipped). Reads the Adobe Standard profiles installed on this Mac (an integration test: the unit tests
/// read none, `host_data_off`). Reports every raw, and fails on one more than a slider step (Camera Raw shows the
/// temperature on its slider's steps) or two tint points away, but for the EOS R50 V, whose unit calibration is not
/// modelled (`files::load::unit_calibration_reference`):
/// `LIGHTCRAFT_WB_DIR=… LIGHTCRAFT_WB_TSV=… cargo test --release -p lightcraft-engine --test it as_shot_matches_camera_raw -- --ignored --nocapture`.
#[test]
#[ignore]
fn as_shot_matches_camera_raw_on_real_raws() {
    let (Some(dir), Some(tsv)) = (std::env::var_os("LIGHTCRAFT_WB_DIR"), std::env::var_os("LIGHTCRAFT_WB_TSV")) else {
        eprintln!("set LIGHTCRAFT_WB_DIR and LIGHTCRAFT_WB_TSV");
        return;
    };
    let want: std::collections::HashMap<String, (f64, f64)> = std::fs::read_to_string(tsv)
        .expect("the tsv")
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (f.get(1)? == &"As Shot").then_some(())?;
            Some((f.first()?.to_string(), (f.get(2)?.trim().parse().ok()?, f.get(3)?.trim().trim_start_matches('+').parse().ok()?)))
        })
        .collect();
    let mut files: Vec<_> = std::fs::read_dir(dir).expect("the folder").flatten().map(|e| e.path()).collect();
    files.sort();
    let (mut checked, mut exact, mut off) = (0, 0, Vec::new());
    // (the slider's step at a temperature: 50 K to 7900 K, 100 K to 10000 K, 250 K to 17000 K, 1000 K above)
    let step = |t: f64| if t < 7900.0 { 50.0 } else if t < 10000.0 { 100.0 } else if t < 17000.0 { 250.0 } else { 1000.0 };
    for path in files {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        let Some(&(t, tint)) = want.get(stem) else { continue };
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let Ok(info) = lightcraft_engine::files::probe_bytes(&name, &std::fs::read(&path).unwrap()) else { continue };
        let Some((gt, gtint)) = info.as_shot_wb else { continue };
        checked += 1;
        let ok = gt == t && gtint == tint;
        exact += usize::from(ok);
        eprintln!("{stem:24} Camera Raw {t:6.0} {tint:+4.0}   here {gt:6.0} {gtint:+4.0} {}", if ok { "" } else { "  <-" });
        if ((gt - t).abs() > step(t) || (gtint - tint).abs() > 2.0) && !stem.contains("R50V") {
            off.push(stem.to_string());
        }
    }
    eprintln!("{exact} of {checked} exactly as Camera Raw reads them");
    assert!(checked > 0, "no raw named in the tsv was read");
    assert!(off.is_empty(), "more than a step from Camera Raw: {off:?}");
}
