//! LightCraft Classic: Lightroom Classic's People picker. Select People finds the people of the photo; the Masks
//! panel then shows the mask being made ("New Mask" over "New Select People"), Show Overlay, and a People panel with a
//! round picture of each person beside All People. Pointing at one shows them in the overlay colour on the photo;
//! a click chooses them (more than one can be chosen), and the parts to mask are ticked under the pictures.

use std::sync::{Arc, Mutex};

use egui::{Color32, Rect, Sense, Stroke, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_engine::classic_vision::{PEOPLE_SIDE, PEOPLE_THUMB, PersonFound};
use serde_json::json;

use super::controls::{Fill, Hit};
use crate::LightcraftApp;
use crate::icons::{Icon, paint};
use crate::theme::Tokens;

/// The parts Lightroom offers for a person, in its order: (label, the engine's part, `None` = the whole person).
/// Body Skin and Clothes are not told apart here yet: shown, not offered.
const PARTS: [(&str, Option<&str>, bool); 10] = [
    ("Entire Person", None, true),
    ("Face Skin", Some("face skin"), true),
    ("Body Skin", None, false),
    ("Eyebrows", Some("eyebrows"), true),
    ("Eye Sclera", Some("eye sclera"), true),
    ("Iris and Pupil", Some("iris and pupil"), true),
    ("Lips", Some("lips"), true),
    ("Teeth", Some("teeth"), true),
    ("Hair", Some("hair"), true),
    ("Clothes", None, false),
];

#[derive(Clone)]
struct Pick {
    photo: PhotoId,
    /// each person's picture
    thumbs: Arc<Vec<egui::TextureHandle>>,
    /// each person in the overlay colour over the whole frame
    covers: Arc<Vec<egui::TextureHandle>>,
    chosen: Vec<bool>,
    parts: [bool; 10],
    separate: bool,
    overlay: bool,
    /// `None`: a new mask; else what the selection does to the chosen mask ("add", "subtract", "intersect")
    op: Option<String>,
}

fn key() -> egui::Id {
    egui::Id::unique("classic-people-pick")
}

fn get(ctx: &egui::Context) -> Option<Pick> {
    ctx.data(|d| d.get_temp::<Pick>(key()))
}

fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Pick>(key()));
}

/// Escape closes the picker (or stops waiting for the people), as its Cancel does. The keyboard shortcuts call this
/// before their own Escape (Back) reads it: the runtime hands an Escape no component took to the window as its
/// Cancel, so the picker's own check of the key never sees it. Only while the picker is on screen ([`shown_lately`]):
/// one left behind another module or tool panel lets Escape go on to the shortcuts. Returns whether the picker took it.
pub(crate) fn take_escape(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    let finding = ctx.data(|d| d.get_temp::<Finding>(finding_key())).map(|f| f.photo);
    let picking = get(ctx).map(|p| p.photo);
    let Some(photo) = finding.or(picking) else { return false };
    if app.session.active() != Some(photo) || !shown_lately(ctx) {
        return false;
    }
    use craft::ui::runtime::keys::{Intent, with_window_intents};
    let took = with_window_intents(ctx, false, |w| w.take(Intent::Cancel)) || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    if took {
        // (a search goes on to its end: what it finds is kept for the next Select People on this photo)
        ctx.data_mut(|d| d.remove::<Finding>(finding_key()));
        close(ctx);
    }
    took
}

fn shown_key() -> egui::Id {
    egui::Id::unique("classic-people-shown")
}

/// Note that the picker (or its wait for the people) was drawn in this frame's Masks panel.
fn mark_shown(ctx: &egui::Context) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(shown_key(), frame));
}

/// Whether the picker was drawn in this frame or the one before: the shortcuts ask before the panel draws, and a
/// picker left open behind another module or tool panel is off screen, so Escape is not its to take there.
fn shown_lately(ctx: &egui::Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<u64>(shown_key())).is_some_and(|shown| shown + 1 >= frame)
}

/// What the picker's search for people comes back with.
type Found = Arc<Mutex<Option<Result<Vec<PersonFound>, String>>>>;

/// The picker while Vision finds the people (a second or a few on a large group): the panel says so and stays usable.
#[derive(Clone)]
struct Finding {
    photo: PhotoId,
    op: Option<String>,
    found: Found,
}

fn finding_key() -> egui::Id {
    egui::Id::unique("classic-people-finding")
}

/// Select People: find the people of the active photo (on a thread of its own) and show them. `op`: `None` for a
/// new mask.
pub(super) fn open(app: &mut LightcraftApp, ctx: &egui::Context, op: Option<&str>) {
    let Some(photo) = app.session.active() else { return };
    close(ctx);
    let work = match app.session.vision_people_job(photo) {
        Ok(w) => w,
        Err(e) => {
            app.toast(ctx, e);
            return;
        }
    };
    let found: Found = Arc::new(Mutex::new(None));
    let (to, repaint) = (found.clone(), ctx.clone());
    let started = std::thread::Builder::new().name("lcc-people".into()).spawn(move || {
        let r = work();
        *to.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(r);
        repaint.request_repaint();
    });
    if let Err(e) = started {
        app.toast(ctx, format!("{}: {e}", crate::i18n::tr("Couldn't start finding people")));
        return;
    }
    ctx.data_mut(|d| d.insert_temp(finding_key(), Finding { photo, op: op.map(str::to_string), found }));
}

/// The people are found: show them.
fn ready(ctx: &egui::Context, photo: PhotoId, op: Option<String>, people: &[PersonFound]) {
    let thumbs = people
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let img = egui::ColorImage::from_rgba_unmultiplied([PEOPLE_THUMB, PEOPLE_THUMB], &p.thumb);
            ctx.load_texture(format!("people-thumb-{i}"), img, egui::TextureOptions::LINEAR)
        })
        .collect();
    let covers = people
        .iter()
        .enumerate()
        .map(|(i, p)| {
            // Lightroom's overlay red, half through at full coverage
            let px: Vec<Color32> = p.cover.iter().map(|&a| Color32::from_rgba_unmultiplied(255, 0, 0, (u16::from(a) * 140 / 255) as u8)).collect();
            ctx.load_texture(format!("people-cover-{i}"), egui::ColorImage::new([PEOPLE_SIDE, PEOPLE_SIDE], px), egui::TextureOptions::LINEAR)
        })
        .collect();
    let mut parts = [false; 10];
    parts[0] = true;
    let pick = Pick {
        photo,
        thumbs: Arc::new(thumbs),
        covers: Arc::new(covers),
        chosen: vec![false; people.len()],
        parts,
        separate: false,
        overlay: true,
        op,
    };
    ctx.data_mut(|d| d.insert_temp(key(), pick));
}

/// While the people are being found: the Masks bar, what is happening, and Cancel. Returns whether it was shown.
fn finding(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) -> bool {
    let ctx = ui.ctx().clone();
    let Some(f) = ctx.data(|d| d.get_temp::<Finding>(finding_key())) else { return false };
    if app.session.active() != Some(f.photo) {
        ctx.data_mut(|d| d.remove::<Finding>(finding_key()));
        return false;
    }
    let got = f.found.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    if let Some(r) = got {
        ctx.data_mut(|d| d.remove::<Finding>(finding_key()));
        match r {
            Ok(people) if !people.is_empty() => ready(&ctx, f.photo, f.op, &people),
            Ok(_) => app.toast(&ctx, crate::i18n::tr("No people found in this photo")),
            Err(e) => app.toast(&ctx, e),
        }
        return false;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(50));
    let g = Color32::from_gray;
    let mut cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
    egui::Frame::NONE.inner_margin(egui::Margin { left: 4, right: 4, top: 0, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        ui.painter().rect_filled(bar, 0.0, g(0x38));
        paint(ui.painter(), Rect::from_center_size(pos2(bar.left() + 12.0, bar.center().y), vec2(12.0, 12.0)), Icon::Eye, g(0xc0));
        ui.painter().text(pos2(bar.left() + 24.0, bar.center().y), egui::Align2::LEFT_CENTER, crate::i18n::tr("Masks"), t.font(10.5), g(0xc0));
        let (_, r) = ui.allocate_space(vec2(ui.available_width(), 34.0));
        ui.painter().rect_filled(r, 0.0, g(0x5c));
        let b = Rect::from_min_size(pos2(r.left() + 26.0, r.center().y - 10.0), vec2(20.0, 20.0));
        ui.painter().rect(b, 0.0, Color32::TRANSPARENT, Stroke::new(1.5, g(0xe0)), egui::StrokeKind::Inside);
        paint(ui.painter(), b.shrink(4.0), Icon::FaceBox, g(0xe0));
        let line = italic(ui, crate::i18n::tr("Finding people…"), t, g(0xe4));
        ui.painter().galley(pos2(r.left() + 52.0, r.center().y - line.size().y / 2.0), line, g(0xe4));
        ui.add_space(8.0);
        let (br, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
        let w = (br.width() - 26.0) / 2.0;
        let b = Rect::from_min_size(pos2(br.left() + 8.0, br.top() + 2.0), vec2(w, 22.0));
        let hit = Hit::new("peopleCancel", crate::i18n::tr("Cancel")).fill(Fill::new(g(0x68), g(0x7a), 2.0)).show_at(ui, b);
        ui.painter().rect_stroke(b, 2.0, Stroke::new(1.0, g(0x1a)), egui::StrokeKind::Inside);
        ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, crate::i18n::tr("Cancel"), t.font(11.0), g(0xf0));
        cancel |= hit.clicked();
    });
    if cancel {
        // (the search goes on to its end: what it finds is kept for the next Select People on this photo)
        ctx.data_mut(|d| d.remove::<Finding>(finding_key()));
    }
    true
}

pub(super) fn italic(ui: &egui::Ui, text: &str, t: &Tokens, ink: Color32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.append(text, 0.0, egui::text::TextFormat { font_id: t.font(11.0), color: ink, italics: true, ..Default::default() });
    ui.painter().layout_job(job)
}

/// The picker, in place of the mask list. Returns whether it was shown.
pub(super) fn show(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) -> bool {
    if finding(app, ui, t) {
        mark_shown(ui.ctx());
        return true;
    }
    let ctx = ui.ctx().clone();
    let Some(mut pick) = get(&ctx) else { return false };
    if app.session.active() != Some(pick.photo) {
        close(&ctx);
        return false;
    }
    mark_shown(&ctx);
    let g = Color32::from_gray;
    let n = pick.thumbs.len();
    let mut hover: Option<usize> = None; // n = All People
    let mut reveal = false;
    let mut create = false;
    let mut cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
    egui::Frame::NONE.inner_margin(egui::Margin { left: 4, right: 4, top: 0, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        // the Masks bar
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        ui.painter().rect_filled(bar, 0.0, g(0x38));
        paint(ui.painter(), Rect::from_center_size(pos2(bar.left() + 12.0, bar.center().y), vec2(12.0, 12.0)), Icon::Eye, g(0xc0));
        ui.painter().text(pos2(bar.left() + 24.0, bar.center().y), egui::Align2::LEFT_CENTER, crate::i18n::tr("Masks"), t.font(10.5), g(0xc0));
        // Create New Mask (as it stands while a mask is being made)
        let (_, r) = ui.allocate_space(vec2(ui.available_width(), 40.0));
        let c = pos2(r.left() + 24.0, r.center().y);
        ui.painter().circle(c, 13.0, g(0x3a), Stroke::new(1.0, g(0xa8)));
        ui.painter().line_segment([c - vec2(5.0, 0.0), c + vec2(5.0, 0.0)], Stroke::new(1.5, g(0xe8)));
        ui.painter().line_segment([c - vec2(0.0, 5.0), c + vec2(0.0, 5.0)], Stroke::new(1.5, g(0xe8)));
        ui.painter().text(pos2(r.left() + 52.0, r.center().y), egui::Align2::LEFT_CENTER, crate::i18n::tr("Create New Mask"), t.font(11.0), g(0xdc));
        // the mask being made, and its Select People under it
        if pick.op.is_none() {
            let (_, r) = ui.allocate_space(vec2(ui.available_width(), 42.0));
            ui.painter().rect_filled(r, 0.0, g(0x5c));
            let thumb = Rect::from_min_size(pos2(r.left() + 8.0, r.center().y - 16.0), vec2(32.0, 32.0));
            ui.painter().rect(thumb, 0.0, Color32::BLACK, Stroke::new(1.5, g(0xe8)), egui::StrokeKind::Inside);
            ui.painter().text(pos2(r.left() + 52.0, r.center().y), egui::Align2::LEFT_CENTER, crate::i18n::tr("New Mask"), t.font(11.0), g(0xf0));
        }
        let (_, r) = ui.allocate_space(vec2(ui.available_width(), 28.0));
        ui.painter().rect_filled(r, 0.0, g(0x5c));
        let b = Rect::from_min_size(pos2(r.left() + 26.0, r.center().y - 10.0), vec2(20.0, 20.0));
        ui.painter().rect(b, 0.0, Color32::TRANSPARENT, Stroke::new(1.5, g(0xe0)), egui::StrokeKind::Inside);
        paint(ui.painter(), b.shrink(4.0), Icon::FaceBox, g(0xe0));
        let line = italic(ui, crate::i18n::tr("New Select People"), t, g(0xe4));
        ui.painter().galley(pos2(r.left() + 52.0, r.center().y - line.size().y / 2.0), line, g(0xe4));
        // Show Overlay, its colour, and the dots
        let (_, r) = ui.allocate_space(vec2(ui.available_width(), 30.0));
        let (clicked, cr) = super::classic_check(ui, t, "peopleOverlay", "Show Overlay", pick.overlay, pos2(r.left() + 10.0, r.center().y));
        if clicked {
            pick.overlay = !pick.overlay;
        }
        let sw = Rect::from_min_size(pos2(cr.right() + 10.0, r.center().y - 7.0), vec2(22.0, 14.0));
        ui.painter().rect(sw, 1.0, Color32::from_rgb(0xe6, 0x1e, 0x1e), Stroke::new(1.0, g(0x20)), egui::StrokeKind::Inside);
        for k in -1..=1 {
            ui.painter().circle_filled(pos2(r.right() - 16.0 + k as f32 * 4.5, r.center().y), 1.3, g(0xb8));
        }
        // the People panel
        let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        ui.painter().rect_filled(hr, 0.0, g(0x32));
        ui.painter().line_segment([pos2(hr.left(), hr.top() + 0.5), pos2(hr.right(), hr.top() + 0.5)], Stroke::new(1.0, g(0x00)));
        let c0 = pos2(hr.left() + 13.0, hr.center().y);
        ui.painter().add(egui::Shape::convex_polygon(vec![pos2(c0.x - 4.5, c0.y - 3.0), pos2(c0.x + 4.5, c0.y - 3.0), pos2(c0.x, c0.y + 4.0)], g(0xb4), Stroke::NONE));
        ui.painter().text(pos2(hr.left() + 28.0, hr.center().y), egui::Align2::LEFT_CENTER, crate::i18n::tr("People"), t.font(12.0), g(0xe0));
        ui.add_space(8.0);
        // All People, then each person: four to a row
        let step = ui.available_width() / 4.0;
        let cells = n + 1;
        let all = pick.chosen.iter().all(|c| *c);
        for row in 0..cells.div_ceil(4) {
            let (rr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 84.0), Sense::hover());
            for col in 0..4 {
                let cell = row * 4 + col;
                if cell >= cells {
                    break;
                }
                let area = Rect::from_min_size(pos2(rr.left() + step * col as f32, rr.top()), vec2(step, 84.0));
                let centre = pos2(area.center().x, area.top() + 30.0);
                let (label, on) = if cell == 0 { (crate::i18n::tr("All People").to_string(), all) } else { (format!("{} {cell}", crate::i18n::tr("Person")), pick.chosen[cell - 1]) };
                let hit = Hit::new(&format!("people:{cell}"), label.clone()).selected(on).show_at(ui, area);
                let hot = hit.response.hovered();
                let face = Rect::from_center_size(centre, vec2(52.0, 52.0));
                if cell == 0 {
                    ui.painter().circle_filled(centre, 26.0, g(0x3c));
                    paint(ui.painter(), Rect::from_center_size(centre - vec2(7.0, 0.0), vec2(22.0, 22.0)), Icon::Subject, g(if hot || on { 0xf4 } else { 0xb8 }));
                    paint(ui.painter(), Rect::from_center_size(centre + vec2(8.0, 2.0), vec2(18.0, 18.0)), Icon::Subject, g(if hot || on { 0xd0 } else { 0x98 }));
                } else if let Some(tex) = pick.thumbs.get(cell - 1) {
                    egui::Image::new(tex).corner_radius(26.0).paint_at(ui, face);
                }
                let ring = if on { Stroke::new(2.5, g(0xff)) } else if hot { Stroke::new(2.0, g(0xf0)) } else { Stroke::new(1.5, g(0x9a)) };
                ui.painter().circle_stroke(centre, 26.0, ring);
                ui.painter().text(pos2(centre.x, area.top() + 68.0), egui::Align2::CENTER_CENTER, label, t.font(10.5), g(if hot || on { 0xf4 } else { 0xb4 }));
                if hot {
                    hover = Some(if cell == 0 { n } else { cell - 1 });
                }
                if hit.clicked() {
                    reveal = true;
                    if cell == 0 {
                        pick.chosen.iter_mut().for_each(|c| *c = !all);
                    } else {
                        pick.chosen[cell - 1] = !pick.chosen[cell - 1];
                    }
                }
            }
        }
        // what to mask of whoever is chosen
        let any = pick.chosen.iter().any(|c| *c);
        if any {
            ui.add_space(4.0);
            let (lr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            ui.painter().text(pos2(lr.left() + 10.0, lr.center().y), egui::Align2::LEFT_CENTER, crate::i18n::tr("Mask Options"), t.font(11.0), g(0xd0));
            for (i, (label, _, offered)) in PARTS.iter().enumerate() {
                let (rr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 21.0), Sense::hover());
                if *offered {
                    let (clicked, _) = super::classic_check(ui, t, &format!("peoplePart:{i}"), label, pick.parts[i], pos2(rr.left() + 22.0, rr.center().y));
                    if clicked {
                        pick.parts[i] = !pick.parts[i];
                    }
                } else {
                    // (not told apart here yet: there, as in Lightroom's list, but not to be ticked)
                    let b = Rect::from_center_size(pos2(rr.left() + 28.0, rr.center().y), vec2(11.0, 11.0));
                    ui.painter().rect(b, 1.0, g(0x46), Stroke::new(1.0, g(0x66)), egui::StrokeKind::Inside);
                    ui.painter().text(pos2(rr.left() + 42.0, rr.center().y), egui::Align2::LEFT_CENTER, crate::i18n::tr(label), t.font(11.0), g(0x7c));
                }
            }
            let ticked = pick.parts.iter().filter(|p| **p).count();
            if ticked > 1 && pick.op.is_none() {
                ui.add_space(4.0);
                let (rr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                let label = format!("Create {ticked} separate masks");
                let (clicked, _) = super::classic_check(ui, t, "peopleSeparate", &label, pick.separate, pos2(rr.left() + 10.0, rr.center().y));
                if clicked {
                    pick.separate = !pick.separate;
                }
            }
        }
        // Cancel and Create Mask
        ui.add_space(8.0);
        let (br, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
        // choosing someone grows the list: keep Cancel and Create Mask in reach
        if reveal || ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::unique("classic-people-reveal")).unwrap_or(false)) {
            ui.scroll_to_rect(br.expand(6.0), Some(egui::Align::BOTTOM));
        }
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("classic-people-reveal"), reveal));
        let w = (br.width() - 26.0) / 2.0;
        let ready = any && pick.parts.iter().any(|p| *p);
        for (i, (id, label, enabled)) in [("peopleCancel", "Cancel", true), ("peopleCreate", "Create Mask", ready)].into_iter().enumerate() {
            let b = Rect::from_min_size(pos2(br.left() + 8.0 + (w + 10.0) * i as f32, br.top() + 2.0), vec2(w, 22.0));
            let hit = Hit::new(id, crate::i18n::tr(label)).enabled(enabled).fill(Fill::new(g(0x68), g(0x7a), 2.0)).show_at(ui, b);
            ui.painter().rect_stroke(b, 2.0, Stroke::new(1.0, g(0x1a)), egui::StrokeKind::Inside);
            ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, crate::i18n::tr(label), t.font(11.0), g(if enabled { 0xf0 } else { 0x8c }));
            if enabled && hit.clicked() {
                if i == 0 {
                    cancel = true;
                } else {
                    create = true;
                }
            }
        }
    });
    // on the photo: whoever is pointed at; else, with Show Overlay, whoever is chosen
    if let (Some(img), Some(pane)) = (app.image_rect, app.after_pane) {
        let shown: Vec<usize> = match hover {
            Some(h) if h == n => (0..n).collect(),
            Some(h) => vec![h],
            None if pick.overlay => (0..n).filter(|i| pick.chosen[*i]).collect(),
            None => Vec::new(),
        };
        if !shown.is_empty() {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("classic-people-overlay"))).with_clip_rect(pane);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            for i in shown {
                if let Some(tex) = pick.covers.get(i) {
                    painter.image(tex.id(), img, uv, Color32::WHITE);
                }
            }
        }
    }
    if cancel {
        close(&ctx);
        return true;
    }
    if create {
        close(&ctx);
        make(app, &ctx, &pick);
        return true;
    }
    ctx.data_mut(|d| d.insert_temp(key(), pick));
    true
}

/// Make the masks the picker describes.
fn make(app: &mut LightcraftApp, ctx: &egui::Context, pick: &Pick) {
    let all = pick.chosen.iter().all(|c| *c);
    let people: Vec<usize> = (0..pick.chosen.len()).filter(|i| pick.chosen[*i]).map(|i| i + 1).collect();
    let who = if all {
        "All People".to_string()
    } else if let [one] = people[..] {
        format!("Person {one}")
    } else {
        format!("{} People", people.len())
    };
    let parts: Vec<&(&str, Option<&str>, bool)> = PARTS.iter().enumerate().filter(|(i, p)| pick.parts[*i] && p.2).map(|(_, p)| p).collect();
    // one selection per person and part (everyone at once when all are chosen): its shape and its name
    let pieces = |part: &(&str, Option<&str>, bool)| -> Vec<(serde_json::Value, String)> {
        if all {
            let shape = match part.1 {
                None => json!({"kind": "people"}),
                Some(p) => json!({"kind": "part", "part": p}),
            };
            vec![(shape, format!("All People - {}", part.0))]
        } else {
            people
                .iter()
                .map(|n| {
                    let shape = match part.1 {
                        None => json!({"kind": "person", "person": n}),
                        Some(p) => json!({"kind": "person", "person": n, "part": p}),
                    };
                    (shape, format!("Person {n} - {}", part.0))
                })
                .collect()
        }
    };
    let mut missed: Vec<String> = Vec::new();
    // `started`: the mask the next piece goes into exists
    let mut started = pick.op.is_some();
    for part in &parts {
        if pick.separate && pick.op.is_none() {
            started = false;
        }
        for (mut shape, name) in pieces(part) {
            let Some(o) = shape.as_object_mut() else { continue };
            o.insert("partName".into(), json!(name));
            let done = if started {
                o.insert("op".into(), json!(pick.op.as_deref().unwrap_or("add")));
                app.run("mask.addComponent", shape)
            } else {
                let mask = if pick.separate || parts.len() == 1 { format!("{who} - {}", part.0) } else { who.clone() };
                o.insert("name".into(), json!(mask));
                app.run("mask.add", shape)
            };
            match done {
                Ok(_) => started = true,
                Err(_) => missed.push(name),
            }
        }
    }
    if !missed.is_empty() {
        app.toast(ctx, format!("{}: {}", crate::i18n::tr("Not found in this photo"), missed.join(", ")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn escape() -> egui::RawInput {
        let key = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        egui::RawInput { events: vec![key], ..Default::default() }
    }

    /// Escape closes the picker only while it is on screen: one left waiting behind another module or tool panel
    /// lets the key go on to the shortcuts (Back), and the picker stays for when its panel shows again.
    #[test]
    fn escape_is_the_pickers_only_while_it_is_drawn() {
        let mut app = crate::LightcraftApp::new(lightcraft_engine::Session::new(), crate::Services { png: None, ..Default::default() });
        let id = app.session.catalog.alloc_photo_id();
        let p = lightcraft_catalog::Photo::new(id, lightcraft_catalog::Source::File { path: "/p/a.jpg".into() }, "a.jpg", "JPEG", 8, 8, "2026-01-01");
        app.session.catalog.apply(lightcraft_catalog::Op::AddPhoto { photo: Box::new(p) }).unwrap();
        app.session.selection.ids = vec![id];
        app.session.selection.active = Some(id);
        let ctx = egui::Context::default();
        let waiting = Finding { photo: id, op: None, found: Arc::new(Mutex::new(None)) };
        let _ = ctx.run_ui(Default::default(), |ui| {
            ui.ctx().data_mut(|d| d.insert_temp(finding_key(), waiting.clone()));
        });
        // never drawn (the Masks panel is not showing): the key is not the picker's
        let mut took = true;
        let _ = ctx.run_ui(escape(), |ui| took = take_escape(&app, ui.ctx()));
        assert!(!took);
        assert!(ctx.data(|d| d.get_temp::<Finding>(finding_key())).is_some(), "the picker is kept");
        // drawn in the frame before: Escape closes it
        let _ = ctx.run_ui(Default::default(), |ui| mark_shown(ui.ctx()));
        let _ = ctx.run_ui(escape(), |ui| took = take_escape(&app, ui.ctx()));
        assert!(took);
        assert!(ctx.data(|d| d.get_temp::<Finding>(finding_key())).is_none(), "closed");
        // drawn, then off screen for a frame: no longer the picker's
        let _ = ctx.run_ui(Default::default(), |ui| {
            ui.ctx().data_mut(|d| d.insert_temp(finding_key(), waiting.clone()));
            mark_shown(ui.ctx());
        });
        let _ = ctx.run_ui(Default::default(), |_| {});
        let _ = ctx.run_ui(escape(), |ui| took = take_escape(&app, ui.ctx()));
        assert!(!took);
    }
}
