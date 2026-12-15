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
Bracketed shoots (real estate, interiors), as in Lightroom Classic: auto_stack puts each exposure bracket in a stack (leave gap out and it is fitted to the shoot; preview: true only counts), list_stacks shows the stacks with each photo's exposure, and merge_hdr_stacks makes one HDR for each stack and puts it on top of that stack. In the open window the merges run in the background and the tool waits for them. \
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
            "auto_stack",
            "Auto-Stack by Capture Time",
            "Lightroom Classic's Photo > Stacking > Auto-Stack by Capture Time: put photos taken close together into stacks, e.g. each exposure bracket of a real-estate shoot. Photos already in a stack are left as they are. Returns {stacks, photos, gap, unstacked}: the stacks made, the photos in them, the gap used and the photos left in no stack. Undoable.",
            json!({
                "gap": {"type": "number", "description": "Time between stacks in seconds: two photos taken at most this far apart go in one stack. Leave out to fit it to the shoot: the gap that keeps each exposure bracket in a stack of its own (60 when the photos hold no bracket)"},
                "ids": {"type": "array", "items": {"type": "integer"}, "description": "The photos to stack (default: the selection when it holds several photos, else every photo in view)"},
                "preview": {"type": "boolean", "description": "Only count what the gap would do; stack nothing"},
                "collapsed": {"type": "boolean", "description": "Leave the new stacks collapsed, one cell each (default true; Lightroom's dialog leaves them open)"},
                "splitBrackets": {"type": "boolean", "description": "Give each exposure bracket a stack of its own when several were shot back to back within the gap (default true)"}
            }),
            &[],
        ),
        tool(
            "list_stacks",
            "List stacks",
            "The library's stacks in capture order: each with its id, whether it is collapsed, its top photo, the Photo Merge results it holds (merged) and its photos from the top down with file name, capture time, shutter, aperture, ISO and exposure bias. Use it to check brackets before merging and to find the HDRs afterwards.",
            json!({"ids": {"type": "array", "items": {"type": "integer"}, "description": "Only the stacks these photos are in (default: every stack)"}}),
            &[],
        ),
        tool(
            "merge_hdr_stacks",
            "HDR for each stack",
            "Lightroom Classic's Photo Merge > HDR on a selection of collapsed stacks: one HDR for each stack, written as <first photo>-HDR.dng beside its sources, imported and put on top of its stack. By default every stack that holds no HDR yet is merged. Returns {merged, failed, stacks}; in the open window the merges run in the background one after the other and this waits for them (up to `wait` seconds; running: true means they go on, list_stacks shows what is done).",
            json!({
                "ids": {"type": "array", "items": {"type": "integer"}, "description": "Merge the stacks these photos are in (any photo of a stack names it); loose bracketed photos among them are merged too"},
                "again": {"type": "boolean", "description": "With no ids: also merge stacks that already hold an HDR (default false)"},
                "align": {"type": "boolean", "description": "Auto Align (default: as last used, true at first)"},
                "deghost": {"type": "string", "enum": ["none", "low", "medium", "high"], "description": "Deghost Amount (default: as last used, none at first)"},
                "autoSettings": {"type": "boolean", "description": "Auto Settings on each HDR (default: as last used, true at first)"},
                "wait": {"type": "number", "description": "Open window only: seconds to wait for the merges (default 120, at most 600)"}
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
        "auto_stack" => {
            let mut p = json!({"gap": args.get("gap").filter(|g| g.is_number()).cloned().unwrap_or(json!("brackets"))});
            p["collapsed"] = json!(args.get("collapsed").and_then(Value::as_bool).unwrap_or(true));
            p["splitBrackets"] = json!(args.get("splitBrackets").and_then(Value::as_bool).unwrap_or(true));
            for k in ["ids", "preview"] {
                if let Some(v) = args.get(k).filter(|v| !v.is_null()) {
                    p[k] = v.clone();
                }
            }
            ToolResult::from(exec(b, "stack.auto", p))
        }
        "list_stacks" => {
            let p = match args.get("ids").filter(|v| !v.is_null()) {
                Some(ids) => json!({"ids": ids}),
                None => json!({}),
            };
            ToolResult::from(exec(b, "stack.list", p))
        }
        "merge_hdr_stacks" => ToolResult::from(merge_hdr_stacks(b, args)),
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

/// `merge_hdr_stacks`: one HDR for each stack (`merge.hdrBatch` with `stack: true`), then the stacks as they are.
/// A session without a window merges before it answers; the open window starts the merges in the background, so
/// this waits while its activity list holds a merge.
fn merge_hdr_stacks(b: &mut dyn Backend, args: &Value) -> Result<Value, String> {
    let ids: Vec<Value> = match args.get("ids").and_then(Value::as_array) {
        Some(ids) if !ids.is_empty() => ids.clone(),
        _ => {
            // every stack without an HDR yet (all of them with `again`), named by its top photo
            let again = args.get("again").and_then(Value::as_bool).unwrap_or(false);
            let listed = exec(b, "stack.list", json!({}))?;
            let tops: Vec<Value> = listed["stacks"]
                .as_array()
                .map(|stacks| stacks.iter().filter(|st| again || st["merged"].as_array().is_none_or(Vec::is_empty)).map(|st| st["top"].clone()).collect())
                .unwrap_or_default();
            if tops.is_empty() {
                return Err(if listed["stacks"].as_array().is_some_and(|s| !s.is_empty()) {
                    "every stack already holds an HDR; pass again: true to merge them once more, or ids".into()
                } else {
                    "the library has no stacks; run auto_stack first, or pass the ids of bracketed photos".into()
                });
            }
            tops
        }
    };
    let mut p = json!({"ids": ids, "stack": true});
    for k in ["align", "deghost", "autoSettings"] {
        if let Some(v) = args.get(k).filter(|v| !v.is_null()) {
            p[k] = v.clone();
        }
    }
    let mut out = exec(b, "merge.hdrBatch", p)?;
    if out["started"].as_bool() == Some(true) {
        let wait = args.get("wait").and_then(Value::as_f64).unwrap_or(120.0).clamp(0.0, 600.0);
        let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(wait);
        let merging = |b: &mut dyn Backend| -> Result<bool, String> {
            let tasks = exec(b, "activity.list", json!({}))?;
            Ok(tasks["tasks"].as_array().is_some_and(|t| t.iter().any(|t| t["kind"] == "merge")))
        };
        // (done when two looks in a row find no merge: between two sets of a batch there may be none for a moment)
        let mut idle = 0;
        while idle < 2 && std::time::Instant::now() < until {
            idle = if merging(b)? { 0 } else { idle + 1 };
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        out["running"] = json!(idle < 2 && merging(b)?);
    }
    out["stacks"] = exec(b, "stack.list", json!({"ids": ids}))?["stacks"].take();
    Ok(out)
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

    /// A backend with two stacks, one of them merged already; it records the commands run.
    struct Stacks(Vec<Value>);

    impl Backend for Stacks {
        fn call(&mut self, _method: &str, params: Value) -> Result<Value, String> {
            let reply = match params["command"].as_str() {
                Some("stack.list") => json!({"stacks": [
                    {"id": 1, "top": 10, "merged": [10], "photos": []},
                    {"id": 2, "top": 21, "merged": [], "photos": []},
                ]}),
                Some("merge.hdrBatch") => json!({"merged": [{"id": 30}], "failed": []}),
                _ => json!({"stacks": 2, "photos": 6, "gap": 1.0, "unstacked": 1}),
            };
            self.0.push(params);
            Ok(reply)
        }
        fn has_ui(&self) -> bool {
            false
        }
        fn describe(&self) -> String {
            "stacks".into()
        }
    }

    #[test]
    fn the_bracket_tools_run_lightrooms_stacking_commands() {
        // no gap: fitted to the shoot's brackets, and the stacks are left collapsed
        let mut b = Stacks(vec![]);
        let r = call(&mut b, "auto_stack", &json!({})).expect("a Classic tool");
        assert!(!r.is_error);
        assert_eq!(b.0, [json!({"command": "stack.auto", "params": {"gap": "brackets", "collapsed": true, "splitBrackets": true}})]);
        let mut b = Stacks(vec![]);
        call(&mut b, "auto_stack", &json!({"gap": 3, "preview": true, "ids": [1, 2], "collapsed": false}));
        assert_eq!(b.0, [json!({"command": "stack.auto", "params": {"gap": 3, "collapsed": false, "splitBrackets": true, "ids": [1, 2], "preview": true}})]);
        // every stack without an HDR yet, each result on its stack, with the options given
        let mut b = Stacks(vec![]);
        let r = call(&mut b, "merge_hdr_stacks", &json!({"deghost": "low"})).expect("a Classic tool");
        assert!(!r.is_error);
        assert_eq!(b.0[1], json!({"command": "merge.hdrBatch", "params": {"ids": [21], "stack": true, "deghost": "low"}}));
        assert_eq!(b.0[2], json!({"command": "stack.list", "params": {"ids": [21]}}));
        // again: the merged one too; ids: those stacks, whatever they hold
        let mut b = Stacks(vec![]);
        call(&mut b, "merge_hdr_stacks", &json!({"again": true}));
        assert_eq!(b.0[1]["params"]["ids"], json!([10, 21]));
        let mut b = Stacks(vec![]);
        call(&mut b, "merge_hdr_stacks", &json!({"ids": [10]}));
        assert_eq!(b.0[0], json!({"command": "merge.hdrBatch", "params": {"ids": [10], "stack": true}}));
        for name in ["auto_stack", "list_stacks", "merge_hdr_stacks"] {
            assert!(tools().iter().any(|t| t["name"] == name), "{name}");
        }
    }
}
