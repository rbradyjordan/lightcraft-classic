//! Generative spots in the settings: they round-trip, and settings without them keep their JSON.

use crate::{DevelopSettings, GenFill, GenHole, GenModelPin, GenState, GenVariation, Spot, SpotMode};
use lightcraft_geom::Point;

fn generative() -> Spot {
    Spot {
        mode: SpotMode::Generative,
        points: vec![Point::new(0.4, 0.5), Point::new(0.45, 0.52)],
        size: 0.03,
        generated: Some(GenFill {
            uid: 77,
            engine: "lama".into(),
            engine_pinned: true,
            model: Some(GenModelPin { pack: "remove".into(), version: "1".into(), sha256: "ab".repeat(32) }),
            input_key: "k1".into(),
            variations: vec![
                GenVariation { seed: 1, blob: "cd".repeat(32), w: 512, h: 384, context: [0.1, 0.2, 0.6, 0.7], hole: None },
                GenVariation {
                    seed: 2,
                    blob: "ef".repeat(32),
                    w: 512,
                    h: 384,
                    context: [0.1, 0.2, 0.6, 0.7],
                    hole: Some(GenHole { points: vec![[0.4, 0.5], [0.45, 0.52]], radius: 0.03, shape: 12345 }),
                },
            ],
            selected: 1,
            generation: 1,
            state: GenState::NeedsUpdate,
        }),
        ..Default::default()
    }
}

#[test]
fn a_generative_spot_round_trips() {
    let mut s = DevelopSettings::default();
    s.spots.push(generative());
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains("\"generative\"") && json.contains("\"needsUpdate\""), "{json}");
    let back: DevelopSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(back.spots, s.spots);
    assert_eq!(back.spots[0].generated.as_ref().and_then(|g| g.current()).map(|v| v.seed), Some(2));
}

#[test]
fn spots_of_the_older_modes_keep_their_json() {
    // written before generative spots existed: the same text comes back, with no `gen` key
    let old = r#"{"mode":"fill","points":[{"x":0.5,"y":0.5}],"size":0.02,"feather":50.0,"opacity":100.0,"source_offset":null}"#;
    let spot: Spot = serde_json::from_str(old).unwrap();
    assert_eq!((spot.mode, spot.generated.is_none()), (SpotMode::Fill, true));
    assert_eq!(serde_json::to_string(&spot).unwrap(), old);
}

#[test]
fn a_generative_spot_missing_its_fill_loads_as_pending_work() {
    // a sidecar or agent may name the mode alone: it loads, with no variations to render
    let spot: Spot = serde_json::from_str(r#"{"mode":"generative","points":[{"x":0.5,"y":0.5}],"gen":{"engine":"patchmatch"}}"#).unwrap();
    let g = spot.generated.unwrap();
    assert!(g.current().is_none() && g.variations.is_empty());
}
