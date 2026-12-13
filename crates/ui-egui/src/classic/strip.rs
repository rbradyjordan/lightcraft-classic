//! The filmstrip's header row, as Lightroom Classic's: the window buttons, the grid, back and forward, the source and
//! its counts on the left; the filter (flags, exported, edited, rating, colour labels, people, kind, stacks, the
//! filter menu and its lock) on the right, with the slack between them. Places are Lightroom's, in points from the
//! window's left and right edges, measured on Brady's capture 49.webp (1 pt = 1.3228 px). Lightroom's own images draw
//! the flags, edited and exported marks and the stars when its icons are on this Mac (`super::lrc`); otherwise the
//! shapes are drawn. Controls LightCraft has no filter for (exported, liked, comments, stacks, the lock) are drawn
//! as Lightroom has them and say so on hover.

use egui::{Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use serde_json::json;

use super::{lrc, rgb};
use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::register;

/// The right margin of the filter group (the lock's right edge 1496.8 in a 1512-pt window).
const RIGHT: f32 = 15.2;
/// The right-hand groups, left to right: (key, width). They sum to 879.2 (617.6 to 1496.8).
const GROUPS: [(&str, f32); 9] =
    [("filter", 96.8), ("exported", 63.5), ("edited", 74.1), ("rating", 127.7), ("labels", 136.1), ("people", 61.2), ("kind", 69.6), ("stacks", 62.7), ("end", 187.5)];
/// The order groups give way in when the window is too narrow for all of them.
const DROP: [&str; 8] = ["kind", "people", "exported", "stacks", "edited", "labels", "rating", "filter"];

fn not_here() -> &'static str {
    crate::i18n::tr("Not available in LightCraft Classic")
}

/// Lightroom's fine divider: a column of dots.
fn dots(p: &egui::Painter, x: f32, top: f32) {
    let px = 1.0 / p.ctx().pixels_per_point();
    let mut y = top + 5.8;
    while y < top + 23.2 {
        p.rect_filled(Rect::from_min_size(pos2(x, y), vec2(px.max(0.75), 0.9)), 0.0, rgb(0x4c4c4c));
        y += 2.0;
    }
}

/// A click target at `r` under `id`, announced as `name`, with `tip` on hover.
fn hit(ui: &mut egui::Ui, id: &str, r: Rect, name: &str) -> egui::Response {
    let resp = ui.interact(r, egui::Id::unique(("classic-strip", id)), Sense::click());
    register(ui, format!("strip:{id}"), r);
    crate::widgets::announce(&resp, name);
    resp.on_hover_text(name)
}

/// A control Lightroom has and LightCraft lacks: hover only.
fn idle(ui: &mut egui::Ui, id: &str, r: Rect, name: &str) -> egui::Response {
    let resp = ui.interact(r, egui::Id::unique(("classic-strip", id)), Sense::hover());
    register(ui, format!("strip:{id}"), r);
    crate::widgets::announce(&resp, name);
    resp.on_hover_text(format!("{name} ({})", not_here()))
}

/// Lightroom's image `name` centred at `c`, or `fallback`.
fn image_or(p: &egui::Painter, name: &str, c: egui::Pos2, fallback: impl FnOnce(&egui::Painter)) {
    if !lrc::paint(p, name, c, 1.0) {
        fallback(p);
    }
}

fn filter_value<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

fn run(app: &mut LightcraftApp, ctx: &egui::Context, params: serde_json::Value) {
    if let Err(e) = app.run("library.filter", params) {
        app.toast(ctx, e);
    }
}

#[allow(clippy::cognitive_complexity)] // Lightroom's filmstrip bar is one strip of controls laid out left to right.
pub(super) fn show(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, r: Rect) {
    let p = ui.painter().clone();
    p.rect_filled(r, 0.0, rgb(0x000000));
    let (x0, top) = (r.left(), r.top());
    let text = rgb(0x959595);
    // (Lightroom's 'All Photographs' is 83.9 pt wide; the app's face at 11.5 pt is the nearest)
    let font = t.font(11.5);
    // the text's baseline sits 20.2 pt down; place galleys by their row
    let row_top = |g: &std::sync::Arc<egui::Galley>| top + 20.2 - g.rows.first().and_then(|row| row.row.glyphs.first().map(|gl| row.pos.y + gl.pos.y)).unwrap_or(g.size().y * 0.8);

    // ---------------------------------------------------------------- the window buttons
    for (n, x, tip, cmd) in [("1", 15.1, "Main window", ""), ("2", 52.2, "Second window (Cmd+F11)", "view.secondWindow")] {
        let b = Rect::from_min_size(pos2(x0 + x, top + 5.8), vec2(27.2, 17.4));
        let resp = hit(ui, &format!("window{n}"), b, crate::i18n::tr(tip));
        let main = n == "1";
        let ink = match (main, resp.hovered()) {
            (true, _) => rgb(0xbebebe),
            (false, true) => rgb(0xa0a0a0),
            (false, false) => rgb(0x6f6f6f),
        };
        p.rect_stroke(b, 0.0, Stroke::new(1.0, ink), StrokeKind::Inside);
        if main {
            // a window: its title bar with the three buttons
            p.rect_filled(Rect::from_min_max(b.min, pos2(b.right(), b.top() + 2.4)), 0.0, ink);
            for k in 0..3 {
                p.rect_filled(Rect::from_min_size(pos2(b.left() + 1.6 + k as f32 * 1.6, b.top() + 0.8), vec2(0.8, 0.8)), 0.0, rgb(0x000000));
            }
        } else {
            // a display on its stand
            p.rect_filled(Rect::from_min_max(pos2(b.center().x - 5.7, top + 24.0), pos2(b.center().x + 5.7, top + 24.8)), 0.0, ink);
        }
        p.text(pos2(b.center().x, b.center().y + if main { 1.0 } else { 0.0 }), Align2::CENTER_CENTER, n, t.semibold(12.0), ink);
        if resp.clicked() && !cmd.is_empty() {
            let _ = app.run(cmd, json!({}));
        }
    }
    dots(&p, x0 + 89.6, top);

    // ---------------------------------------------------------------- grid, back, forward
    {
        let g = Rect::from_min_size(pos2(x0 + 99.8, top + 6.6), vec2(15.1, 15.1));
        let resp = hit(ui, "grid", g.expand(2.0), crate::i18n::tr("Grid (G)"));
        let ink = if resp.hovered() { rgb(0xb0b0b0) } else { rgb(0x565656) };
        for (dx, dy) in [(0.0, 0.0), (9.1, 0.0), (0.0, 9.1), (9.1, 9.1)] {
            p.rect_filled(Rect::from_min_size(g.min + vec2(dx, dy), vec2(6.0, 6.0)), 0.0, ink);
        }
        if resp.clicked() {
            let _ = app.run("view.gridToggle", json!({}));
        }
    }
    for (id, x, dir, tip) in [("back", 127.0, -1.0f32, "Back"), ("forward", 151.2, 1.0, "Forward")] {
        let a = Rect::from_min_size(pos2(x0 + x, top + 7.3), vec2(12.1, 14.4));
        let resp = hit(ui, id, a.expand(2.0), crate::i18n::tr(tip));
        let ink = if resp.hovered() && id == "back" { rgb(0xb0b0b0) } else { rgb(0x585858) };
        // a solid arrow: a head 6.5 long the arrow's height, a shaft 5.5 tall
        let (tip_x, base_x) = if dir < 0.0 { (a.left(), a.left() + 6.5) } else { (a.right(), a.right() - 6.5) };
        p.add(egui::Shape::convex_polygon(vec![pos2(tip_x, a.center().y), pos2(base_x, a.top()), pos2(base_x, a.bottom())], ink, Stroke::NONE));
        let shaft = if dir < 0.0 {
            Rect::from_min_max(pos2(base_x - 0.5, a.center().y - 2.75), pos2(a.right(), a.center().y + 2.75))
        } else {
            Rect::from_min_max(pos2(a.left(), a.center().y - 2.75), pos2(base_x + 0.5, a.center().y + 2.75))
        };
        p.rect_filled(shaft, CornerRadius::same(1), ink);
        if resp.clicked() && id == "back" {
            let _ = app.run("view.back", json!({}));
        }
    }
    dots(&p, x0 + 175.7, top);

    // ---------------------------------------------------------------- the source, its counts and the photo's name
    let source = if app.session.source == lightcraft_engine::LibrarySource::All {
        crate::i18n::tr("All Photographs").to_string()
    } else {
        crate::i18n::source_title(&app.session)
    };
    let g = p.layout_no_wrap(source.clone(), font.clone(), text);
    let sr = Rect::from_min_size(pos2(x0 + 186.0, top + 4.0), vec2(g.size().x, 21.0));
    let src_resp = ui.interact(sr, egui::Id::unique("classic-strip-source"), Sense::click());
    register(ui, "stripSource", sr);
    crate::widgets::announce(&src_resp, crate::i18n::tr("Source"));
    let ink = if src_resp.hovered() { rgb(0xe0e0e0) } else { text };
    let y = row_top(&g);
    p.galley_with_override_text_color(pos2(sr.left(), y), g.clone(), ink);
    let mut x = sr.right() + 21.1;
    let shown = app.session.visible_cloned().len();
    let total = app.session.catalog.len();
    let counts = if shown == total {
        crate::i18n::tr_format!("{shown} photos", shown = shown)
    } else {
        crate::i18n::tr_format!("{shown} of {total} photos", shown = shown, total = total)
    };
    let selected = crate::i18n::tr_format!("{n} selected", n = app.session.selection.ids.len());
    let name = app.session.active().and_then(|id| app.session.catalog.photo(id)).map(|ph| ph.file_name.clone()).unwrap_or_default();

    let line = format!("{counts} /{selected} /");
    let counts_g = p.layout_no_wrap(line, font.clone(), text);
    let name_g = p.layout_no_wrap(name, font.clone(), rgb(0xffffff));
    // the filter groups, right-anchored: drop Lightroom's less used groups when the window is too narrow for them and
    // the counts and the photo's name
    let left_room = x + counts_g.size().x + name_g.size().x + 5.3 + 6.8 + 24.0;
    let mut groups: Vec<(&str, f32)> = GROUPS.to_vec();
    for key in DROP {
        let total_w: f32 = groups.iter().map(|g| g.1).sum();
        if r.right() - RIGHT - total_w >= left_room {
            break;
        }
        groups.retain(|g| g.0 != key);
    }
    let total_w: f32 = groups.iter().map(|g| g.1).sum();
    let filter_left = r.right() - RIGHT - total_w;

    // counts, clipped before the filter if the window is narrow
    let clip = Rect::from_min_max(pos2(x, r.top()), pos2(filter_left - 12.0, r.bottom()));
    let cp = p.with_clip_rect(clip.intersect(p.clip_rect()));
    let y = row_top(&counts_g);
    let w = counts_g.size().x;
    cp.galley(pos2(x, y), counts_g, text);
    x += w;
    let w = name_g.size().x;
    cp.galley(pos2(x, y), name_g, rgb(0xffffff));
    x += w + 5.3;
    // the ▾ after the name opens the same source menu
    let dd = Rect::from_min_size(pos2(x, top + 17.2), vec2(6.8, 3.0));
    let dd_resp = ui.interact(dd.expand2(vec2(3.0, 8.0)), egui::Id::unique("classic-strip-recent"), Sense::click());
    register(ui, "strip:recent", dd.expand2(vec2(3.0, 8.0)));
    if dd.right() < filter_left - 12.0 {
        p.add(egui::Shape::convex_polygon(vec![dd.left_top(), dd.right_top(), pos2(dd.center().x, dd.bottom())], if dd_resp.hovered() { rgb(0xe0e0e0) } else { rgb(0xa4a4a4) }, Stroke::NONE));
    }
    source_menu(app, ui, &src_resp, &dd_resp);

    // ---------------------------------------------------------------- the filter
    let f = app.session.filter.clone();
    let ctx = ui.ctx().clone();
    let mut gx = filter_left;
    for (key, w) in groups {
        match key {
            "filter" => {
                let g = p.layout_no_wrap(crate::i18n::tr("Filter :").to_string(), font.clone(), rgb(0x9e9e9e));
                p.galley(pos2(gx, row_top(&g)), g, rgb(0x9e9e9e));
                for (k, (flag, tip)) in [("pick", "Flagged"), ("unflagged", "Unflagged"), ("reject", "Rejected")].into_iter().enumerate() {
                    let value = if flag == "unflagged" { "none" } else { flag };
                    let on = f.flag.as_ref().map(filter_value).as_deref() == Some(value) || f.flags.iter().any(|fl| filter_value(fl) == value);
                    let c = pos2(gx + 50.7 + 19.3 * k as f32, top + 14.1);
                    let resp = hit(ui, &format!("flag:{flag}"), Rect::from_center_size(c, vec2(17.0, 19.0)), crate::i18n::tr(tip));
                    let state = if on { "on" } else if resp.hovered() { "ro" } else { "st" };
                    image_or(&p, &format!("fs_flag_{flag}_{state}"), c, |p| {
                        let ink = if on { rgb(0xf0f0f0) } else if resp.hovered() { rgb(0xb0b0b0) } else { rgb(0x5a5a5a) };
                        crate::icons::paint(p, Rect::from_center_size(c, vec2(13.0, 13.0)), match flag {
                            "pick" => crate::icons::Icon::FlagPickFilled,
                            "reject" => crate::icons::Icon::FlagReject,
                            _ => crate::icons::Icon::FlagPick,
                        }, ink);
                    });
                    if resp.clicked() {
                        // any of the flags shown, as Lightroom's (the single `flag` folds into the list)
                        let mut flags: Vec<String> = f.flags.iter().map(filter_value).collect();
                        if let Some(one) = f.flag.as_ref().map(filter_value).filter(|v| !flags.contains(v)) {
                            flags.push(one);
                        }
                        if on {
                            flags.retain(|v| v != value);
                        } else {
                            flags.push(value.to_string());
                        }
                        run(app, &ctx, json!({"flag": null, "flags": flags}));
                    }
                }
            }
            "exported" => {
                dots(&p, gx + 11.0, top);
                for (k, (img, tip)) in [("filmstrip_Exported_Unselected", "Exported"), ("filmstrip_notExported_Unselected", "Not exported")].into_iter().enumerate() {
                    let c = pos2(gx + 31.4 + 24.9 * k as f32, top + 13.8);
                    idle(ui, &format!("exported:{k}"), Rect::from_center_size(c, vec2(19.0, 21.0)), crate::i18n::tr(tip));
                    image_or(&p, img, c, |p| {
                        let b = Rect::from_center_size(c, vec2(10.0, 16.0));
                        p.rect_stroke(b, 0.0, Stroke::new(1.6, rgb(0x2c2c2c)), StrokeKind::Inside);
                    });
                }
            }
            "edited" => {
                dots(&p, gx + 15.5, top);
                for (k, (img, value, tip)) in [("fs_edited", true, "Edited"), ("fs_unedited", false, "Unedited")].into_iter().enumerate() {
                    let c = pos2(gx + 36.3 + 28.0 * k as f32, top + 14.1);
                    let on = f.edited == Some(value);
                    let resp = hit(ui, &format!("edited:{value}"), Rect::from_center_size(c, vec2(20.0, 18.0)), crate::i18n::tr(tip));
                    let state = if on { "on" } else if resp.hovered() { "ro" } else { "st" };
                    image_or(&p, &format!("{img}_{state}"), c, |p| {
                        let ink = if on { rgb(0xf0f0f0) } else if resp.hovered() { rgb(0xb0b0b0) } else { rgb(0x5a5a5a) };
                        for (k, knob) in [(-1.0f32, -3.0f32), (0.0, 3.0), (1.0, -1.0)] {
                            let y = c.y + k * 4.5;
                            p.line_segment([pos2(c.x - 8.0, y), pos2(c.x + 8.0, y)], Stroke::new(1.0, ink));
                            p.line_segment([pos2(c.x + knob, y - 2.0), pos2(c.x + knob, y + 2.0)], Stroke::new(1.0, ink));
                        }
                        if !value {
                            p.line_segment([pos2(c.x - 7.0, c.y - 8.0), pos2(c.x + 7.0, c.y + 8.0)], Stroke::new(1.0, ink));
                        }
                    });
                    if resp.clicked() {
                        run(app, &ctx, json!({"edited": if on { serde_json::Value::Null } else { json!(value) }}));
                    }
                }
            }
            "rating" => {
                dots(&p, gx + 9.5, top);
                // ≥
                let (a, b) = (pos2(gx + 21.9, top + 10.4), pos2(gx + 30.2, top + 18.4));
                let ink = rgb(0x585858);
                p.line_segment([a, pos2(b.x, (a.y + b.y) * 0.5 - 1.2)], Stroke::new(1.1, ink));
                p.line_segment([pos2(b.x, (a.y + b.y) * 0.5 - 1.2), pos2(a.x, b.y - 2.4)], Stroke::new(1.1, ink));
                p.line_segment([pos2(a.x, b.y + 1.3), pos2(b.x, b.y + 1.3)], Stroke::new(1.1, ink));
                for n in 1..=5u8 {
                    let c = pos2(gx + 44.2 + 19.1 * f32::from(n - 1), top + 13.4);
                    let on = f.rating >= n;
                    let resp = hit(ui, &format!("rating:{n}"), Rect::from_center_size(c, vec2(17.0, 18.0)), &crate::i18n::tr_format!("{n} stars and up", n = n));
                    let star = if on { "RatingStar" } else if resp.hovered() { "RatingStarOver" } else { "RatingStarBackground" };
                    if !lrc::paint(&p, star, c, 0.9) {
                        let col = if on { rgb(0xf0f0f0) } else if resp.hovered() { rgb(0xb0b0b0) } else { rgb(0x585858) };
                        crate::icons::paint(&p, Rect::from_center_size(c, vec2(15.0, 15.0)), crate::icons::Icon::StarFilled, col);
                    }
                    if resp.clicked() {
                        run(app, &ctx, json!({"rating": if f.rating == n { 0 } else { n }}));
                    }
                }
            }
            "labels" => {
                dots(&p, gx + 10.6, top);
                let swatches = [
                    ("red", rgb(0x3d161a), rgb(0xb8383a)),
                    ("yellow", rgb(0x38380f), rgb(0xb4a53a)),
                    ("green", rgb(0x162e16), rgb(0x4f9a4a)),
                    ("blue", rgb(0x172338), rgb(0x4672c4)),
                    ("purple", rgb(0x231938), rgb(0x7e52b8)),
                    ("other", rgb(0x3f3f3f), rgb(0x8a8a8a)),
                    ("none", rgb(0x252525), rgb(0x6a6a6a)),
                ];
                let mut labels: Vec<String> = f.labels.iter().map(filter_value).collect();
                if let Some(one) = f.label.as_ref().map(filter_value).filter(|v| !labels.contains(v)) {
                    labels.push(one);
                }
                for (k, (name, dim, lit)) in swatches.into_iter().enumerate() {
                    let sw = Rect::from_min_size(pos2(gx + 22.7 + 16.9 * k as f32, top + 8.8), vec2(12.0, 11.4));
                    let tip = match name {
                        "other" => "Custom label",
                        "none" => "No label",
                        n => n,
                    };
                    let on = match name {
                        "none" => f.unlabeled,
                        "other" => false,
                        n => labels.iter().any(|l| l == n),
                    };
                    let resp = if name == "other" {
                        idle(ui, "label:other", sw.expand(2.0), crate::i18n::tr(tip))
                    } else {
                        hit(ui, &format!("label:{name}"), sw.expand(2.0), crate::i18n::tr(tip))
                    };
                    let fill = if on { lit } else if resp.hovered() && name != "other" { dim.lerp_to_gamma(lit, 0.45) } else { dim };
                    p.rect(sw, CornerRadius::ZERO, fill, Stroke::new(1.0, if on { rgb(0xe8e8e8) } else { dim.lerp_to_gamma(rgb(0x5a5a5a), 0.25) }), StrokeKind::Inside);
                    if resp.clicked() && name != "other" {
                        if name == "none" {
                            run(app, &ctx, json!({"unlabeled": !f.unlabeled}));
                        } else {
                            let mut next = labels.clone();
                            if on {
                                next.retain(|l| l != name);
                            } else {
                                next.push(name.to_string());
                            }
                            run(app, &ctx, json!({"label": null, "labels": next}));
                        }
                    }
                }
            }
            "people" => {
                dots(&p, gx + 9.8, top);
                let ink = rgb(0x666666);
                // the heart (liked) and the speech bubble (comments): shared-album features
                let hc = pos2(gx + 29.2, top + 13.3);
                idle(ui, "liked", Rect::from_center_size(hc, vec2(19.0, 16.0)), crate::i18n::tr("Liked"));
                p.circle_filled(hc + vec2(-4.4, -2.6), 4.9, ink);
                p.circle_filled(hc + vec2(4.4, -2.6), 4.9, ink);
                p.add(egui::Shape::convex_polygon(vec![hc + vec2(-9.1, -1.6), hc + vec2(9.1, -1.6), hc + vec2(0.0, 7.4)], ink, Stroke::NONE));
                let cc = pos2(gx + 53.3, top + 13.0);
                idle(ui, "comments", Rect::from_center_size(cc, vec2(16.0, 15.0)), crate::i18n::tr("Comments"));
                p.rect_filled(Rect::from_center_size(cc + vec2(0.0, -1.5), vec2(15.8, 10.0)), CornerRadius::same(3), ink);
                p.add(egui::Shape::convex_polygon(vec![cc + vec2(-4.5, 3.0), cc + vec2(-0.5, 3.0), cc + vec2(-5.0, 7.2)], ink, Stroke::NONE));
            }
            "kind" => {
                dots(&p, gx + 9.5, top);
                let seg = Rect::from_min_max(pos2(gx + 16.7, top + 5.8), pos2(gx + 69.6, top + 24.0));
                let w3 = seg.width() / 3.0;
                for (k, (key, tip)) in [("master", "Master photos"), ("virtual", "Virtual copies"), ("video", "Videos")].into_iter().enumerate() {
                    let b = Rect::from_min_max(pos2(seg.left() + w3 * k as f32, seg.top()), pos2(seg.left() + w3 * (k + 1) as f32, seg.bottom()));
                    let on = match key {
                        "master" => f.virtual_copy == Some(false),
                        "virtual" => f.virtual_copy == Some(true),
                        _ => f.kind == Some(lightcraft_catalog::MediaKind::Video),
                    };
                    let resp = hit(ui, &format!("kind:{key}"), b, crate::i18n::tr(tip));
                    // Lightroom's bevelled grey button: lighter at the top, a dark rim
                    let (hi, lo) = if on { (0xd8, 0xb4) } else if resp.hovered() { (0xb0, 0x8c) } else { (0x9c, 0x78) };
                    let mut mesh = egui::Mesh::default();
                    mesh.colored_vertex(b.left_top(), Color32::from_gray(hi));
                    mesh.colored_vertex(b.right_top(), Color32::from_gray(hi));
                    mesh.colored_vertex(b.right_bottom(), Color32::from_gray(lo));
                    mesh.colored_vertex(b.left_bottom(), Color32::from_gray(lo));
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(0, 2, 3);
                    p.add(egui::Shape::mesh(mesh));
                    p.rect_stroke(b, 0.0, Stroke::new(1.0, rgb(0x2a2a2a)), StrokeKind::Inside);
                    let ink = rgb(0x2a2a2a);
                    let ic = Rect::from_center_size(b.center(), vec2(11.0, 10.0));
                    match key {
                        "master" => {
                            p.rect_stroke(ic, 0.0, Stroke::new(1.0, ink), StrokeKind::Inside);
                            p.rect_filled(ic.shrink2(vec2(2.0, 3.0)), 0.0, ink);
                        }
                        "virtual" => {
                            let k = 3.5;
                            p.add(egui::Shape::closed_line(
                                vec![ic.left_top(), ic.right_top(), ic.right_bottom(), pos2(ic.left() + k, ic.bottom()), pos2(ic.left(), ic.bottom() - k)],
                                Stroke::new(1.0, ink),
                            ));
                            p.line_segment([pos2(ic.left() + k, ic.bottom()), pos2(ic.left() + k, ic.bottom() - k)], Stroke::new(1.0, ink));
                        }
                        _ => {
                            p.rect_stroke(ic, 0.0, Stroke::new(1.0, ink), StrokeKind::Inside);
                            for side in [ic.left() + 1.8, ic.right() - 1.8] {
                                for j in 0..3 {
                                    p.rect_filled(Rect::from_center_size(pos2(side, ic.top() + 2.2 + j as f32 * 2.8), vec2(1.2, 1.2)), 0.0, ink);
                                }
                            }
                            p.rect_filled(Rect::from_min_max(pos2(ic.left() + 3.4, ic.top() + 2.0), pos2(ic.right() - 3.4, ic.bottom() - 2.0)), 0.0, ink);
                        }
                    }
                    if resp.clicked() {
                        let params = match key {
                            "master" => json!({"virtualCopy": if on { serde_json::Value::Null } else { json!(false) }}),
                            "virtual" => json!({"virtualCopy": if on { serde_json::Value::Null } else { json!(true) }}),
                            _ => json!({"kind": if on { serde_json::Value::Null } else { json!("video") }}),
                        };
                        run(app, &ctx, params);
                    }
                }
            }
            "stacks" => {
                dots(&p, gx + 6.8, top);
                for (k, (img, tip)) in [("Stacks_icon", "Stacked"), ("No_Stacks", "Not stacked")].into_iter().enumerate() {
                    let c = pos2(gx + 27.6 + 27.9 * k as f32, top + 14.1);
                    idle(ui, &format!("stacks:{k}"), Rect::from_center_size(c, vec2(16.0, 18.0)), crate::i18n::tr(tip));
                    image_or(&p, img, c, |p| {
                        let ink = rgb(0x7b7b7b);
                        let layers = if k == 0 { 3 } else { 1 };
                        for j in 0..layers {
                            let cy = c.y - 4.0 * (layers - 1) as f32 * 0.5 + 4.0 * j as f32;
                            p.add(egui::Shape::convex_polygon(vec![pos2(c.x - 7.0, cy), pos2(c.x, cy - 3.6), pos2(c.x + 7.0, cy), pos2(c.x, cy + 3.6)], ink, Stroke::NONE));
                        }
                    });
                }
            }
            _ => {
                dots(&p, gx + 12.2, top);
                // the filter menu: Lightroom's bevelled popup
                let filtered = f != Default::default();
                let dd = Rect::from_min_max(pos2(gx + 22.0, top + 6.6), pos2(gx + 167.9, top + 23.2));
                let resp = hit(ui, "filters", dd, crate::i18n::tr("Filter Bar (\\)"));
                let popup = lrc::paint_nine(&p, if resp.hovered() { "header_popup_ro" } else { "header_popup_st" }, dd, [4.0, 3.0, 16.0, 3.0]);
                if !popup {
                    p.rect(dd, CornerRadius::same(2), if resp.hovered() { rgb(0x444444) } else { rgb(0x363636) }, Stroke::new(1.0, rgb(0x5e5e5e)), StrokeKind::Inside);
                    let ax = dd.right() - 9.0;
                    for (dy, up) in [(-3.0, true), (3.0, false)] {
                        let cy = dd.center().y + dy;
                        let h = if up { -1.8 } else { 1.8 };
                        p.add(egui::Shape::convex_polygon(vec![pos2(ax - 2.6, cy - h), pos2(ax + 2.6, cy - h), pos2(ax, cy + h)], rgb(0x9a9a9a), Stroke::NONE));
                    }
                }
                let label = crate::i18n::tr(if filtered { "Custom Filter" } else { "Filters Off" });
                let g = p.layout_no_wrap(label.to_string(), t.font(12.0), rgb(0xa8a8a8));
                p.galley(pos2(dd.left() + 10.0, dd.center().y - g.size().y * 0.5 + 0.5), g, rgb(0xa8a8a8));
                if resp.clicked() {
                    let _ = app.run("view.filterBar", json!({}));
                }
                // the lock that keeps the filter across sources
                let lk = Rect::from_min_max(pos2(gx + 176.2, top + 5.8), pos2(gx + 187.5, top + 22.4));
                idle(ui, "lock", lk, crate::i18n::tr("Lock filters"));
                p.rect(lk, 0.0, rgb(0x1b1b1b), Stroke::new(1.0, rgb(0x5a5a5a)), StrokeKind::Inside);
                p.rect_filled(Rect::from_min_max(pos2(lk.left() + 2.0, lk.center().y + 1.0), pos2(lk.right() - 2.0, lk.bottom() - 2.0)), 0.0, rgb(0x999999));
            }
        }
        gx += w;
    }
}

/// Lightroom's source menu, from the source's name or the ▾ after the photo's name: All Photographs, the Quick
/// Collection, the previous import, then the albums.
fn source_menu(app: &mut LightcraftApp, ui: &mut egui::Ui, by_name: &egui::Response, by_arrow: &egui::Response) {
    use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, Trigger};
    use craft::ui::menu::{Menu, MenuItem};
    let open_id = egui::Id::unique("classic-strip-source-open");
    let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    if by_name.clicked() || by_arrow.clicked() {
        open = !open;
    }
    let anchor = if by_arrow.clicked() { by_arrow } else { by_name };
    let quick = app.session.catalog.quick_collection();
    let albums: Vec<(u64, String)> = app.session.catalog.albums().filter(|a| !a.folder && Some(a.id) != quick).map(|a| (a.id.0, a.name.clone())).take(24).collect();
    let mut go: Option<serde_json::Value> = None;
    Menu::new(crate::i18n::tr("Source").to_owned()).id_salt("classic-strip-source").opened_by(anchor, Trigger::Manual).open(Bind::bound(&mut open)).show(ui, |ui, _| {
        let mut row = |ui: &mut egui::Ui, key: &str, label: &str, to: serde_json::Value| {
            let shown = MenuItem::new(label.to_owned()).id_salt(("classic-strip-source", key)).show(ui);
            crate::widgets::register_response(format!("stripSource:{key}"), shown.response.rect, &shown.response);
            if shown.ran {
                go = Some(to);
            }
        };
        row(ui, "all", crate::i18n::tr("All Photographs"), json!({"kind": "all"}));
        row(ui, "quick", crate::i18n::tr("Quick Collection"), json!({"showQuick": true}));
        row(ui, "previous", crate::i18n::tr("Previous Import"), json!({"kind": "recentlyAdded"}));
        if !albums.is_empty() {
            craft::ui::display::Divider::horizontal().show(ui);
        }
        for (id, name) in &albums {
            row(ui, &format!("album:{id}"), name, json!({"kind": "album", "id": id}));
        }
    });
    ui.data_mut(|d| d.insert_temp(open_id, open));
    if let Some(to) = go {
        let ctx = ui.ctx().clone();
        let r = if to["showQuick"] == true { app.run("album.showQuick", json!({})) } else { app.run("library.source", to) };
        if let Err(e) = r {
            app.toast(&ctx, e);
        }
    }
}
