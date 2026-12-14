//! LightCraft Classic's own MCP tools: the intelligent features (AI masks, Lens Blur depth, the model downloads),
//! the Lightroom import assistant and the owner's editing style. Each is a thin layer over engine commands
//! (`classic.*`, `mask.add`, `mask.adjust`, `develop.merge`), so the open window and a session without one answer
//! the same way.

use serde_json::{Value, json};

use crate::backend::Backend;
use crate::tools::{ToolResult, activate, exec, tool};

/// What the server tells a client about Classic, after the general instructions.
pub const INSTRUCTIONS: &str = "This is LightCraft Classic, a Lightroom Classic-style build: its panels, sliders and masks follow Lightroom's names and behave like them. \
Start a session with classic_status (what is installed, how many photos) and editing_style (how the owner edits: their typical slider values, presets, profiles, per camera, and what changed lately); begin an edit from their typical values instead of neutral ones, and say when you depart from them. \
One-click masks: ai_mask {kind: subject | sky | background | people | mountains | architecture | vegetation | water | natural ground | artificial ground | face skin | body skin | teeth | iris and pupil | eye sclera | lips | eyebrows | hair | clothes, values?: {exposure: -0.5, …}} makes the mask and applies the adjustments in one call; render_preview shows the result. \
ml_presets lists the Machine Learning Presets worked out for the photo from the owner's own edits (apply one as a starting point, and call them Machine Learning Presets, not AI). lens_blur {amount} blurs by real distance when the depth model is installed. intelligent_features lists and downloads the model packs. lightroom_import finds and brings in the owner's Lightroom catalogs, presets and profiles. \
Every model runs on the owner's computer: no photo, mask or edit is uploaded by the app.";

const MASK_KINDS: [&str; 19] = [
    "subject",
    "sky",
    "background",
    "people",
    "mountains",
    "architecture",
    "vegetation",
    "water",
    "natural ground",
    "artificial ground",
    "face skin",
    "body skin",
    "teeth",
    "iris and pupil",
    "eye sclera",
    "lips",
    "eyebrows",
    "hair",
    "clothes",
];

pub fn tools() -> Vec<Value> {
    let photo_id = json!({"type": "integer", "description": "Photo id (default: the active photo). Makes that photo active first."});
    vec![
        tool(
            "classic_status",
            "LightCraft Classic status",
            "What this LightCraft Classic can do now: which intelligent features are installed (model packs, their size and state), which one-click masks work, whether Lens Blur has depth, disk use, and how many photos the library holds. Everything runs on the owner's computer.",
            json!({}),
            &[],
        ),
        tool(
            "editing_style",
            "Owner's editing style",
            "How the library's owner edits, summed up from the settings their edited photos carry: the controls they move and their typical values (median and quartiles), per camera, favourite presets and profiles, how they use masks, what changed in the last 90 days, and with `history` the weekly record kept so far. Read it before editing for them and start from their values. Numbers and names only: no pixels, no file paths.",
            json!({"history": {"type": "boolean", "description": "Also return the weekly lines kept so far (trends over months)"}}),
            &[],
        ),
        tool(
            "ai_mask",
            "One-click AI mask",
            "Make a one-click mask on the photo, as Lightroom's Masking panel does, and optionally adjust it in the same call. subject, people, background and the People parts (the face parts, body skin and clothes) use macOS Vision; sky and the landscape kinds need the scene pack (intelligent_features). Returns the new mask's id; look with render_preview.",
            json!({
                "id": photo_id,
                "kind": {"type": "string", "enum": MASK_KINDS, "description": "What to select"},
                "name": {"type": "string", "description": "The mask's name in the panel (default: the kind)"},
                "values": {"type": "object", "description": "Adjustments for the mask, e.g. {\"exposure\": -0.6, \"dehaze\": 12}: exposure, contrast, highlights, shadows, whites, blacks, temp, tint, texture, clarity, dehaze, saturation, sharpness, noise, amount"}
            }),
            &["kind"],
        ),
        tool(
            "ml_presets",
            "Machine Learning Presets",
            "The presets LightCraft Classic works out for a photo from the owner's own edits: what they did to photos taken in the same situation (camera, ISO, time of day, lens), what they do to most photos, what they do lately, and a general starting point. Each has a name, why, and its settings. `apply` applies one by key; `save` keeps it in the Presets panel's Machine Learning Presets group. Call these Machine Learning Presets when talking to the owner.",
            json!({
                "id": photo_id,
                "apply": {"type": "string", "enum": ["similar", "usual", "lately", "craft"], "description": "Apply this suggestion to the photo"},
                "save": {"type": "string", "enum": ["similar", "usual", "lately", "craft"], "description": "Keep this suggestion as a preset"},
                "name": {"type": "string", "description": "With save: the preset's name (default: the suggested name)"}
            }),
            &[],
        ),
        tool(
            "lens_blur",
            "Lens Blur",
            "Turn Lens Blur on or off and set its amount. With the depth pack installed the blur grows with real distance from the subject, like a fast lens; without it, with distance in the frame.",
            json!({
                "id": photo_id,
                "enabled": {"type": "boolean", "description": "Default true"},
                "amount": {"type": "number", "description": "Blur amount 0..100 (default 50)"},
                "boost": {"type": "number", "description": "Bokeh highlight boost 0..100"}
            }),
            &[],
        ),
        tool(
            "intelligent_features",
            "Intelligent features",
            "List LightCraft Classic's model packs (objects: Select Objects, 323 MB; scene: Sky and Landscape masks, 110 MB; depth: Lens Blur depth, 50 MB; remove: LaMa, the fast fill for generative Remove, 216 MB; generate: RORem, the diffusion fill for generative Remove, 3.8 GB, under the CreativeML Open RAIL++-M licence's use restrictions) or download one. Downloads come from Hugging Face over HTTPS, run in the background, and the models then run only on the owner's computer. Ask the owner before downloading.",
            json!({
                "action": {"type": "string", "enum": ["status", "download", "cancel"], "description": "Default status"},
                "pack": {"type": "string", "enum": ["objects", "scene", "depth", "remove", "generate", "all"], "description": "For download and cancel"}
            }),
            &[],
        ),
        tool(
            "lightroom_import",
            "Lightroom import assistant",
            "Find what Lightroom Classic and Camera Raw left on the owner's computer (catalogs, Develop presets, preset packs, camera and creative profiles), or import it. Everything is only read; catalogs and Adobe's folders are never changed. find lists it; presets imports every preset and profile found (dryRun to preview); catalog imports one .lrcat (its photos, folders, collections, ratings, keywords and Develop settings).",
            json!({
                "what": {"type": "string", "enum": ["find", "presets", "catalog"], "description": "Default find"},
                "path": {"type": "string", "description": "For catalog: the .lrcat file (one of find's catalogs)"},
                "dryRun": {"type": "boolean", "description": "For presets: report what would be imported and keep nothing"}
            }),
            &[],
        ),
    ]
}

/// Run one of Classic's tools; `None` when `name` is not one.
pub fn call(b: &mut dyn Backend, name: &str, args: &Value) -> Option<ToolResult> {
    let s = |k: &str| args.get(k).and_then(Value::as_str);
    Some(match name {
        "classic_status" => ToolResult::from(exec(b, "classic.status", json!({}))),
        "editing_style" => ToolResult::from(exec(b, "classic.style", json!({"history": args.get("history").and_then(Value::as_bool).unwrap_or(false)}))),
        "ai_mask" => {
            let Some(kind) = s("kind") else { return Some(ToolResult::error("missing `kind`")) };
            let label = s("name").map(str::to_string).unwrap_or_else(|| {
                let mut c = kind.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            });
            let params = match kind {
                "subject" | "sky" | "background" | "people" => json!({"kind": kind, "name": label}),
                "mountains" | "architecture" | "vegetation" | "water" | "natural ground" | "artificial ground" => json!({"kind": "landscape", "class": kind, "name": label}),
                "face skin" | "body skin" | "teeth" | "iris and pupil" | "eye sclera" | "lips" | "eyebrows" | "hair" | "clothes" => {
                    json!({"kind": "part", "part": kind, "name": label})
                }
                other => return Some(ToolResult::error(format!("no mask kind `{other}`; one of: {}", MASK_KINDS.join(", ")))),
            };
            ToolResult::from(activate(b, args).and_then(|_| {
                let made = exec(b, "mask.add", params)?;
                let mut out = json!({"mask": made, "kind": kind});
                if let Some(values) = args.get("values").filter(|v| v.is_object()) {
                    exec(b, "mask.adjust", json!({"values": values}))?;
                    out["adjusted"] = values.clone();
                }
                Ok(out)
            }))
        }
        "ml_presets" => ToolResult::from(activate(b, args).and_then(|_| {
            if let Some(key) = s("apply") {
                exec(b, "classic.suggest.apply", json!({"key": key}))
            } else if let Some(key) = s("save") {
                let mut p = json!({"key": key});
                if let Some(n) = s("name") {
                    p["name"] = json!(n);
                }
                exec(b, "classic.suggest.save", p)
            } else {
                exec(b, "classic.suggest", json!({}))
            }
        })),
        "lens_blur" => {
            let mut blur = json!({"enabled": args.get("enabled").and_then(Value::as_bool).unwrap_or(true)});
            if let Some(a) = args.get("amount").and_then(Value::as_f64) {
                blur["amount"] = json!(a.clamp(0.0, 100.0));
            }
            if let Some(a) = args.get("boost").and_then(Value::as_f64) {
                blur["boost"] = json!(a.clamp(0.0, 100.0));
            }
            ToolResult::from(activate(b, args).and_then(|_| {
                exec(b, "develop.merge", json!({"settings": {"lens_blur": blur}}))?;
                let status = exec(b, "classic.status", json!({}))?;
                Ok(json!({"ok": true, "lensBlur": blur, "usesDepth": status["lensBlurDepth"]}))
            }))
        }
        "intelligent_features" => match (s("action").unwrap_or("status"), s("pack")) {
            ("status", _) => ToolResult::from(exec(b, "classic.status", json!({})).map(|v| json!({"models": v["models"], "disk": v["disk"], "runsLocally": v["runsLocally"]}))),
            ("download", Some(pack)) => ToolResult::from(exec(b, "classic.models.download", json!({"pack": pack}))),
            ("cancel", Some(pack)) if pack != "all" => ToolResult::from(exec(b, "classic.models.cancel", json!({"pack": pack})).map(|_| json!({"cancelled": pack}))),
            ("download" | "cancel", _) => ToolResult::error("give `pack`: objects, scene, depth, remove or generate (download also takes all)"),
            (other, _) => ToolResult::error(format!("no action `{other}`: status, download or cancel")),
        },
        "lightroom_import" => match s("what").unwrap_or("find") {
            "find" => ToolResult::from(exec(b, "classic.lightroom.find", json!({}))),
            "presets" => ToolResult::from(exec(b, "classic.lightroom.importPresets", json!({"dryRun": args.get("dryRun").and_then(Value::as_bool).unwrap_or(false)}))),
            "catalog" => match s("path") {
                Some(path) => ToolResult::from(exec(b, "library.importLightroom", json!({"path": path}))),
                None => ToolResult::error("give `path`: the .lrcat file (lightroom_import {what: \"find\"} lists the catalogs found)"),
            },
            other => ToolResult::error(format!("no `{other}`: find, presets or catalog")),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records the engine commands a tool runs.
    #[derive(Default)]
    struct Seen(Vec<Value>);

    impl Backend for Seen {
        fn call(&mut self, _method: &str, params: Value) -> Result<Value, String> {
            self.0.push(params);
            Ok(json!({"id": 1}))
        }
        fn has_ui(&self) -> bool {
            false
        }
        fn describe(&self) -> String {
            "seen".into()
        }
    }

    #[test]
    fn body_skin_and_clothes_are_one_click_people_parts() {
        for (kind, label) in [("body skin", "Body skin"), ("clothes", "Clothes")] {
            let mut b = Seen::default();
            let r = call(&mut b, "ai_mask", &json!({"kind": kind})).expect("a Classic tool");
            assert!(!r.is_error, "{kind}");
            assert_eq!(b.0[0], json!({"command": "mask.add", "params": {"kind": "part", "part": kind, "name": label}}));
        }
        // every People part offered is one the engine makes
        for kind in MASK_KINDS.iter().skip_while(|k| **k != "face skin") {
            assert!(
                matches!(lightcraft_engine::classic_vision::VisionKind::parse(kind), Some(lightcraft_engine::classic_vision::VisionKind::Part(_))),
                "{kind}"
            );
        }
        assert!(INSTRUCTIONS.contains("body skin") && INSTRUCTIONS.contains("clothes"));
    }
}
