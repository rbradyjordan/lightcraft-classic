//! Lightroom Classic's window, composed from LightCraft's own panels.
//!
//! ```text
//! ┌ plate ───────────────────────────────────── Library | Develop | … ┐  top bar
//! ├▲──────────────────────────────────────────────────────────────────┤  edge triangle
//! │◀ left group     │ photo / grid                     │ right group ▶│
//! │  Navigator      │                                  │ Histogram    │
//! │  Presets …      │                                  │ tool row     │
//! │                 │                                  │ Basic …      │
//! │  Copy… Paste    │ toolbar                          │ Previous Reset
//! ├ 1 2 ⊞ ◀ ▶ All Photographs  n of m / k selected / file   Filter: … ┤  status strip
//! │ filmstrip                                                         │
//! ├▼──────────────────────────────────────────────────────────────────┤
//! ```
//!
//! The panels inside the groups are upstream's: the histogram, the develop controls by section,
//! the crop / remove / masking tools, Info, Keywords, Versions, History, Presets, the My Photos
//! sidebar, the grid, the loupe and the filmstrip. This file arranges them in Lightroom Classic's
//! order, under its names, with its chrome: panel groups a shade lighter than the window, each
//! panel's content in an inset box, flat headers with the title and a triangle on the outer side.

use egui::{Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use crate::classic::lrc;
use lightcraft_catalog::PhotoId;
use lightcraft_develop::{DevelopSettings, WbMode};
use serde_json::json;

use super::layout::{self, Module};
use crate::LightcraftApp;
use crate::icons::{Icon, paint};
use crate::panels::edit;
use crate::state::{RightPanel, ViewMode};
use crate::theme::Tokens;
use crate::widgets::{icon_button, register};

#[path = "library.rs"]
mod library;
#[path = "plate.rs"]
mod plate;
pub use plate::plate_took_tasks;
#[path = "history.rs"]
mod history;
#[path = "wb_loupe.rs"]
mod wb_loupe;
pub(crate) use library::{filter_bar as library_filter_bar, grid_cell, grid_thumb_frame};

// Measured on Lightroom Classic 15 (macOS, 1× points): a 286-pt left group and 280-pt right
// group with 18-pt edge strips, a 55-pt top bar, 27-pt panel headers, 18-pt slider rows, a 36-pt
// toolbar, a 25-pt status strip and a 98-pt filmstrip.
// (Dec 12 2026, from Brady's full-screen capture on a 14-inch MacBook Pro, 1512 x 982 pt: left group 291, right
// group 301, plate and picker 47 under a 10-pt edge, status strip 30, toolbar 41, filmstrip 105, side edges 15)
const LEFT_W: f32 = 291.0;
const RIGHT_W: f32 = 301.0;
const TOP_H: f32 = 44.0;
const HEADER_H: f32 = 27.0;
const STATUS_H: f32 = 30.0;
const TOOLBAR_H: f32 = 41.0;
const EDGE: f32 = 15.0;
const EDGE_TOP: f32 = 15.0;
const FILM_H: f32 = 105.0;

fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Lightroom Classic's chrome, where it differs from the theme tokens.
struct Chrome {
    /// the window around the groups, the status strip, the top bar
    window: Color32,
    /// a panel group
    group: Color32,
    /// a panel's content box inside the group
    box_fill: Color32,
    box_edge: Color32,
    /// header separators
    rule: Color32,
    toolbar: Color32,
    film: Color32,
}

fn chrome(t: &Tokens) -> Chrome {
    let _ = t;
    // Sampled from a capture of Lightroom Classic on this Mac: the frame, top bar and status
    // strip are black; header strips #323232; an open panel's body #505050 with its groups in
    // boxes a hair lighter; the toolbar #525252; the filmstrip #2e2e2e.
    Chrome {
        window: rgb(0x000000),
        // (Dec 12 2026: Brady asked for Lightroom's own values again, measured on his capture)
        group: rgb(0x2e2e2e),
        box_fill: rgb(0x505050),
        box_edge: rgb(0x000000),
        rule: rgb(0x000000),
        toolbar: rgb(0x525252),
        film: rgb(0x000000),
    }
}

fn hidden(ctx: &egui::Context, what: &str) -> bool {
    ctx.data_mut(|d| d.get_persisted::<bool>(egui::Id::unique(("classic-hidden", what)))).unwrap_or(false)
}

fn set_hidden(ctx: &egui::Context, what: &str, on: bool) {
    ctx.data_mut(|d| d.insert_persisted(egui::Id::unique(("classic-hidden", what)), on));
}

/// Panel keys asked for by a command (which has no egui context): what to fold, and whether to hide (`None` toggles).
static FOLDS: std::sync::Mutex<Vec<(&'static str, Option<bool>)>> = std::sync::Mutex::new(Vec::new());

/// Lightroom's panel keys: `top` (F5), `right` (F8), `sides` (Tab), `all` (Shift+Tab), `toolbar` (T). Done at the
/// next frame.
pub fn fold(what: &'static str, hide: Option<bool>) {
    if let Ok(mut q) = FOLDS.lock() {
        q.push((what, hide));
    }
}

fn apply_folds(app: &mut LightcraftApp, ctx: &egui::Context) {
    let asked: Vec<_> = FOLDS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for (what, hide) in asked {
        let left_off = |app: &LightcraftApp| !app.ui.left_panel || hidden(ctx, "left");
        match what {
            "sides" => {
                let hide = hide.unwrap_or(!(left_off(app) && hidden(ctx, "right")));
                app.ui.left_panel = true;
                set_hidden(ctx, "left", hide);
                set_hidden(ctx, "right", hide);
            }
            "all" => {
                let none = left_off(app) && hidden(ctx, "right") && hidden(ctx, "top") && !app.ui.filmstrip;
                let hide = hide.unwrap_or(!none);
                app.ui.left_panel = true;
                for side in ["left", "right", "top"] {
                    set_hidden(ctx, side, hide);
                }
                app.ui.filmstrip = !hide;
            }
            side => set_hidden(ctx, side, hide.unwrap_or(!hidden(ctx, side))),
        }
    }
}

/// The window's title as Lightroom Classic's ("Global.lrcat - Adobe Photoshop Lightroom Classic - Develop"):
/// "<library> - LightCraft Classic - <module>", without the library while none is open on disk.
pub fn window_title(app: &LightcraftApp) -> String {
    let module = crate::i18n::tr(layout::current(app).label());
    match crate::panels::settings::open_library_name(app).filter(|name| !name.is_empty()) {
        Some(library) => format!("{library} - LightCraft Classic - {module}"),
        None => format!("LightCraft Classic - {module}"),
    }
}

/// Sends the window title when the library or the module changed (G, E, D, the Module Picker or any command).
fn sync_title(app: &LightcraftApp, ctx: &egui::Context) {
    let title = window_title(app);
    let id = egui::Id::unique("classic-window-title");
    if ctx.data(|d| d.get_temp::<String>(id)).as_deref() != Some(title.as_str()) {
        ctx.data_mut(|d| d.insert_temp(id, title.clone()));
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
    }
}

/// The whole window below the system title bar.
pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    sync_title(app, ui.ctx());
    apply_folds(app, ui.ctx());
    super::keys::track_crop(app);
    // (Previous Import is the last import alone, as Lightroom's is)
    lightcraft_engine::LAST_IMPORT_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
    let t = Tokens::get(ui.ctx());
    let c = chrome(&t);
    super::set_compact_sliders(ui.ctx(), true);
    let module = layout::current(app);
    let full = app.ui.fullscreen;
    // top: the plate and the Module Picker, with the triangle that folds them away
    if !full {
        edge(ui, "top", &c);
        if !hidden(ui.ctx(), "top") {
            topbar(app, ui, &t, &c);
        }
    }
    crate::panels::library_problem::banner(app, ui);
    // bottom: the triangle, the filmstrip, the status strip
    if !full {
        edge(ui, "bottom", &c);
        if app.ui.filmstrip {
            // Lightroom's filmstrip: drag its top edge to make the thumbnails larger or smaller
            egui::Panel::bottom("classic_film_v2").default_size(FILM_H).size_range(72.0..=260.0).resizable(true).frame(egui::Frame::NONE.fill(c.film)).show(ui, |ui| {
                // the filmstrip paints its cells in the canvas colour: Lightroom's mid-grey cells, the selected lighter
                // (claim the whole strip: a resizable panel otherwise shrinks to what its content asks for)
                ui.set_min_height(ui.available_height());
                let film_tokens = Tokens { canvas: rgb(0x828282), cell_selected: rgb(0xc6c6c6), text_dim: rgb(0x6c6c6c), ..t };
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL, film_tokens));
                // the strip sits inside the window's side edges, in its own frame, as the panel groups do
                let r = ui.max_rect();
                let strip = Rect::from_min_max(pos2(r.left() + EDGE, r.top() + 1.0), pos2(r.right() - EDGE, r.bottom() - 1.0));
                ui.painter().rect_filled(strip, 0.0, rgb(0x929292));
                let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(strip));
                inner.set_clip_rect(strip.intersect(ui.clip_rect()));
                crate::panels::detail::filmstrip(app, &mut inner, strip);
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL, t));
                region_frame(ui.painter(), strip.expand(1.0));
                // the little arrows at the strip's ends
                for (x, dir) in [(r.left() + EDGE * 0.5, -1.0f32), (r.right() - EDGE * 0.5, 1.0)] {
                    let cy = r.center().y;
                    ui.painter().add(egui::Shape::convex_polygon(vec![pos2(x - dir * 2.5, cy - 4.0), pos2(x - dir * 2.5, cy + 4.0), pos2(x + dir * 2.5, cy)], rgb(0x6e6e6e), Stroke::NONE));
                }
            });
        }
        egui::Panel::bottom("classic_status").exact_size(STATUS_H).frame(egui::Frame::NONE.fill(c.window)).show(ui, |ui| {
            status_strip(app, ui, &t, &c, ui.max_rect());
        });
    }
    // sides
    if !full {
        edge(ui, "left", &c);
        if app.ui.left_panel && !hidden(ui.ctx(), "left") {
            egui::Panel::left("classic_left_v2")
                .default_size(LEFT_W)
                .size_range(220.0..=520.0)
                .frame(egui::Frame::NONE.fill(c.group).inner_margin(egui::Margin { left: 4 + RAIL as i8 + 3, right: 5, top: 4, bottom: 4 }))
                .show(ui, |ui| {
                    crate::widgets::announce_region(ui, egui::accesskit::Role::Navigation, crate::i18n::tr("Left panels"));
                    register(ui, "panel:left_panel", ui.max_rect());
                    let inner = ui.max_rect();
                    let outer = Rect::from_min_max(pos2(inner.left() - 7.0 - RAIL, inner.top() - 4.0), pos2(inner.right() + 5.0, inner.bottom() + 4.0));
                    left_group(app, ui, &t, &c, module);
                    region_frame(ui.painter(), outer);
                    rail(ui, "left", Rect::from_min_max(pos2(outer.left() + 3.0, outer.top() + 3.0), pos2(outer.left() + 3.0 + RAIL, outer.bottom() - 3.0)));
                });
        }
        edge(ui, "right", &c);
        if !hidden(ui.ctx(), "right") {
            egui::Panel::right("classic_right_v2")
                .default_size(RIGHT_W)
                .size_range(260.0..=560.0)
                .frame(egui::Frame::NONE.fill(c.group).inner_margin(egui::Margin { left: 5, right: 4 + RAIL as i8 + 3, top: 4, bottom: 4 }))
                .show(ui, |ui| {
                    crate::widgets::announce_region(ui, egui::accesskit::Role::Complementary, crate::i18n::tr("Right panels"));
                    register(ui, "panel:right_panel", ui.max_rect());
                    let inner = ui.max_rect();
                    let outer = Rect::from_min_max(pos2(inner.left() - 5.0, inner.top() - 4.0), pos2(inner.right() + 7.0 + RAIL, inner.bottom() + 4.0));
                    right_group(app, ui, &t, &c, module);
                    region_frame(ui.painter(), outer);
                    rail(ui, "right", Rect::from_min_max(pos2(outer.right() - 3.0 - RAIL, outer.top() + 3.0), pos2(outer.right() - 3.0, outer.bottom() - 3.0)));
                });
        }
    }
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(c.window).inner_margin(egui::Margin { left: 3, right: 3, top: 0, bottom: 0 })).show(ui, |ui| {
        let r = ui.max_rect();
        centre(app, ui, &t, &c, module);
        if !full {
            region_frame(ui.painter(), r);
        }
    });
    super::set_compact_sliders(ui.ctx(), false);
    set_default_dialog(app, ui.ctx());
}

// ------------------------------------------------------------------------------ fine detail

/// Lightroom's type: light on a one-pixel dark shadow, which is what makes it read as set into the panel.
fn text_shadowed(p: &egui::Painter, pos: egui::Pos2, align: Align2, text: impl ToString, font: egui::FontId, col: Color32) {
    let text = text.to_string();
    p.text(pos + vec2(1.0, 1.0), align, &text, font.clone(), Color32::from_black_alpha(150));
    p.text(pos, align, text, font, col);
}

/// The thin light line Lightroom draws round each region of the window (the panel groups, the photo, the
/// filmstrip), with black inside it.
fn region_frame(p: &egui::Painter, r: Rect) {
    p.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, rgb(0x4a4a4a)), StrokeKind::Inside);
    p.rect_stroke(r.shrink(1.0), CornerRadius::ZERO, Stroke::new(1.0, rgb(0x000000)), StrokeKind::Inside);
}

/// Fine vertical ridges: the texture of a panel group's outer rail.
fn ridges(p: &egui::Painter, r: Rect) {
    p.rect_filled(r, 0.0, rgb(0x262626));
    let ppp = p.ctx().pixels_per_point();
    let px = 1.0 / ppp;
    let mut x = r.left() + px;
    while x < r.right() - px {
        p.rect_filled(Rect::from_min_max(pos2(x, r.top() + 1.0), pos2(x + px, r.bottom() - 1.0)), 0.0, rgb(0x505050));
        p.rect_filled(Rect::from_min_max(pos2(x + px, r.top() + 1.0), pos2(x + 2.0 * px, r.bottom() - 1.0)), 0.0, rgb(0x121212));
        x += 2.0;
    }
    p.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, rgb(0x000000)), StrokeKind::Inside);
}

/// What a group's scrolling part reports to its rail: where it is, how tall its content is, how far it is scrolled.
#[derive(Clone, Copy)]
struct Scrolled {
    view: Rect,
    content: f32,
    offset: f32,
}

/// A group's scrolling part, without egui's own bar: the rail draws Lightroom's.
fn rail_scroll(ui: &egui::Ui, side: &str, salt: &str) -> egui::ScrollArea {
    let area = egui::ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    let goto_id = egui::Id::unique(("classic-rail-goto", side));
    let mut goto = ui.ctx().data_mut(|d| d.remove_temp::<f32>(goto_id));
    // the wheel over the group, taken from the raw input so no value control in it sees it (`super::wheel`)
    if let Some(dy) = super::wheel::take(ui.ctx(), side)
        && let Some(s) = ui.ctx().data(|d| d.get_temp::<Scrolled>(egui::Id::unique(("classic-rail", side))))
    {
        let max = (s.content - s.view.height()).max(0.0);
        goto = Some((goto.unwrap_or(s.offset) - dy).clamp(0.0, max));
    }
    match goto {
        Some(y) => area.vertical_scroll_offset(y),
        None => area,
    }
}

fn note_scroll<R>(ui: &egui::Ui, side: &str, out: &egui::scroll_area::ScrollAreaOutput<R>) {
    let s = Scrolled { view: out.inner_rect, content: out.content_size.y, offset: out.state.clamped_offset().y };
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(("classic-rail", side)), s));
}

/// A panel group's outer rail, as Lightroom's: ridged beside the fixed parts, and beside the scrolling part a black
/// track with the scroll thumb.
fn rail(ui: &mut egui::Ui, side: &str, r: Rect) {
    let p = ui.painter().clone();
    let scrolled = ui.ctx().data(|d| d.get_temp::<Scrolled>(egui::Id::unique(("classic-rail", side))));
    let Some(s) = scrolled.filter(|s| s.view.height() > 8.0) else {
        ridges(&p, r);
        return;
    };
    let (top, bottom) = (s.view.top().max(r.top()), s.view.bottom().min(r.bottom()));
    if top > r.top() + 2.0 {
        ridges(&p, Rect::from_min_max(r.left_top(), pos2(r.right(), top)));
    }
    if bottom < r.bottom() - 2.0 {
        ridges(&p, Rect::from_min_max(pos2(r.left(), bottom), r.right_bottom()));
    }
    let track = Rect::from_min_max(pos2(r.left(), top), pos2(r.right(), bottom));
    p.rect_filled(track, 0.0, rgb(0x000000));
    if s.content > s.view.height() + 1.0 {
        let room = track.height() - 4.0;
        let room = room.max(1.0);
        let len = (room * s.view.height() / s.content).clamp(24.0_f32.min(room), room);
        let max = s.content - s.view.height();
        let y = track.top() + 2.0 + (room - len) * (s.offset / max).clamp(0.0, 1.0);
        let thumb = Rect::from_min_max(pos2(track.center().x - 2.5, y), pos2(track.center().x + 2.5, y + len));
        let resp = ui.interact(track, egui::Id::unique(("classic-rail-drag", side)), Sense::click_and_drag());
        let hot = resp.hovered() || resp.dragged();
        let wide = Rect::from_min_max(pos2(track.center().x - 3.5, thumb.top()), pos2(track.center().x + 3.5, thumb.bottom()));
        if !lrc::paint_nine_within(&p, if hot { "DuskScrollerThumbOverV" } else { "DuskScrollerThumbV" }, wide, [0.0, 4.0, 0.0, 4.0], [0.0, 9.0, 0.0, 9.0]) {
            p.rect(thumb, CornerRadius::same(3), if hot { rgb(0xb4b4b4) } else { rgb(0x8c8c8c) }, Stroke::new(1.0, rgb(0x2a2a2a)), StrokeKind::Outside);
        }
        if (resp.dragged() || resp.clicked())
            && let Some(at) = resp.interact_pointer_pos()
        {
            // (the scrolling part takes it up on its next frame)
            let to = (max * ((at.y - track.top() - 2.0 - len * 0.5) / (room - len).max(1.0))).clamp(0.0, max);
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(("classic-rail-goto", side)), to));
            ui.ctx().request_repaint();
        }
    }
}

const RAIL: f32 = 8.0;

// ------------------------------------------------------------------------------ edges

/// A window edge's show / hide triangle: the strip is the window colour, the triangle points at
/// the group when it shows and away when it is hidden; a click flips it.
fn edge(ui: &mut egui::Ui, side: &str, c: &Chrome) {
    let id = format!("classic_edge_{side}");
    let panel = match side {
        "top" => egui::Panel::top(id).exact_size(EDGE_TOP),
        "bottom" => egui::Panel::bottom(id).exact_size(12.0),
        "left" => egui::Panel::left(id).exact_size(EDGE).resizable(false),
        _ => egui::Panel::right(id).exact_size(EDGE).resizable(false),
    };
    // (no line between the strip and what it folds away: Lightroom's black runs through)
    panel.show_separator_line(false).frame(egui::Frame::NONE.fill(c.window)).show(ui, |ui| {
        let r = ui.max_rect();
        let resp = ui.interact(r, egui::Id::unique(("classic-edge", side)), Sense::click());
        crate::widgets::announce(&resp, crate::i18n::tr_format!("Show or hide the {side} panels", side = side));
        let shown = !hidden(ui.ctx(), side);
        let col = if resp.hovered() { Color32::from_gray(0xe0) } else { Color32::from_gray(0x9a) };
        let cx = r.center();
        let s = if matches!(side, "top" | "bottom") { 4.5 } else { 5.0 };
        let tri: Vec<egui::Pos2> = match (side, shown) {
            ("top", true) | ("bottom", false) => vec![pos2(cx.x - s, cx.y + s * 0.6), pos2(cx.x + s, cx.y + s * 0.6), pos2(cx.x, cx.y - s * 0.6)],
            ("top", false) | ("bottom", true) => vec![pos2(cx.x - s, cx.y - s * 0.6), pos2(cx.x + s, cx.y - s * 0.6), pos2(cx.x, cx.y + s * 0.6)],
            ("left", true) | ("right", false) => vec![pos2(cx.x + s * 0.6, cx.y - s), pos2(cx.x + s * 0.6, cx.y + s), pos2(cx.x - s * 0.6, cx.y)],
            _ => vec![pos2(cx.x - s * 0.6, cx.y - s), pos2(cx.x - s * 0.6, cx.y + s), pos2(cx.x + s * 0.6, cx.y)],
        };
        ui.painter().add(egui::Shape::convex_polygon(tri, col, Stroke::NONE));
        if resp.clicked() {
            let now = hidden(ui.ctx(), side);
            set_hidden(ui.ctx(), side, !now);
        }
    });
}

// ------------------------------------------------------------------------------ top bar

/// The plate ("LightCraft Classic" over the library's name) and the Module Picker.
fn topbar(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome) {
    let left = match (app.integrated_titlebar, app.window_is_fullscreen) {
        (true, false) => 78,
        (true, true) => 16,
        // under the system title bar: the badge 20 pt in, as Lightroom's plate
        (false, _) => 14,
    };
    egui::Panel::top("top_bar")
        .exact_size(TOP_H)
        .show_separator_line(false)
        .frame(egui::Frame::NONE.fill(c.window).inner_margin(egui::Margin { left, right: 16, top: 0, bottom: 0 }))
        .show(ui, |ui| {
            crate::widgets::announce_region(ui, egui::accesskit::Role::Toolbar, crate::i18n::tr("Top bar"));
            let full = ui.max_rect();
            let bar = Rect::from_min_max(pos2(full.left() - left as f32, full.top()), pos2(full.right() + 16.0, full.bottom()));
            if app.integrated_titlebar {
                crate::panels::topbar::window_handle(ui, bar);
            }
            // plate: the badge, the product name small, the library large
            let p = ui.painter();
            let badge = Rect::from_min_size(pos2(full.left() + 6.0, full.center().y - 14.0), vec2(28.0, 28.0));
            // Lightroom's badge: a dark rounded square with a light rim and light letters
            p.rect(badge, CornerRadius::same(5), rgb(0x1f1f1f), Stroke::new(1.5, rgb(0xa8a8a8)), StrokeKind::Inside);
            p.text(badge.center(), Align2::CENTER_CENTER, "LcC", t.semibold(10.5), rgb(0xd0d0d0));
            let x = badge.right() + 11.0;
            let library = crate::panels::settings::open_library_name(app).unwrap_or_else(|| crate::i18n::tr("Library").to_string());
            register(ui, "label:identityPlate", Rect::from_min_max(badge.min, pos2(x + 220.0, full.bottom())));
            // "LightCraft Classic" over the library's name, or the task running over its progress
            plate::plate_lines(app, ui, t, x, full, library);
            // in-window menus where there is no native menu bar
            let mut menus_right = x + 230.0;
            if !app.native_menu {
                let mut row = ui.new_child(
                    egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(menus_right, full.top()), pos2(full.right() - 520.0, full.bottom()))),
                );
                let room = (crate::menubar::bar_width(ui) + 8.0).max(full.width() * 0.3).min(full.right() - 540.0 - menus_right);
                row.horizontal_centered(|ui| crate::menubar::show_in_window(app, ui, room));
                menus_right += room;
            }
            module_picker(app, ui, t, full, menus_right + 20.0);
        });
}

/// Library | Develop | Map | Book | Slideshow | Print | Web, right-aligned, light type, the
/// active module bright, the ones this fork lacks faint.
fn module_picker(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, full: Rect, left: f32) {
    let font = egui::FontId::proportional(19.0);
    let gap = 11.0;
    let names: Vec<String> = Module::ALL.iter().map(|m| crate::i18n::tr(m.label()).to_string()).collect();
    let widths: Vec<f32> = names.iter().map(|n| ui.painter().layout_no_wrap(n.clone(), font.clone(), t.text).size().x).collect();
    let bar_w = ui.painter().layout_no_wrap("|".into(), egui::FontId::proportional(16.0), t.text).size().x;
    let total: f32 = widths.iter().sum::<f32>() + (gap * 2.0 + bar_w) * (Module::ALL.len() as f32 - 1.0);
    let mut x = (full.right() - 8.0 - total).max(left);
    let now = layout::current(app);
    for (i, (m, w)) in Module::ALL.iter().zip(widths).enumerate() {
        if x + w > full.right() {
            break;
        }
        let r = Rect::from_min_max(pos2(x - 4.0, full.top() + 8.0), pos2(x + w + 4.0, full.bottom() - 8.0));
        let resp = ui.interact(r, egui::Id::unique(("module", m.label())), if m.available() { Sense::click() } else { Sense::hover() });
        register(ui, format!("module:{}", m.label()), r);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, m.available(), *m == now, names[i].clone()));
        let color = if *m == now {
            rgb(0xededed)
        } else if !m.available() {
            rgb(0x5a5a5a)
        } else if resp.hovered() {
            rgb(0xdcdcdc)
        } else {
            rgb(0x969696)
        };
        ui.painter().text(pos2(x, full.center().y + 1.0), Align2::LEFT_CENTER, &names[i], font.clone(), color);
        if !m.available() {
            resp.on_hover_text(crate::i18n::tr("Not in LightCraft Classic"));
        } else if resp.clicked() {
            layout::switch(app, *m);
        }
        x += w + gap;
        if i + 1 < Module::ALL.len() {
            ui.painter().text(pos2(x, full.center().y + 1.0), Align2::LEFT_CENTER, "|", egui::FontId::proportional(16.0), rgb(0x5a5a5a));
            x += bar_w + gap;
        }
    }
}

// ------------------------------------------------------------------------------ centre

/// The photo area: the toolbar under it, then the view (the grid draws the Library Filter bar
/// itself). The loupe's own filmstrip stays off: the shell draws the filmstrip for every view.
fn centre(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, module: Module) {
    crate::widgets::announce_region(ui, egui::accesskit::Role::Main, crate::i18n::tr("Photos"));
    if !app.ui.fullscreen && !hidden(ui.ctx(), "toolbar") {
        if module == Module::Develop {
            develop_toolbar(app, ui, t, c);
        } else {
            library::toolbar(app, ui, t, c);
        }
    }
    let bg = if matches!(app.ui.view, ViewMode::Detail | ViewMode::Compare | ViewMode::Survey | ViewMode::Reference) {
        t.canvas
    } else if matches!(app.ui.view, ViewMode::PhotoGrid | ViewMode::SquareGrid) {
        // Lightroom's grid stands on the grey of its cells
        rgb(0x868686)
    } else {
        t.grid_bg
    };
    crate::panels::compare::prepare(app);
    let film = std::mem::replace(&mut app.ui.filmstrip, false);
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| match app.ui.view {
        ViewMode::PhotoGrid | ViewMode::SquareGrid => crate::panels::grid::show(app, ui),
        ViewMode::Detail => crate::panels::detail::show(app, ui),
        ViewMode::Compare => crate::panels::compare::show_compare(app, ui),
        ViewMode::Survey => crate::panels::compare::show_survey(app, ui),
        ViewMode::Reference => crate::panels::compare::show_reference(app, ui),
        ViewMode::People => crate::panels::people::show(app, ui),
        ViewMode::Map => crate::panels::map::show(app, ui),
    });
    app.ui.filmstrip = film;
    // the well is sunk: a soft shadow falls into it from its top and left edges
    if !app.ui.fullscreen {
        let well = ui.max_rect().shrink(2.0);
        let well = Rect::from_min_max(well.min, pos2(well.right(), well.bottom() - if module == Module::Develop { TOOLBAR_H } else { 0.0 }));
        for (i, a) in [70u8, 38, 18, 8].into_iter().enumerate() {
            let d = i as f32;
            let col = Color32::from_black_alpha(a);
            ui.painter().rect_filled(Rect::from_min_size(pos2(well.left(), well.top() + d), vec2(well.width(), 1.0)), 0.0, col);
            ui.painter().rect_filled(Rect::from_min_size(pos2(well.left() + d, well.top()), vec2(1.0, well.height())), 0.0, col);
        }
    }
}

/// Develop's toolbar: Loupe · Before/After (Y, Y|Y) · Soft Proofing, and the view popup.
fn develop_toolbar(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome) {
    egui::Panel::bottom("classic_dev_toolbar")
        .exact_size(TOOLBAR_H)
        .frame(egui::Frame::NONE.fill(c.toolbar).inner_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 0 }))
        .show(ui, |ui| {
            crate::widgets::announce_region(ui, egui::accesskit::Role::Toolbar, crate::i18n::tr("Toolbar"));
            let ba = app.ui.before_after;
            // the black rule between the photo and the toolbar, and the light bevel under it
            let bar = ui.max_rect().expand2(vec2(12.0, 0.0));
            ui.painter().line_segment([pos2(bar.left(), bar.top() + 0.5), pos2(bar.right(), bar.top() + 0.5)], Stroke::new(1.0, rgb(0x000000)));
            ui.painter().line_segment([pos2(bar.left(), bar.top() + 1.5), pos2(bar.right(), bar.top() + 1.5)], Stroke::new(1.0, rgb(0x5e5e5e)));
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let reference = app.ui.view == ViewMode::Reference;
                // Lightroom's view buttons: a bevelled key, light when it is the current view
                let key = |ui: &mut egui::Ui, id: &str, w: f32, on: bool, tip: &str, draw: &dyn Fn(&egui::Painter, Rect, Color32)| -> egui::Response {
                    let (r, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
                    let (top, bottom, ink) = if on {
                        (rgb(0xd4d4d4), rgb(0xb4b4b4), rgb(0x2a2a2a))
                    } else if resp.hovered() {
                        (rgb(0x6c6c6c), rgb(0x5a5a5a), rgb(0xc8c8c8))
                    } else {
                        (rgb(0x626262), rgb(0x505050), rgb(0xa0a0a0))
                    };
                    let face = if on { "toolbar_button_sm_down" } else if resp.hovered() { "toolbar_button_sm_over" } else { "toolbar_button_sm" };
                    let ink = if lrc::present() && !on && resp.hovered() { rgb(0x2a2a2a) } else { ink };
                    if !lrc::paint_nine_within(ui.painter(), face, r, [4.0, 4.0, 4.0, 4.0], [7.0, 9.0, 7.0, 9.0]) {
                        let mut mesh = egui::Mesh::default();
                        mesh.colored_vertex(r.left_top(), top);
                        mesh.colored_vertex(r.right_top(), top);
                        mesh.colored_vertex(r.right_bottom(), bottom);
                        mesh.colored_vertex(r.left_bottom(), bottom);
                        mesh.add_triangle(0, 1, 2);
                        mesh.add_triangle(0, 2, 3);
                        ui.painter().add(egui::Shape::mesh(mesh));
                        ui.painter().rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0, rgb(0x2a2a2a)), StrokeKind::Inside);
                    }
                    draw(ui.painter(), r, ink);
                    register(ui, format!("button:classic-{id}"), r);
                    resp.on_hover_text(crate::i18n::tr(tip))
                };
                // the two halves of a split key, each with its letter
                let halves = |a: &'static str, b: &'static str, font: egui::FontId| {
                    move |p: &egui::Painter, r: Rect, ink: Color32| {
                        let inner = r.shrink2(vec2(4.0, 4.0));
                        p.rect_stroke(inner, CornerRadius::ZERO, Stroke::new(1.0, ink), StrokeKind::Inside);
                        p.line_segment([pos2(inner.center().x, inner.top()), pos2(inner.center().x, inner.bottom())], Stroke::new(1.0, ink));
                        p.text(pos2(inner.left() + inner.width() * 0.25, inner.center().y), Align2::CENTER_CENTER, a, font.clone(), ink);
                        p.text(pos2(inner.left() + inner.width() * 0.75, inner.center().y), Align2::CENTER_CENTER, b, font.clone(), ink);
                    }
                };
                let arrow = |ui: &mut egui::Ui| -> egui::Response {
                    let (r, resp) = ui.allocate_exact_size(vec2(15.0, 24.0), Sense::click());
                    let (cx, cy) = (r.center().x, r.center().y + 1.0);
                    let col = if resp.hovered() { rgb(0xe0e0e0) } else { rgb(0xa0a0a0) };
                    ui.painter().add(egui::Shape::convex_polygon(vec![pos2(cx - 3.5, cy - 2.0), pos2(cx + 3.5, cy - 2.0), pos2(cx, cy + 2.5)], col, Stroke::NONE));
                    resp
                };
                let loupe = key(ui, "loupe", 34.0, !ba.is_layout() && !reference, "Loupe View (D)", &|p, r, ink| {
                    p.rect_stroke(r.shrink2(vec2(7.0, 6.0)), CornerRadius::ZERO, Stroke::new(1.5, ink), StrokeKind::Inside);
                });
                if loupe.clicked() {
                    if ba.is_layout() {
                        let _ = app.run("view.beforeAfter", json!({"mode": "off"}));
                    }
                    let _ = app.run("view.detail", json!({}));
                }
                ui.add_space(8.0);
                if key(ui, "reference", 36.0, reference, "Reference View (Shift+R)", &halves("R", "A", t.font(9.5))).clicked() {
                    let _ = app.run(if reference { "view.detail" } else { "view.reference" }, json!({}));
                }
                let more = arrow(ui);
                egui::Popup::menu(&more).show(|ui| {
                    for (label, cmd) in [("Reference View - Left/Right", "view.reference"), ("Loupe View", "view.detail")] {
                        if ui.button(crate::i18n::tr(label)).clicked() {
                            let _ = app.run(cmd, json!({}));
                            ui.close();
                        }
                    }
                });
                ui.add_space(4.0);
                if key(ui, "beforeAfter", 36.0, ba.is_layout(), "Before / After (Y)", &halves("Y", "Y", t.font(9.5))).clicked() {
                    let _ = app.run("view.beforeAfter", json!({}));
                }
                let more = arrow(ui);
                egui::Popup::menu(&more).show(|ui| {
                    for (label, mode) in [
                        ("Before / After Left/Right", "sideBySide"),
                        ("Before / After Left/Right Split", "split"),
                        ("Before / After Top/Bottom", "topBottom"),
                        ("Before / After Top/Bottom Split", "splitTopBottom"),
                    ] {
                        if ui.button(crate::i18n::tr(label)).clicked() {
                            let _ = app.run("view.beforeAfter", json!({"mode": mode}));
                            ui.close();
                        }
                    }
                });
                // Lightroom's etched divider, then its square check boxes with shadowed labels
                let divider = |ui: &mut egui::Ui| {
                    let (sep, _) = ui.allocate_exact_size(vec2(14.0, 26.0), Sense::hover());
                    let x = sep.center().x;
                    ui.painter().line_segment([pos2(x - 0.5, sep.top()), pos2(x - 0.5, sep.bottom())], Stroke::new(1.0, rgb(0x3a3a3a)));
                    ui.painter().line_segment([pos2(x + 0.5, sep.top()), pos2(x + 0.5, sep.bottom())], Stroke::new(1.0, rgb(0x626262)));
                };
                let check = |ui: &mut egui::Ui, id: &str, label: &str, on: bool| -> bool {
                    let label = crate::i18n::tr(label);
                    let font = t.font(12.5);
                    let w = ui.painter().layout_no_wrap(label.to_string(), font.clone(), Color32::WHITE).size().x;
                    let (r, resp) = ui.allocate_exact_size(vec2(14.0 + 9.0 + w + 6.0, 24.0), Sense::click());
                    let b = Rect::from_min_size(pos2(r.left(), r.center().y - 6.5), vec2(13.0, 13.0));
                    let drawn = lrc::paint(ui.painter(), if on { "DuskDarkCheckboxChecked" } else { "DuskDarkCheckbox" }, b.center() + vec2(1.0, 0.0), 1.0);
                    if !drawn {
                        ui.painter().rect(b, CornerRadius::ZERO, if on { rgb(0xc8c8c8) } else { rgb(0x3e3e3e) }, Stroke::new(1.0, rgb(0x262626)), StrokeKind::Inside);
                        ui.painter().line_segment([pos2(b.left(), b.bottom() + 0.5), pos2(b.right(), b.bottom() + 0.5)], Stroke::new(1.0, rgb(0x686868)));
                    }
                    if on && !drawn {
                        let k = Stroke::new(1.8, rgb(0x1c1c1c));
                        ui.painter().line_segment([pos2(b.left() + 3.0, b.center().y), pos2(b.left() + 5.5, b.bottom() - 3.5)], k);
                        ui.painter().line_segment([pos2(b.left() + 5.5, b.bottom() - 3.5), pos2(b.right() - 3.0, b.top() + 3.0)], k);
                    }
                    text_shadowed(ui.painter(), pos2(b.right() + 9.0, r.center().y), Align2::LEFT_CENTER, label, font, if resp.hovered() { rgb(0xe4e4e4) } else { rgb(0xc8c8c8) });
                    register(ui, format!("check:classic-{id}"), r);
                    crate::widgets::announce(&resp, label);
                    resp.clicked()
                };
                divider(ui);
                if app.ui.tool == "wbPicker" {
                    // the White Balance Selector in the hand: Lightroom's toolbar shows its options instead
                    let ctx = ui.ctx().clone();
                    if check(ui, "wbAutoDismiss", "Auto Dismiss", wb_loupe::auto_dismiss(&ctx)) {
                        wb_loupe::set_auto_dismiss(&ctx, !wb_loupe::auto_dismiss(&ctx));
                    }
                    divider(ui);
                    if check(ui, "wbLoupe", "Show Loupe", wb_loupe::show_loupe(&ctx)) {
                        wb_loupe::set_show_loupe(&ctx, !wb_loupe::show_loupe(&ctx));
                    }
                    divider(ui);
                    let done = ui.add(egui::Button::new(egui::RichText::new(crate::i18n::tr("Done")).font(t.font(12.0))).min_size(vec2(54.0, 20.0)));
                    register(ui, "button:classic-wbDone", done.rect);
                    if done.clicked() {
                        app.ui.tool.clear();
                    }
                } else {
                    if check(ui, "softProof", "Soft Proofing", app.ui.soft_proof) {
                        let _ = app.run("view.softProof", json!({}));
                    }
                    divider(ui);
                    if check(ui, "focusPoints", "Focus Points", app.ui.settings.focus_point) {
                        let _ = app.run("view.focusPoint", json!({}));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (tr, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
                    let col = if resp.hovered() { t.text } else { t.text_dim };
                    if !lrc::paint(ui.painter(), if resp.hovered() { "ToolbarPopupOver" } else { "ToolbarPopup" }, tr.center(), 1.0) {
                        paint(ui.painter(), tr.shrink(4.0), Icon::ChevronDown, col);
                    }
                    egui::Popup::menu(&resp).show(|ui| {
                        for (label, cmd) in [("Soft Proofing", "view.softProof"), ("Focus Points", "view.focusPoint"), ("Info Overlay", "view.infoOverlay")] {
                            if ui.button(crate::i18n::tr(label)).clicked() {
                                let _ = app.run(cmd, json!({}));
                                ui.close();
                            }
                        }
                    });
                });
            });
        });
}

// ------------------------------------------------------------------------------ status strip

/// "1 2 ⊞ ◀ ▶  All Photographs   12 of 2485 photos / 1 selected / IMG_0001.CR3 ▾   Filter: …"
fn status_strip(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, r: Rect) {
    let p = ui.painter();
    p.rect_filled(r, 0.0, c.window);
    let source = crate::i18n::source_title(&app.session);
    let shown = app.session.visible_cloned().len();
    let total = app.session.catalog.len();
    let selected = app.session.selection.ids.len();
    let name = app.session.active().and_then(|id| app.session.catalog.photo(id)).map(|ph| ph.file_name.clone()).unwrap_or_default();
    let counts = if shown == total {
        crate::i18n::tr_format!("{shown} photos", shown = shown)
    } else {
        crate::i18n::tr_format!("{shown} of {total} photos", shown = shown, total = total)
    };
    let text = format!("{counts} / {} / {name}", crate::i18n::tr_format!("{n} selected", n = selected));
    let mut child =
        ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(10.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.spacing_mut().item_spacing.x = 3.0;
    // Lightroom's fine divider between the strip's groups: a column of dots
    fn divider(ui: &mut egui::Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(9.0, 20.0), Sense::hover());
        let mut y = r.top() + 2.0;
        while y < r.bottom() - 1.0 {
            ui.painter().rect_filled(Rect::from_min_size(pos2(r.center().x.round(), y.round()), vec2(1.0, 1.0)), 0.0, rgb(0x5a5a5a));
            y += 2.0;
        }
    }
    // the two window buttons: the open window's number in a light frame
    for (n, tip, cmd) in [("1", "Main window", ""), ("2", "Second window (Cmd+F11)", "view.secondWindow")] {
        let (b, resp) = child.allocate_exact_size(vec2(26.0, 17.0), Sense::click());
        let on = n == "1";
        let edge = if on { rgb(0xe6e6e6) } else if resp.hovered() { rgb(0xc0c0c0) } else { rgb(0x8c8c8c) };
        child.painter().rect(b, CornerRadius::ZERO, rgb(0x000000), Stroke::new(1.0, edge), StrokeKind::Inside);
        // the bar under the number, as Lightroom draws a window
        child.painter().rect_filled(Rect::from_min_max(pos2(b.left(), b.bottom() - 3.0), b.right_bottom()), 0.0, edge);
        child.painter().text(pos2(b.center().x, b.center().y - 1.5), Align2::CENTER_CENTER, n, t.semibold(10.0), edge);
        if resp.on_hover_text(crate::i18n::tr(tip)).clicked() && !cmd.is_empty() {
            let _ = app.run(cmd, json!({}));
        }
        child.add_space(3.0);
    }
    divider(&mut child);
    if icon_button(&mut child, "stripGrid", Icon::GridSquare, vec2(22.0, 20.0), false, true, crate::i18n::tr("Grid (G)")).clicked() {
        let _ = app.run("view.gridToggle", json!({}));
    }
    if icon_button(&mut child, "stripBack", Icon::Back, vec2(20.0, 20.0), false, true, crate::i18n::tr("Back")).clicked() {
        let _ = app.run("view.back", json!({}));
    }
    icon_button(&mut child, "stripForward", Icon::Forward, vec2(20.0, 20.0), false, false, crate::i18n::tr("Forward"));
    divider(&mut child);
    // Lightroom's source menu: the name is a button that lists All Photographs, the Quick Collection and the
    // previous import, then the albums
    {
        use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, Trigger};
        use craft::ui::menu::{Menu, MenuItem};
        let g = child.painter().layout_no_wrap(source.clone(), t.font(11.5), rgb(0x9a9a9a));
        let (sr, resp) = child.allocate_exact_size(vec2(g.size().x + 4.0, 20.0), Sense::click());
        register(&child, "stripSource", sr);
        let ink = if resp.hovered() { rgb(0xe0e0e0) } else { rgb(0x9a9a9a) };
        let g = child.painter().layout_no_wrap(source, t.font(11.5), ink);
        child.painter().galley(pos2(sr.left(), sr.center().y - g.size().y / 2.0), g, ink);
        let open_id = egui::Id::unique("classic-strip-source-open");
        let mut open = child.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        if resp.clicked() {
            open = !open;
        }
        let quick = app.session.catalog.quick_collection();
        let albums: Vec<(u64, String)> =
            app.session.catalog.albums().filter(|a| !a.folder && Some(a.id) != quick).map(|a| (a.id.0, a.name.clone())).take(24).collect();
        let mut go: Option<serde_json::Value> = None;
        Menu::new(crate::i18n::tr("Source").to_owned()).id_salt("classic-strip-source").opened_by(&resp, Trigger::Manual).open(Bind::bound(&mut open)).show(
            &mut child,
            |ui, _| {
                let mut row = |ui: &mut egui::Ui, key: &str, label: &str, enabled: bool, to: serde_json::Value| {
                    let shown = MenuItem::new(label.to_owned()).id_salt(("classic-strip-source", key)).enabled(enabled).show(ui);
                    crate::widgets::register_response(format!("stripSource:{key}"), shown.response.rect, &shown.response);
                    if enabled && shown.ran {
                        go = Some(to);
                    }
                };
                row(ui, "all", crate::i18n::tr("All Photographs"), true, json!({"kind": "all"}));
                row(ui, "quick", crate::i18n::tr("Quick Collection"), true, json!({"showQuick": true}));
                row(ui, "previous", crate::i18n::tr("Previous Import"), true, json!({"kind": "recentlyAdded"}));
                if !albums.is_empty() {
                    craft::ui::display::Divider::horizontal().show(ui);
                }
                for (id, name) in &albums {
                    row(ui, &format!("album:{id}"), name, true, json!({"kind": "album", "id": id}));
                }
            },
        );
        child.data_mut(|d| d.insert_temp(open_id, open));
        if let Some(to) = go {
            let ctx = child.ctx().clone();
            let r = if to["showQuick"] == true { app.run("album.showQuick", json!({})) } else { app.run("library.source", to) };
            if let Err(e) = r {
                app.toast(&ctx, e);
            }
        }
    }
    child.add_space(14.0);
    child.label(egui::RichText::new(text).font(t.font(11.5)).color(rgb(0x9a9a9a)));
    let (dd, _) = child.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
    paint(child.painter(), Rect::from_center_size(dd.center() + vec2(0.0, 2.0), vec2(8.0, 8.0)), Icon::ChevronDown, rgb(0x9a9a9a));
    child.add_space(10.0);
    // the attribute filter, in Lightroom's order: flags, rating, colour labels; each is a switch on the filter
    let f = app.session.filter.clone();
    child.label(egui::RichText::new(crate::i18n::tr("Filter :")).font(t.font(11.5)).color(rgb(0x9a9a9a)));
    child.add_space(4.0);
    for (icon, flag, tip) in [(Icon::FlagPickFilled, "pick", "Flagged"), (Icon::FlagPick, "none", "Unflagged"), (Icon::FlagReject, "reject", "Rejected")] {
        let on = f.flag.is_some_and(|fl| serde_json::to_value(fl).ok().and_then(|v| v.as_str().map(str::to_owned)).as_deref() == Some(flag));
        let (fr, resp) = child.allocate_exact_size(vec2(17.0, 18.0), Sense::click());
        let col = if on { rgb(0xf0f0f0) } else if resp.hovered() { rgb(0xb0b0b0) } else { rgb(0x6a6a6a) };
        let state = if on { "on" } else if resp.hovered() { "ro" } else { "st" };
        let kind = match flag {
            "pick" => "pick",
            "reject" => "reject",
            _ => "unflagged",
        };
        // Lightroom's filmstrip filter flags (the ones made for this dark strip), 19 points tall
        let name = format!("Flag_Filmstrip_{}_{state}", match kind {
            "pick" => "White",
            "reject" => "Black",
            _ => "NULL",
        });
        let scale = lrc::get(child.ctx(), &name).map_or(1.0, |i| 19.0 / i.size.y);
        if !lrc::paint(child.painter(), &name, fr.center() + vec2(1.0, 0.0), scale) {
            paint(child.painter(), Rect::from_center_size(fr.center(), vec2(15.0, 15.0)), icon, col);
        }
        if resp.on_hover_text(crate::i18n::tr(tip)).clicked() {
            let _ = app.run("library.filter", json!({"flag": if on { serde_json::Value::Null } else { json!(flag) }}));
        }
    }
    divider(&mut child);
    child.label(egui::RichText::new("≥").font(t.font(12.0)).color(rgb(0x9a9a9a)));
    for n in 1..=5u8 {
        let on = f.rating >= n;
        let (sr, resp) = child.allocate_exact_size(vec2(17.0, 18.0), Sense::click());
        let col = if on { rgb(0xf0f0f0) } else if resp.hovered() { rgb(0xb0b0b0) } else { rgb(0x767676) };
        let star = if on { "RatingStar" } else if resp.hovered() { "RatingStarOver" } else { "RatingStarBackground" };
        if !lrc::paint(child.painter(), star, sr.center(), 0.9) {
            paint(child.painter(), Rect::from_center_size(sr.center(), vec2(16.0, 16.0)), Icon::StarFilled, col);
        }
        if resp.clicked() {
            let _ = app.run("library.filter", json!({"rating": if f.rating == n { 0 } else { n }}));
        }
    }
    divider(&mut child);
    for (name, col) in [("red", rgb(0xb8383a)), ("yellow", rgb(0xb4a53a)), ("green", rgb(0x4f9a4a)), ("blue", rgb(0x4672c4)), ("purple", rgb(0x7e52b8))] {
        let on = f.label.is_some_and(|l| serde_json::to_value(l).ok().and_then(|v| v.as_str().map(str::to_owned)).as_deref() == Some(name));
        let (sw, resp) = child.allocate_exact_size(vec2(15.0, 18.0), Sense::click());
        let r = Rect::from_center_size(sw.center(), vec2(12.0, 12.0));
        child.painter().rect(
            r,
            CornerRadius::ZERO,
            if on || resp.hovered() { col } else { col.gamma_multiply(0.45) },
            Stroke::new(1.0, if on { rgb(0xf0f0f0) } else { rgb(0x1a1a1a) }),
            StrokeKind::Inside,
        );
        if resp.clicked() {
            let _ = app.run("library.filter", json!({"label": if on { serde_json::Value::Null } else { json!(name) }}));
        }
    }
    divider(&mut child);
    // the filter popup at the right end, Lightroom's bevelled menu button
    child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let filtered = app.session.filter != Default::default();
        let (dd, resp) = ui.allocate_exact_size(vec2(146.0, 19.0), Sense::click());
        let popup = lrc::paint_nine(ui.painter(), if resp.hovered() { "header_popup_ro" } else { "header_popup_st" }, Rect::from_center_size(dd.center(), vec2(dd.width(), 16.0)), [4.0, 3.0, 16.0, 3.0]);
        let mut mesh = egui::Mesh::default();
        let (top, bottom) = if popup { (Color32::TRANSPARENT, Color32::TRANSPARENT) } else if resp.hovered() { (rgb(0x5a5a5a), rgb(0x444444)) } else { (rgb(0x4c4c4c), rgb(0x383838)) };
        mesh.colored_vertex(dd.left_top(), top);
        mesh.colored_vertex(dd.right_top(), top);
        mesh.colored_vertex(dd.right_bottom(), bottom);
        mesh.colored_vertex(dd.left_bottom(), bottom);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(egui::Shape::mesh(mesh));
        if !popup {
            ui.painter().rect_stroke(dd, CornerRadius::same(2), Stroke::new(1.0, rgb(0x6a6a6a)), StrokeKind::Inside);
        }
        ui.painter().text(
            pos2(dd.left() + 9.0, dd.center().y),
            Align2::LEFT_CENTER,
            crate::i18n::tr(if filtered { "Custom Filter" } else { "Filters Off" }),
            t.font(11.0),
            rgb(0xc8c8c8),
        );
        // the popup's up / down arrows
        let ax = dd.right() - 9.0;
        for (dy, up) in [(-3.5, true), (3.5, false)].into_iter().filter(|_| !popup) {
            let cy = dd.center().y + dy;
            let h = if up { -2.0 } else { 2.0 };
            ui.painter().add(egui::Shape::convex_polygon(vec![pos2(ax - 3.0, cy - h), pos2(ax + 3.0, cy - h), pos2(ax, cy + h)], rgb(0xb0b0b0), Stroke::NONE));
        }
        if resp.on_hover_text(crate::i18n::tr("Filter Bar (\\)")).clicked() {
            let _ = app.run("view.filterBar", json!({}));
        }
    });
}

// ------------------------------------------------------------------------------ panel boxes

/// A Lightroom Classic panel header: flat, the title bold with the fold triangle on the group's
/// outer side (left group: left; right group: right). Says whether the panel is open.
/// A panel body that is sliding open or closed under its header: where it starts, how far open it is, and the
/// clip the rail had before.
#[derive(Clone, Copy)]
struct Sliding {
    top: f32,
    open: f32,
    clip: Rect,
    height: egui::Id,
}

fn sliding_id(ui: &egui::Ui) -> egui::Id {
    ui.scope_id().with("classic-section-sliding")
}

/// Ends the slide of the panel body drawn since the last header of this rail: the rail's clip comes back and what
/// follows moves up over the part still hidden.
fn end_sliding(ui: &mut egui::Ui) {
    let id = sliding_id(ui);
    let Some(s) = ui.data_mut(|d| {
        let s = d.get_temp::<Sliding>(id);
        d.remove::<Sliding>(id);
        s
    }) else {
        return;
    };
    ui.set_clip_rect(s.clip);
    let h = (ui.cursor().top() - s.top).max(0.0);
    ui.data_mut(|d| d.insert_temp(s.height, h));
    ui.add_space(-h * (1.0 - s.open));
}

// ------------------------------------------------------------------------------ panel columns, Solo Mode

/// Panels Solo Mode leaves alone: Lightroom keeps the Navigator and the Histogram at the top of their columns.
const SOLO_EXEMPT: [&str; 2] = ["navigator", "histogram"];

fn column_now_id() -> egui::Id {
    egui::Id::unique("classic-column-now")
}

/// The headers drawn from here on belong to column `col` ("left", "right", or "window": the clock's floating window,
/// which takes no part in Solo Mode). The headers seen in the column's last pass become its list.
fn begin_column(ctx: &egui::Context, col: &'static str) {
    ctx.data_mut(|d| {
        let seen = d.remove_temp::<Vec<(String, String)>>(egui::Id::unique(("classic-column-next", col))).unwrap_or_default();
        if !seen.is_empty() {
            d.insert_temp(egui::Id::unique(("classic-column", col)), seen);
        }
        d.insert_temp(column_now_id(), col);
    });
}

fn column_now(ctx: &egui::Context) -> &'static str {
    ctx.data(|d| d.get_temp::<&'static str>(column_now_id())).unwrap_or("left")
}

/// The panels of column `col` as last drawn: `(id, title)`.
fn column_panels(ctx: &egui::Context, col: &str) -> Vec<(String, String)> {
    ctx.data(|d| d.get_temp::<Vec<(String, String)>>(egui::Id::unique(("classic-column", col)))).unwrap_or_default()
}

fn note_panel(ctx: &egui::Context, col: &'static str, id: &str, title: &str) {
    ctx.data_mut(|d| {
        let v = d.get_temp_mut_or_default::<Vec<(String, String)>>(egui::Id::unique(("classic-column-next", col)));
        if !v.iter().any(|(k, _)| k == id) {
            v.push((id.to_string(), title.to_string()));
        }
    });
}

/// Whether Solo Mode is on for a column (kept between launches): opening a panel there closes the others.
fn solo_on(ctx: &egui::Context, col: &str) -> bool {
    col != "window" && hidden(ctx, &format!("solo-{col}"))
}

/// Whether panel `id` is on show (unticked in its header's menu: not drawn at all).
fn shown(ctx: &egui::Context, id: &str) -> bool {
    !hidden(ctx, &format!("panel-off:{id}"))
}

/// Lightroom's disclosure triangle in Solo Mode: drawn in dots.
fn dotted_triangle(p: &egui::Painter, pts: &[egui::Pos2], col: Color32) {
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        let n = ((b - a).length() / 1.7).ceil().max(1.0) as usize;
        for k in 0..n {
            p.circle_filled(a + (b - a) * (k as f32 / n as f32), 0.65, col);
        }
    }
}

/// The menu a header's right-click opens: the column's panels, ticked when on show, then Solo Mode, Expand All and
/// Collapse All.
fn header_menu(app: &mut LightcraftApp, ui: &mut egui::Ui, col: &'static str) {
    let panels = column_panels(ui.ctx(), col);
    for (key, title) in &panels {
        let id = key.strip_prefix("classic.").unwrap_or(key);
        let mut on = shown(ui.ctx(), id);
        let r = ui.checkbox(&mut on, title.as_str());
        register(ui, format!("classicPanelMenu:{id}"), r.rect);
        if r.changed() {
            set_hidden(ui.ctx(), &format!("panel-off:{id}"), !on);
        }
    }
    if col == "window" {
        return;
    }
    ui.separator();
    let mut solo = solo_on(ui.ctx(), col);
    let r = ui.checkbox(&mut solo, crate::i18n::tr("Solo Mode"));
    register(ui, "classicPanelMenu:solo", r.rect);
    if r.changed() {
        set_hidden(ui.ctx(), &format!("solo-{col}"), solo);
        ui.close();
    }
    ui.separator();
    let expand = ui.button(crate::i18n::tr("Expand All"));
    register(ui, "classicPanelMenu:expandAll", expand.rect);
    let collapse = ui.button(crate::i18n::tr("Collapse All"));
    register(ui, "classicPanelMenu:collapseAll", collapse.rect);
    if expand.clicked() {
        app.ui.folded_sections.retain(|k| !panels.iter().any(|(p, _)| p == k));
        ui.close();
    }
    if collapse.clicked() {
        for (k, _) in &panels {
            if !app.ui.section_folded(k) {
                app.ui.folded_sections.push(k.clone());
            }
        }
        ui.close();
    }
}

fn header(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, id: &str, title: &str, left: bool) -> bool {
    end_sliding(ui);
    let key = format!("classic.{id}");
    let title = crate::i18n::tr(title);
    let col = column_now(ui.ctx());
    note_panel(ui.ctx(), col, &key, title);
    // unticked in the header's menu: not on show
    if !shown(ui.ctx(), id) {
        return false;
    }
    let open = !app.ui.section_folded(&key);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::click());
    crate::widgets::announce_disclosure(&resp, true, open, title);
    register(ui, format!("section:{key}"), r);
    let solo = solo_on(ui.ctx(), col);
    let p = ui.painter();
    // the header warms up under the pointer instead of switching
    let warm = ui.ctx().animate_bool_with_time(resp.id.with("warm"), resp.hovered(), 0.12);
    let grey = |a: u8, b: u8| Color32::from_gray((a as f32 + (b as f32 - a as f32) * warm).round() as u8);
    let (top, bottom) = (grey(0x2e, 0x36), grey(0x2e, 0x34));
    let _ = c;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(r.left_top(), top);
    mesh.colored_vertex(r.right_top(), top);
    mesh.colored_vertex(r.right_bottom(), bottom);
    mesh.colored_vertex(r.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(mesh));
    p.line_segment([pos2(r.left(), r.bottom() - 0.5), pos2(r.right(), r.bottom() - 0.5)], Stroke::new(1.0, rgb(0x000000)));
    let s = 4.5;
    let (tri_x, text_x, align) =
        if left { (r.left() + 14.0, r.left() + 30.0, Align2::LEFT_CENTER) } else { (r.right() - 14.0, r.right() - 30.0, Align2::RIGHT_CENTER) };
    let cy = r.center().y;
    let tri = if open {
        vec![pos2(tri_x - s, cy - s * 0.6), pos2(tri_x + s, cy - s * 0.6), pos2(tri_x, cy + s * 0.7)]
    } else if left {
        vec![pos2(tri_x - s * 0.6, cy - s), pos2(tri_x - s * 0.6, cy + s), pos2(tri_x + s * 0.7, cy)]
    } else {
        vec![pos2(tri_x + s * 0.6, cy - s), pos2(tri_x + s * 0.6, cy + s), pos2(tri_x - s * 0.7, cy)]
    };
    let disclosure = if open { "PanelDisclosureOpen" } else if left { "PanelDisclosureClosed" } else { "PanelDisclosureClosedRt" };
    if solo && !SOLO_EXEMPT.contains(&id) {
        // (Solo Mode: Lightroom's triangles are dotted)
        dotted_triangle(p, &tri, rgb(0xb4b4b4));
    } else if !lrc::paint(p, disclosure, pos2(tri_x, cy), 1.0) {
        p.add(egui::Shape::convex_polygon(tri, rgb(0xb4b4b4), Stroke::NONE));
    }
    p.line_segment([pos2(r.left(), r.top() + 0.5), pos2(r.right(), r.top() + 0.5)], Stroke::new(1.0, rgb(0x3c3c3c)));
    text_shadowed(p, pos2(text_x, cy), align, title, t.font(13.5), rgb(0xb8b8b8));
    if !left {
        // the panel's on / off eye, as Lightroom's (decorative here)
        paint(p, Rect::from_center_size(pos2(r.left() + 14.0, cy), vec2(13.0, 13.0)), Icon::Eye, rgb(0xb0b0b0));
    }
    if resp.clicked() {
        app.ui.toggle_folded(&key);
        // ⌥-click, or any click in Solo Mode: the panel opens alone in its column
        let alt = ui.input(|i| i.modifiers.alt);
        if !open && (alt || solo) && col != "window" && !SOLO_EXEMPT.contains(&id) {
            for (k, _) in column_panels(ui.ctx(), col) {
                let exempt = SOLO_EXEMPT.iter().any(|e| k == format!("classic.{e}"));
                if k != key && !exempt && !app.ui.section_folded(&k) {
                    app.ui.folded_sections.push(k);
                }
            }
        }
    }
    resp.context_menu(|ui| header_menu(app, ui, col));
    // the body slides: drawn while it is on its way, clipped to the part that is open
    let linear = ui.ctx().animate_bool_with_time(resp.id.with("slide"), open, 0.18);
    let eased = 1.0 - (1.0 - linear).powi(3);
    if linear > 0.0 && linear < 1.0 {
        let height = resp.id.with("height");
        let full = ui.data_mut(|d| d.get_temp::<f32>(height)).unwrap_or(240.0);
        let clip = ui.clip_rect();
        let top = ui.cursor().top();
        let mut cut = clip;
        cut.max.y = cut.max.y.min(top + full * eased);
        ui.set_clip_rect(cut);
        let sid = sliding_id(ui);
        ui.data_mut(|d| d.insert_temp(sid, Sliding { top, open: eased, clip, height }));
    }
    linear > 0.0
}

/// An open panel's body: Lightroom's lighter field, the group's full width. Upstream widgets
/// drawn inside it get tokens re-keyed to that field, so their wells, fields and buttons sit on
/// it the way Lightroom's do.
fn panel_box(ui: &mut egui::Ui, c: &Chrome, add: impl FnOnce(&mut egui::Ui)) {
    let t = Tokens::get(ui.ctx());
    let body = Tokens {
        chrome: c.box_fill,
        inset: c.box_fill,
        grid_bg: c.box_fill,
        canvas: c.box_fill,
        cell: rgb(0x5a5a5a),
        cell_selected: rgb(0x6e6e6e),
        skeleton: rgb(0x5c5c5c),
        divider: rgb(0x3a3a3a),
        field: rgb(0x404040),
        field_border: rgb(0x303030),
        button: rgb(0x484848),
        button_border: rgb(0x2c2c2c),
        hover: rgb(0x5e5e5e),
        pressed: rgb(0x3c3c3c),
        tool_active: rgb(0x6e6e6e),
        text: rgb(0xe4e4e4),
        text_label: rgb(0xc4c4c4),
        text_dim: rgb(0xa4a4a4),
        text_disabled: rgb(0x7c7c7c),
        icon: rgb(0xc0c0c0),
        track: rgb(0x2f2f2f),
        ..t
    };
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL, body));
    let made = egui::Frame::NONE.fill(c.box_fill).stroke(Stroke::new(1.0, c.box_edge)).inner_margin(egui::Margin { left: 4, right: 4, top: 6, bottom: 8 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    // the body is a raised plate: a light rim under its top edge, a shade above its bottom one
    let b = made.response.rect.shrink(1.0);
    ui.painter().line_segment([pos2(b.left(), b.top() + 0.5), pos2(b.right(), b.top() + 0.5)], Stroke::new(1.0, rgb(0x626262)));
    ui.painter().line_segment([pos2(b.left(), b.bottom() - 0.5), pos2(b.right(), b.bottom() - 0.5)], Stroke::new(1.0, rgb(0x444444)));
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL, t));
}

/// One group inside a panel body (Profile, WB, Tone, Presence): flat on the body, parted from
/// the group above by Lightroom's etched line (a dark hairline over a light one).
fn group_box(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 7.0), Sense::hover());
    let y = line.center().y;
    ui.painter().line_segment([pos2(line.left(), y - 1.5), pos2(line.right(), y - 1.5)], Stroke::new(1.0, rgb(0x343434)));
    ui.painter().line_segment([pos2(line.left(), y + 0.5), pos2(line.right(), y + 0.5)], Stroke::new(1.0, rgb(0x626262)));
    egui::Frame::NONE.inner_margin(egui::Margin { left: 2, right: 2, top: 2, bottom: 4 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

/// Lightroom's group sub-heading inside a panel ("Tone", "Presence"): centred, dim.
fn group_title(ui: &mut egui::Ui, t: &Tokens, title: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    // over the start of the slider tracks, as Lightroom sets it
    let name_w = (r.width() * 0.24).clamp(56.0, 90.0);
    text_shadowed(ui.painter(), pos2(r.left() + 6.0 + name_w + 10.0, r.center().y + 1.0), Align2::LEFT_CENTER, crate::i18n::tr(title), t.font(10.5), rgb(0xc8c8c8));
}

/// A group sub-heading that resets its group, as Lightroom's: a double-click on "Tone" puts Exposure … Blacks back;
/// while ⌥ is held every such heading reads "Reset Tone" and a single click does it.
fn group_title_reset(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, title: &str, controls: &[&str]) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
    register(ui, format!("groupTitle:{title}"), r);
    let alt = ui.input(|i| i.modifiers.alt);
    let name_w = (r.width() * 0.24).clamp(56.0, 90.0);
    let text = if alt { crate::i18n::tr_format!("Reset {title}", title = crate::i18n::tr(title)) } else { crate::i18n::tr(title).to_string() };
    let ink = if alt && resp.hovered() { rgb(0xf0f0f0) } else { rgb(0xc8c8c8) };
    text_shadowed(ui.painter(), pos2(r.left() + 6.0 + name_w + 10.0, r.center().y + 1.0), Align2::LEFT_CENTER, text, t.font(10.5), ink);
    let resp = resp.on_hover_text(crate::i18n::tr_format!("Double-click to reset {title}", title = crate::i18n::tr(title)));
    if resp.double_clicked() || (alt && resp.clicked()) {
        let label = format!("Reset {title}");
        if let Err(e) = app.run("classic.resetControls", json!({"controls": controls, "label": label})) {
            app.toast(ui.ctx(), e);
        }
    }
}

/// What a foot button's ⌥ alternative is, as Lightroom's: Reset → Set Default…, Sync… → Sync (no dialog). `None`:
/// the button stays as it is.
fn alt_of(cmd: &str) -> Option<(&'static str, &'static str)> {
    match cmd {
        "develop.reset" => Some(("Set Default…", "classic:setDefault")),
        "develop.sync" => Some(("Sync", "develop.sync")),
        _ => None,
    }
}

fn set_default_id() -> egui::Id {
    egui::Id::unique("classic-set-default")
}

/// Lightroom's Set Default Develop Settings dialog (⌥ over Reset): the current settings become the default for the
/// photo's camera, or the camera goes back to the built-in defaults.
fn set_default_dialog(app: &mut LightcraftApp, ctx: &egui::Context) {
    if !ctx.data(|d| d.get_temp::<bool>(set_default_id())).unwrap_or(false) {
        return;
    }
    let camera = app.session.active().and_then(|id| app.session.catalog.photo(id)).map(|p| p.meta.camera.trim().to_string()).unwrap_or_default();
    let mut close = false;
    let mut run: Option<&str> = None;
    egui::Window::new(crate::i18n::tr("Set Default Develop Settings"))
        .id(egui::Id::unique("classic-set-default-window"))
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, -60.0))
        .fixed_size(vec2(470.0, 0.0))
        .show(ctx, |ui| {
            let t = Tokens::get(ui.ctx());
            ui.add_space(4.0);
            if camera.is_empty() {
                ui.label(egui::RichText::new(crate::i18n::tr("This photo's camera is not known, so there is no camera to set a default for.")).font(t.font(12.0)));
            } else {
                ui.label(
                    egui::RichText::new(crate::i18n::tr_format!(
                        "Update the default settings for “{camera}” to the current settings? Photos of this camera are reset to them, and new imports from it get them.",
                        camera = camera
                    ))
                    .font(t.font(12.0)),
                );
                ui.add_space(4.0);
                ui.label(egui::RichText::new(crate::i18n::tr("Crop, geometry, masks and spot removal are not part of a default.")).font(t.font(10.5)).color(t.text_dim));
                // Update turns camera-specific defaults on for the whole library (as Lightroom ticks "Override master
                // setting for specific cameras"): say so when that wakes up defaults kept for other cameras
                let d = &app.session.import_defaults;
                let others = d.cameras.iter().filter(|c| !c.camera.eq_ignore_ascii_case(&camera)).count();
                if !d.per_camera {
                    let note = if others > 0 {
                        crate::i18n::tr_format!(
                            "Updating also turns on camera-specific defaults (Settings → Import), so the defaults kept for {n} other cameras apply again.",
                            n = others
                        )
                    } else {
                        crate::i18n::tr("Updating also turns on camera-specific defaults (Settings → Import).").to_string()
                    };
                    ui.add_space(2.0);
                    ui.label(egui::RichText::new(note).font(t.font(10.5)).color(t.text_dim));
                }
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let restore = ui.add_enabled(!camera.is_empty(), egui::Button::new(crate::i18n::tr("Restore Adobe Default Settings")));
                register(ui, "button:classic-setDefault-restore", restore.rect);
                if restore.clicked() {
                    run = Some("restore");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let update = ui.add_enabled(!camera.is_empty(), egui::Button::new(crate::i18n::tr("Update to Current Settings")));
                    register(ui, "button:classic-setDefault-update", update.rect);
                    if update.clicked() {
                        run = Some("update");
                    }
                    let cancel = ui.button(crate::i18n::tr("Cancel"));
                    register(ui, "button:classic-setDefault-cancel", cancel.rect);
                    if cancel.clicked() {
                        close = true;
                    }
                });
            });
        });
    if let Some(action) = run {
        close = true;
        match app.run("classic.cameraDefault", json!({"action": action})) {
            Ok(_) if action == "update" => app.toast(ctx, crate::i18n::tr_format!("New default settings for {camera}", camera = camera)),
            Ok(_) => app.toast(ctx, crate::i18n::tr_format!("{camera} is back to the default settings", camera = camera)),
            Err(e) => app.toast(ctx, e),
        }
    }
    if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        ctx.data_mut(|d| d.remove::<bool>(set_default_id()));
    }
}

/// Two wide buttons at the foot of a group ("Copy… Paste", "Previous Reset"). While ⌥ is held a button with an
/// alternative ([`alt_of`]) shows and does that instead.
fn foot_buttons(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, left: (&str, &str), right: (&str, &str)) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let gap = 8.0;
    let w = (r.width() - gap - 8.0) / 2.0;
    let alt = ui.input(|i| i.modifiers.alt);
    for (i, (label, cmd)) in [left, right].into_iter().enumerate() {
        let b = Rect::from_min_size(pos2(r.left() + 4.0 + i as f32 * (w + gap), r.top() + 6.0), vec2(w, 24.0));
        let resp = ui.interact(b, egui::Id::unique(("classic-foot", cmd)), Sense::click());
        // (the button keeps its own id under ⌥ too, so a click that holds ⌥ lands on it)
        register(ui, format!("button:classic-{cmd}"), b);
        let (label, cmd) = match alt_of(cmd).filter(|_| alt) {
            Some((l, c)) => {
                register(ui, if c == "classic:setDefault" { "button:classic-setDefault".to_string() } else { format!("button:classic-{c}-alt") }, b);
                (l, c)
            }
            None => (label, cmd),
        };
        // Lightroom's push button: a soft top-to-bottom gradient, a light top rim, a dark edge
        let (top, bottom) = if resp.is_pointer_button_down_on() {
            (rgb(0x3a3a3a), rgb(0x444444))
        } else if resp.hovered() {
            (rgb(0x5c5c5c), rgb(0x4c4c4c))
        } else {
            (rgb(0x525252), rgb(0x424242))
        };
        let face = if resp.is_pointer_button_down_on() { "panel_content_button_md" } else if resp.hovered() { "panel_content_button_ro" } else { "panel_content_button_st" };
        if !lrc::paint_nine(ui.painter(), face, b, [4.0, 4.0, 4.0, 4.0]) {
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(b.left_top(), top);
            mesh.colored_vertex(b.right_top(), top);
            mesh.colored_vertex(b.right_bottom(), bottom);
            mesh.colored_vertex(b.left_bottom(), bottom);
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            ui.painter().add(egui::Shape::mesh(mesh));
            ui.painter().line_segment([pos2(b.left() + 1.0, b.top() + 1.5), pos2(b.right() - 1.0, b.top() + 1.5)], Stroke::new(1.0, rgb(0x5e5e5e)));
            ui.painter().rect_stroke(b, CornerRadius::same(2), Stroke::new(1.0, rgb(0x1a1a1a)), StrokeKind::Inside);
        }
        text_shadowed(ui.painter(), b.center(), Align2::CENTER_CENTER, crate::i18n::tr(label), t.font(12.5), rgb(0xc4c4c4));
        let _ = c;
        if resp.clicked() {
            if cmd == "classic:setDefault" {
                ui.ctx().data_mut(|d| d.insert_temp(set_default_id(), true));
            } else if let Err(e) = app.run(cmd, json!({})) {
                app.toast(ui.ctx(), e);
            }
        }
    }
}

// ------------------------------------------------------------------------------ left group

fn left_group(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, module: Module) {
    ui.spacing_mut().item_spacing.y = 0.0;
    begin_column(ui.ctx(), "left");
    let foot = 34.0;
    let avail = ui.available_height() - foot;
    ui.allocate_ui(vec2(ui.available_width(), avail), |ui| {
        ui.set_min_height(avail);
        ui.spacing_mut().item_spacing.y = 0.0;
        let nav_top = ui.cursor().min;
        let nav_open = header(app, ui, t, c, "navigator", "Navigator", true);
        if shown(ui.ctx(), "navigator") {
            navigator_zoom(app, ui, t, Rect::from_min_size(nav_top, vec2(ui.available_width(), HEADER_H)));
        }
        if nav_open {
            navigator(app, ui, t, c);
        }
        end_sliding(ui);
        match module {
            Module::Develop => {
                let id = app.session.active();
                develop_left(app, ui, t, c, id);
                history_window(app, ui, t, c, id);
            }
            _ => {
                // Catalog, Folders, Collections at Lightroom's sizes
                library::left_panels(app, ui, t, c);
            }
        }
    });
    match module {
        Module::Develop => foot_buttons(app, ui, t, c, ("Copy…", "dialog.copySettings"), ("Paste", "develop.paste")),
        _ => foot_buttons(app, ui, t, c, ("Import…", "file.addPhotos"), ("Export…", "dialog.export")),
    }
}

/// Develop's left column under the Navigator, as Lightroom's: Presets, Snapshots, History, Collections, scrolling
/// together on the rail. Presets takes the room the others leave while they are closed, and when
/// one of them is open, about a quarter of the column (its list scrolls inside).
fn develop_left(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, id: Option<PhotoId>) {
    let view_h = ui.available_height();
    let out = rail_scroll(ui, "left", "classic-develop-left").show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let top0 = ui.cursor().top();
        let ctx = ui.ctx().clone();
        if shown(&ctx, "presets") {
            // "Preset : name" and its Amount, in their own box over the Presets panel
            panel_box(ui, c, |ui| crate::panels::presets::classic_amount(app, ui));
        }
        let presets_top = ui.cursor().min;
        let presets_open = header(app, ui, t, c, "presets", "Presets", true);
        if shown(&ctx, "presets") {
            presets_buttons(app, ui, Rect::from_min_size(presets_top, vec2(ui.available_width(), HEADER_H)));
        }
        if presets_open {
            ml_presets(app, ui, t, c);
            let others = ["snapshots", "history", "collections"];
            let closed = others.iter().all(|k| !shown(&ctx, k) || app.ui.section_folded(&format!("classic.{k}")));
            let below = others.iter().filter(|k| shown(&ctx, k)).count() as f32 * HEADER_H;
            let used = ui.cursor().top() - top0;
            let h = if closed { view_h - used - below - 16.0 } else { view_h * 0.28 };
            let h = h.max(120.0);
            panel_box(ui, c, |ui| {
                let list = ui.allocate_ui(vec2(ui.available_width(), h), |ui| {
                    ui.set_min_height(h);
                    crate::panels::presets::show(app, ui);
                });
                // the Presets list scrolls on its own: it keeps its wheel
                super::wheel::nested(ui.ctx(), list.response.rect.intersect(ui.clip_rect()));
            });
        }
        let snap_top = ui.cursor().min;
        let snap_open = header(app, ui, t, c, "snapshots", "Snapshots", true);
        if shown(&ctx, "snapshots") {
            history::snapshots_plus(app, ui, Rect::from_min_size(snap_top, vec2(ui.available_width(), HEADER_H)), "");
        }
        if snap_open && let Some(id) = id {
            library::list_box(ui, c, |ui| history::snapshots_body(app, ui, t, id, ""));
        }
        let hist_top = ui.cursor().min;
        let hist_open = header(app, ui, t, c, "history", "History", true);
        if shown(&ctx, "history") {
            history::history_clear(app, ui, Rect::from_min_size(hist_top, vec2(ui.available_width(), HEADER_H)), "");
        }
        if hist_open && let Some(id) = id {
            library::list_box(ui, c, |ui| history::history_body(app, ui, t, id, ""));
        }
        let coll_top = ui.cursor().min;
        let coll_open = header(app, ui, t, c, "collections", "Collections", true);
        if shown(&ctx, "collections") {
            library::new_collection(app, ui, Rect::from_min_size(coll_top, vec2(ui.available_width(), HEADER_H)));
        }
        if coll_open {
            library::list_box(ui, c, |ui| library::collections(app, ui, t));
        }
        end_sliding(ui);
    });
    note_scroll(ui, "left", &out);
    super::wheel::view(ui.ctx(), "left", out.inner_rect);
}

/// Machine Learning Presets: what the library's own edits suggest for the photo in front (`classic_suggest`), each
/// in a ring whose colours say where it comes from: blue to magenta from photos like this one, teal to blue the
/// owner's usual, amber to pink what they do lately, grey a general starting point. A click applies one; + keeps it
/// as a preset.
fn ml_presets(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome) {
    let Some(id) = app.session.active() else { return };
    let now = ui.input(|i| i.time);
    // worked out on a worker thread (the statistics go over every edited photo of the catalog: about a second on a
    // large one), again when the catalog changes, at most every 1.5 s for the same photo; the last result for this
    // photo shows meanwhile, nothing for another photo
    let key = (id.0, app.session.catalog.revision);
    let start = {
        let st = ML.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        st.done_key != Some(key) && !st.running && (st.last_photo != Some(id.0) || now - st.last_start > 1.5 || now < st.last_start)
    };
    if start && let Some(input) = app.session.classic_suggest_input(id) {
        {
            let mut st = ML.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            st.running = true;
            st.last_start = now;
            st.last_photo = Some(id.0);
        }
        let started = crate::tasks::spawn(
            app,
            "Machine Learning Presets",
            None,
            move || lightcraft_engine::classic_suggest::classic_suggest_run(input),
            move |_app, ctx, v| {
                let mut st = ML.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                st.running = false;
                st.done_key = Some(key);
                st.shown = Some((key.0, v));
                ctx.request_repaint();
            },
        );
        if started.is_err() {
            // (no worker thread: worked out here)
            let v = app.session.classic_suggest(id);
            let mut st = ML.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            st.running = false;
            st.done_key = Some(key);
            st.shown = Some((id.0, v));
        }
    }
    let found = {
        let st = ML.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match &st.shown {
            Some((pid, v)) if *pid == id.0 => v.clone(),
            _ => return,
        }
    };
    let list: Vec<serde_json::Value> = found["suggestions"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        return;
    }
    let mut run: Option<(&str, String)> = None;
    panel_box(ui, c, |ui| {
        let w = ui.available_width();
        // the heading folds the list away (kept between launches), as a preset group's triangle does
        let folded = hidden(ui.ctx(), "ml-presets");
        let (head, head_resp) = ui.allocate_exact_size(vec2(w, 20.0), Sense::click());
        register(ui, "button:ml.fold", head);
        crate::widgets::announce_disclosure(&head_resp, true, !folded, "Machine Learning Presets");
        let ink = if head_resp.hovered() { rgb(0xC8C8C8) } else { rgb(0x8E8E8E) };
        let c0 = pos2(head.left() + 12.0, head.center().y);
        let tri = if folded {
            vec![pos2(c0.x - 2.5, c0.y - 4.0), pos2(c0.x - 2.5, c0.y + 4.0), pos2(c0.x + 3.5, c0.y)]
        } else {
            vec![pos2(c0.x - 4.0, c0.y - 2.5), pos2(c0.x + 4.0, c0.y - 2.5), pos2(c0.x, c0.y + 3.5)]
        };
        ui.painter().add(egui::Shape::convex_polygon(tri, ink, Stroke::NONE));
        ui.painter().text(pos2(head.left() + 22.0, head.center().y), egui::Align2::LEFT_CENTER, "MACHINE LEARNING PRESETS", t.semibold(9.5), ink);
        if head_resp.clicked() {
            set_hidden(ui.ctx(), "ml-presets", !folded);
        }
        for s in list.iter().filter(|_| !folded) {
            let key = s["key"].as_str().unwrap_or_default().to_string();
            let (a, b) = match s["kind"].as_str() {
                Some("similar") => (0x3B82F6, 0xD946EF),
                Some("usual") => (0x14B8A6, 0x3B82F6),
                Some("lately") => (0xF59E0B, 0xEC4899),
                _ => (0x8A8F98, 0x5B606A),
            };
            let (row, resp) = ui.allocate_exact_size(vec2(w, 27.0), Sense::click());
            let ring = row.shrink2(vec2(6.0, 2.0));
            register(ui, &format!("button:ml.{key}"), ring);
            let p = ui.painter();
            // the ring: a strip of colour from left to right, with the row's own fill over all but its edge
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(ring.left_top(), rgb(a));
            mesh.colored_vertex(ring.right_top(), rgb(b));
            mesh.colored_vertex(ring.right_bottom(), rgb(b));
            mesh.colored_vertex(ring.left_bottom(), rgb(a));
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            p.add(egui::Shape::mesh(mesh));
            let inner = ring.shrink(1.5);
            p.rect_filled(inner, CornerRadius::ZERO, if resp.hovered() { rgb(0x4A4A4A) } else { c.box_fill });
            let plus = Rect::from_min_size(pos2(inner.right() - 22.0, inner.top()), vec2(22.0, inner.height()));
            let plus_resp = ui.interact(plus, ui.scope_id().with(("ml-save", &key)), Sense::click());
            register(ui, &format!("button:ml.save.{key}"), plus);
            let name = s["name"].as_str().unwrap_or_default();
            let g = p.layout(name.to_string(), t.font(11.5), rgb(0xE6E6E6), f32::INFINITY);
            p.with_clip_rect(Rect::from_min_max(inner.min, pos2(plus.left() - 2.0, inner.bottom()))).galley(pos2(inner.left() + 7.0, inner.center().y - g.size().y / 2.0), g, rgb(0xE6E6E6));
            p.text(plus.center(), egui::Align2::CENTER_CENTER, "+", t.font(13.0), if plus_resp.hovered() { rgb(0xFFFFFF) } else { rgb(0x9A9A9A) });
            let why = s["why"].as_str().unwrap_or_default();
            if plus_resp.on_hover_text("Keep as a preset in Machine Learning Presets").clicked() {
                run = Some(("classic.suggest.save", key));
            } else if resp.on_hover_text(why).clicked() {
                run = Some(("classic.suggest.apply", key));
            }
        }
        ui.add_space(3.0);
    });
    if let Some((cmd, key)) = run {
        let ctx = ui.ctx().clone();
        let masks_before = crate::panels::presets::masks_now(app);
        match app.run(cmd, serde_json::json!({"key": key})) {
            Ok(v) if cmd == "classic.suggest.save" => app.toast(&ctx, format!("Saved “{}” to Machine Learning Presets", v["name"].as_str().unwrap_or_default())),
            Ok(_) => crate::panels::presets::open_masks_after(app, masks_before),
            Err(e) => app.toast(&ctx, e),
        }
        // (worked out again: a saved preset or an applied one changes what the library suggests)
        ML.lock().unwrap_or_else(std::sync::PoisonError::into_inner).done_key = None;
    }
}

/// The Machine Learning Presets strip's state: what shows, for which photo and catalog revision it was worked out,
/// whether a worker is on it.
struct MlState {
    shown: Option<(u64, serde_json::Value)>,
    done_key: Option<(u64, u64)>,
    running: bool,
    last_start: f64,
    last_photo: Option<u64>,
}

static ML: std::sync::Mutex<MlState> = std::sync::Mutex::new(MlState { shown: None, done_key: None, running: false, last_start: f64::NEG_INFINITY, last_photo: None });

/// The active photo at Navigator size in its well, FIT · FILL · 100% under it.
fn navigator(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, _c: &Chrome) {
    let w = ui.available_width();
    egui::Frame::NONE.inner_margin(egui::Margin { left: 4, right: 4, top: 2, bottom: 6 }).show(ui, |ui| {
        let (r, _) = ui.allocate_exact_size(vec2(w - 8.0, ((w - 8.0) * 0.94).min(300.0)), Sense::hover());
        let p = ui.painter();
        p.rect(r, CornerRadius::ZERO, rgb(0x303030), Stroke::new(1.0, rgb(0x000000)), StrokeKind::Inside);
        register(ui, "classic:navigator", r);
        if let Some(id) = app.session.active() {
            let ppp = ui.ctx().pixels_per_point();
            crate::panels::grid::request_thumb(app, id, (512.0 * ppp.min(2.0) / 2.0) as usize * 2, 6);
            let area = r.shrink(12.0);
            if let Some(tex) = app.renderer.thumb(id) {
                let [tw, th] = tex.size;
                let s = (area.width() / tw as f32).min(area.height() / th as f32);
                let fr = Rect::from_center_size(area.center(), vec2(tw as f32 * s, th as f32 * s));
                p.image(tex.id(), fr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                p.rect_stroke(fr.expand(1.0), 0.0, Stroke::new(1.0, rgb(0xffffff)), StrokeKind::Outside);
            } else {
                p.rect_filled(area, 0.0, t.skeleton);
            }
        }
    });
}

/// Whether the Snapshots and History window is open (kept between sessions).
fn history_open_id() -> egui::Id {
    egui::Id::unique("classic-history-window-open")
}

/// Snapshots and History in a floating window of their own (the clock on the Presets header): the same panels as in
/// the left column, kept apart from it (their own fold state; no part in Solo Mode).
fn history_window(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, id: Option<PhotoId>) {
    let ctx = ui.ctx().clone();
    let mut open = ctx.data_mut(|d| d.get_persisted::<bool>(history_open_id())).unwrap_or(false);
    if !open {
        return;
    }
    let was = open;
    egui::Window::new(crate::i18n::tr("Snapshots and History"))
        .id(egui::Id::unique("classic-history-window"))
        .open(&mut open)
        .collapsible(false)
        .default_size(vec2(300.0, 460.0))
        .default_pos(pos2(360.0, 120.0))
        .frame(egui::Frame::window(ui.style()).fill(rgb(0x3a3a3a)).inner_margin(egui::Margin::same(4)))
        .show(&ctx, |ui| {
            begin_column(ui.ctx(), "window");
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let top = ui.cursor().min;
                let snap = header(app, ui, t, c, "snapshotsWindow", "Snapshots", true);
                if shown(ui.ctx(), "snapshotsWindow") {
                    history::snapshots_plus(app, ui, Rect::from_min_size(top, vec2(ui.available_width(), HEADER_H)), "window");
                }
                if snap && let Some(id) = id {
                    library::list_box(ui, c, |ui| history::snapshots_body(app, ui, t, id, "window"));
                }
                let top = ui.cursor().min;
                let hist = header(app, ui, t, c, "historyWindow", "History", true);
                if shown(ui.ctx(), "historyWindow") {
                    history::history_clear(app, ui, Rect::from_min_size(top, vec2(ui.available_width(), HEADER_H)), "window");
                }
                if hist && let Some(id) = id {
                    library::list_box(ui, c, |ui| history::history_body(app, ui, t, id, "window"));
                }
                end_sliding(ui);
            });
        });
    if open != was {
        ctx.data_mut(|d| d.insert_persisted(history_open_id(), open));
    }
}

/// The − and + on the Presets header: delete the preset applied last (a user preset), and New Preset….
fn presets_buttons(app: &mut LightcraftApp, ui: &mut egui::Ui, hr: Rect) {
    let cy = hr.center().y;
    {
        // the clock: Snapshots and History, in their own window
        let r = Rect::from_center_size(pos2(hr.right() - 16.0 - 2.0 * 24.0, cy), vec2(20.0, 20.0));
        let resp = ui.interact(r, egui::Id::unique("classic-history-button"), Sense::click()).on_hover_text(crate::i18n::tr("Snapshots and History"));
        register(ui, "classic:history-window", r);
        let open = ui.data_mut(|d| d.get_persisted::<bool>(history_open_id())).unwrap_or(false);
        let ink = if resp.hovered() || open { rgb(0xf0f0f0) } else { rgb(0xa8a8a8) };
        let p = ui.painter();
        p.circle_stroke(r.center(), 6.0, Stroke::new(1.4, ink));
        p.line_segment([r.center(), r.center() - vec2(0.0, 3.8)], Stroke::new(1.4, ink));
        p.line_segment([r.center(), r.center() + vec2(2.8, 1.6)], Stroke::new(1.4, ink));
        if resp.clicked() {
            ui.data_mut(|d| d.insert_persisted(history_open_id(), !open));
        }
    }
    for (k, key, tip) in [(0, "presetCreate", "New Preset…"), (1, "presetDelete", "Delete the selected preset")] {
        let r = Rect::from_center_size(pos2(hr.right() - 16.0 - k as f32 * 24.0, cy), vec2(20.0, 20.0));
        let resp = ui.interact(r, egui::Id::unique(("classic-presets-button", key)), Sense::click()).on_hover_text(crate::i18n::tr(tip));
        register(ui, key, r);
        let ink = if resp.hovered() { rgb(0xf0f0f0) } else { rgb(0xa8a8a8) };
        let p = ui.painter();
        p.line_segment([r.center() - vec2(5.5, 0.0), r.center() + vec2(5.5, 0.0)], Stroke::new(1.6, ink));
        if k == 0 {
            p.line_segment([r.center() - vec2(0.0, 5.5), r.center() + vec2(0.0, 5.5)], Stroke::new(1.6, ink));
        }
        if resp.clicked() {
            if k == 0 {
                if app.session.active().is_some() {
                    app.ui.dialog = Some(crate::state::Dialog::create_preset());
                }
            } else if let Some(pid) = crate::panels::presets::marked(ui.ctx(), app)
                && app.session.presets.iter().any(|p| p.id == pid && !p.builtin)
            {
                let _ = app.run("preset.delete", json!({"id": pid}));
            }
        }
    }
}

/// Lightroom's zoom choices on the Navigator's header: FIT · FILL · 100%, the current one bright.
fn navigator_zoom(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, hr: Rect) {
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(pos2(hr.right() - 150.0, hr.top()), pos2(hr.right() - 10.0, hr.bottom())))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 12.0;
    for (label, cmd, on) in [
        ("100%", "view.zoom100", matches!(app.ui.zoom, crate::state::Zoom::Percent(z) if (z - 100.0).abs() < 0.5)),
        ("FILL", "view.zoomFill", app.ui.zoom == crate::state::Zoom::Fill),
        ("FIT", "view.zoomFit", app.ui.zoom == crate::state::Zoom::Fit),
    ] {
        let resp = row.add(
            egui::Label::new(egui::RichText::new(label).font(t.font(9.5)).color(if on { rgb(0xe8e8e8) } else { rgb(0x8a8a8a) }))
                .sense(Sense::click()),
        );
        if resp.clicked() {
            let _ = app.run(cmd, json!({}));
        }
    }
}

// ------------------------------------------------------------------------------ right group

fn right_group(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, module: Module) {
    ui.spacing_mut().item_spacing.y = 0.0;
    begin_column(ui.ctx(), "right");
    let Some(id) = app.session.active() else {
        let r = ui.max_rect();
        if crate::panels::empty_library::shown(&app.session) {
            crate::panels::empty_message(ui, r, "No photos yet", "Import photos to get started");
        } else {
            crate::panels::empty_message(ui, r, "No photo selected", "Select a photo to edit");
        }
        return;
    };
    let foot = 34.0;
    let avail = ui.available_height() - foot;
    ui.allocate_ui(vec2(ui.available_width(), avail), |ui| {
        ui.set_min_height(avail);
        let out = rail_scroll(ui, "right", "classic-right-scroll").show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if header(app, ui, t, c, "histogram", "Histogram", false) {
                panel_box(ui, c, |ui| {
                    edit::histogram(app, ui, id);
                    source_line(app, ui, t, id);
                });
            }
            // Lightroom: a photo whose file is missing, with no smart preview to stand in, can't be developed
            let missing = module == Module::Develop
                && app.session.catalog.photo(id).is_some_and(|p| crate::thumb::offline_original(app, p) == Some(false));
            ui.add_enabled_ui(!missing, |ui| match module {
                Module::Develop => develop_panels(app, ui, t, c, id),
                _ => library_panels(app, ui, t, c, id),
            });
            end_sliding(ui);
            // Lightroom's end mark under the last panel
            let (end, _) = ui.allocate_exact_size(vec2(ui.available_width(), 76.0), Sense::hover());
            lrc::paint(ui.painter(), "SmallFlourish", end.center(), 1.0);
        });
        note_scroll(ui, "right", &out);
        if module == Module::Develop {
            super::wheel::view(ui.ctx(), "right", out.inner_rect);
        }
    });
    match module {
        // (with several photos selected Lightroom's Previous becomes Sync…: the active photo's settings to the rest)
        Module::Develop if app.session.selection.ids.len() > 1 => foot_buttons(app, ui, t, c, ("Sync…", "develop.sync"), ("Reset", "develop.reset")),
        Module::Develop => foot_buttons(app, ui, t, c, ("Previous", "develop.pastePrevious"), ("Reset", "develop.reset")),
        _ => foot_buttons(app, ui, t, c, ("Sync Metadata", "photo.pasteMetadata"), ("Sync Settings", "dialog.pasteSettings")),
    }
}

/// Lightroom's line under the histogram: what the photo is shown and edited from.
fn source_line(app: &LightcraftApp, ui: &mut egui::Ui, t: &Tokens, id: PhotoId) {
    let Some(p) = app.session.catalog.photo(id) else { return };
    let lightcraft_catalog::Source::File { .. } = &p.source else { return };
    let text = match crate::thumb::offline_original(app, p) {
        Some(true) => "Smart Preview",
        Some(false) => "Photo is missing",
        None => {
            let avail = &app.session.media.availability;
            let smart = app.session.media.smart_dir.as_ref().is_some_and(|d| {
                avail.exists(&lightcraft_engine::smart::sharded_file_path(d, p).to_string_lossy()) == Some(true)
                    || avail.exists(&d.join(lightcraft_engine::smart::file_name(p)).to_string_lossy()) == Some(true)
            });
            if smart { "Original + Smart Preview" } else { "Original Photo" }
        }
    };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    crate::widgets::register(ui, "histogramSource", r);
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, crate::i18n::tr(text), t.font(11.0), t.text_dim);
}

/// Library: Quick Develop, Keywording, Keyword List, Metadata.
fn library_panels(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, id: PhotoId) {
    if header(app, ui, t, c, "quickDevelop", "Quick Develop", false) {
        panel_box(ui, c, |ui| {
            let d = app.session.develop_of(id).unwrap_or_default();
            treatment_row(app, ui, &d);
            let n = app.session.selection.ids.len();
            if n > 1 {
                edit::quick_develop(app, ui, n);
            }
        });
    }
    if header(app, ui, t, c, "keywording", "Keywording", false) {
        panel_box(ui, c, |ui| crate::panels::right::body(app, ui, id, RightPanel::Keywords));
    }
    if header(app, ui, t, c, "keywordList", "Keyword List", false) {
        panel_box(ui, c, |ui| crate::panels::keyword_list::show(app, ui));
    }
    if header(app, ui, t, c, "metadata", "Metadata", false) {
        panel_box(ui, c, |ui| crate::panels::right::body(app, ui, id, RightPanel::Info));
    }
}

/// Auto · B&W · HDR on the right, as Lightroom Classic's Treatment row (Reset lives at the foot).
fn treatment_row(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings) {
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE.inner_margin(egui::Margin { left: 8, right: 8, top: 1, bottom: 5 }).show(ui, |ui| {
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 22.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            if pill_button(ui, &t, "hdr", "HDR", d.hdr.enabled).clicked() {
                let _ = app.run("develop.hdr", json!({"enabled": !d.hdr.enabled}));
            }
            let (sep, _) = ui.allocate_exact_size(vec2(5.0, 22.0), Sense::hover());
            ui.painter()
                .line_segment([pos2(sep.center().x, sep.top() + 4.0), pos2(sep.center().x, sep.bottom() - 4.0)], Stroke::new(1.0, rgb(0x6a6a6a)));
            if pill_button(ui, &t, "bw", "B&W", crate::is_bw(d)).clicked() {
                let _ = app.run("develop.treatment", json!({}));
            }
            if pill_button(ui, &t, "auto", "Auto", false).clicked() {
                let _ = app.run("develop.auto", json!({}));
                app.toast(ui.ctx(), crate::i18n::tr("Auto settings applied"));
            }
        });
    });
}

/// Lightroom's pill button (Auto · B&W · HDR): a stadium a step darker than the panel body,
/// light when on.
pub(crate) fn pill_button(ui: &mut egui::Ui, t: &Tokens, id: &str, label: &str, on: bool) -> egui::Response {
    let text = crate::i18n::tr(label);
    let font = t.font(10.5);
    let w = ui.painter().layout_no_wrap(text.to_string(), font.clone(), t.text).size().x + 24.0;
    let (r, resp) = ui.allocate_exact_size(vec2(w, 20.0), Sense::click());
    register(ui, format!("button:{id}"), r);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    let fill = if on {
        rgb(0xb4b4b4)
    } else if resp.is_pointer_button_down_on() {
        rgb(0x3a3a3a)
    } else if resp.hovered() {
        rgb(0x565656)
    } else {
        rgb(0x484848)
    };
    let p = ui.painter();
    let face = if resp.is_pointer_button_down_on() { "PanelButtonPushed" } else if resp.hovered() { "PanelButtonOver" } else { "PanelButtonNormal" };
    if on || !lrc::paint_nine(p, face, Rect::from_center_size(r.center(), vec2(r.width(), 18.0)), [9.0, 0.0, 9.0, 0.0]) {
        p.rect(r, CornerRadius::same(10), fill, Stroke::new(1.0, if on { rgb(0x8a8a8a) } else { rgb(0x424242) }), StrokeKind::Inside);
    }
    p.text(r.center(), Align2::CENTER_CENTER, text, font, if on { rgb(0x141414) } else { rgb(0xdcdcdc) });
    resp
}

/// Develop: the tool row, the open tool, then Basic, Tone Curve, HSL / Color, Color Grading,
/// Detail, Lens Corrections, Effects, Calibration.
fn develop_panels(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, id: PhotoId) {
    tool_row(app, ui, c);
    let tool = app.ui.right;
    // Lightroom Classic's Healing tool is ready to paint the moment it opens: there is no "None" mode. The
    // mode last used comes back, Heal the first time.
    let last_mode = egui::Id::unique("classic-heal-mode");
    if tool == RightPanel::Remove {
        if app.ui.tool.is_empty() {
            app.ui.tool = ui.data(|d| d.get_temp::<String>(last_mode)).unwrap_or_else(|| "heal".to_owned());
        } else if matches!(app.ui.tool.as_str(), "remove" | "fill" | "heal" | "clone") {
            ui.data_mut(|d| d.insert_temp(last_mode, app.ui.tool.clone()));
        }
    }
    if matches!(tool, RightPanel::Crop | RightPanel::Remove | RightPanel::RedEye | RightPanel::Masking | RightPanel::Profiles) {
        panel_box(ui, c, |ui| crate::panels::right::body(app, ui, id, tool));
    }
    let d = app.session.develop_of(id).unwrap_or_default();
    let mut d = d;
    let raw = app.session.catalog.photo(id).is_some_and(|p| p.develops_raw() && !p.relative_wb());
    if d.wb.mode == WbMode::AsShot && app.session.catalog.photo(id).is_some_and(|p| p.relative_wb()) {
        let wb = &mut std::sync::Arc::make_mut(&mut d).wb;
        wb.temp = 6500.0;
        wb.tint = 0.0;
    } else if raw {
        let info = app.session.source_info(id);
        let (temp, tint) = lightcraft_engine::pipeline::local::effective_wb(&info, &d);
        let wb = &mut std::sync::Arc::make_mut(&mut d).wb;
        wb.temp = temp;
        wb.tint = tint;
    }
    let d: &DevelopSettings = &d;

    if header(app, ui, t, c, "basic", "Basic", false) {
        panel_box(ui, c, |ui| {
            treatment_row(app, ui, d);
            // Profile
            group_box(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 8, right: 8, top: 1, bottom: 1 }).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(crate::i18n::tr("Profile:")).font(t.font(10.5)).color(rgb(0xb4b4b4)));
                        let name = app.session.profile_info(&d.profile.id).map(|(name, _)| name).unwrap_or("Color");
                        let max = ui.available_width() - 28.0 - ui.spacing().item_spacing.x;
                        let r = crate::widgets::dropdown_within(
                            ui,
                            "profile",
                            crate::i18n::profile_label(&d.profile.id, name),
                            t.font(11.5),
                            t.text_label,
                            max,
                        );
                        if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
                            use craft::ui::contract::overlay::Trigger;
                            use craft::ui::contract::{Props as _, ShowContainer as _};
                            craft::ui::menu::Menu::new(crate::i18n::tr("Profile").to_owned())
                                .id_salt(("classic-profile-menu", app.session.active()))
                                .opened_by(&r, Trigger::Click)
                                .show(ui, |ui, _| edit::profile_menu(app, ui, d));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_button(
                                ui,
                                "profileBrowser",
                                Icon::ProfileGrid,
                                vec2(26.0, 24.0),
                                app.ui.right == RightPanel::Profiles,
                                true,
                                crate::i18n::tr("Browse Profiles"),
                            )
                            .clicked()
                            {
                                let _ = app.run("panel.profiles", json!({}));
                            }
                        });
                    });
                    if d.profile.id != "lc.color" {
                        edit::control(app, ui, d, "profile.amount", true);
                    }
                });
            });
            // White balance
            group_box(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 8, right: 8, top: 2, bottom: 0 }).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let active = app.ui.tool == "wbPicker";
                        // Lightroom's large dropper on its dark disc, when its picture is installed
                        let clicked = if true {
                            let (r, resp) = ui.allocate_exact_size(vec2(30.0, 24.0), Sense::click_and_drag());
                            let resp = resp.on_hover_text(crate::i18n::tr("White Balance Selector (W)"));
                            register(ui, "wbPicker", r);
                            let dock = ui.painter().with_clip_rect(ui.clip_rect().expand2(vec2(0.0, 24.0)));
                            if active {
                                // as in Lightroom, the dropper is out of its dock while it is in the hand
                                dock.circle_filled(r.center() + vec2(-5.0, 9.0), 16.5, Color32::from_gray(0x3a));
                                dock.circle_stroke(r.center() + vec2(-5.0, 9.0), 16.5, Stroke::new(1.0, Color32::from_gray(0x4a)));
                            } else {
                                wb_dropper(&dock, r.center() + vec2(-5.0, 9.0), resp.hovered());
                            }
                            // dragged out of the dock: it is carried to the photo and dropped where the button comes up
                            if resp.drag_started() && !active {
                                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("classic-wb-drag"), true));
                                if let Err(e) = app.run("tool.wbPicker", json!({})) {
                                    app.toast(ui.ctx(), e);
                                }
                            }
                            resp.clicked()
                        } else {
                            icon_button(ui, "wbPicker", Icon::Picker, vec2(26.0, 24.0), active, true, crate::i18n::tr("White Balance Selector (W)")).clicked()
                        };
                        if clicked {
                            if active {
                                app.ui.tool.clear();
                            } else if let Err(e) = app.run("tool.wbPicker", json!({})) {
                                app.toast(ui.ctx(), e);
                            }
                        }
                        ui.add_space(14.0);
                        // (a double-click on "WB:" puts the white balance back, as Lightroom's)
                        let wb = ui.add(egui::Label::new(egui::RichText::new(crate::i18n::tr("WB:")).font(t.font(10.5)).color(rgb(0xb4b4b4))).sense(Sense::click()));
                        register(ui, "groupTitle:White Balance", wb.rect);
                        if wb.double_clicked() || (wb.clicked() && ui.input(|i| i.modifiers.alt)) {
                            let _ = app.run("classic.resetControls", json!({"controls": ["wb.temp", "wb.tint"], "label": "Reset White Balance"}));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(8.0);
                            let r = crate::widgets::dropdown(ui, "wbMode", crate::i18n::tr(d.wb.mode.label()), t.font(11.5), t.text_label);
                            egui::Popup::menu(&r).show(|ui| {
                                for m in WbMode::ALL {
                                    if m == WbMode::Custom {
                                        continue;
                                    }
                                    if ui.selectable_label(d.wb.mode == m, crate::i18n::tr(m.label())).clicked() {
                                        let mode = serde_json::to_value(m).unwrap_or_default();
                                        let _ = app.run("develop.wb", json!({"mode": mode}));
                                    }
                                }
                            });
                        });
                    });
                });
                if raw {
                    for c2 in ["wb.temp", "wb.tint"] {
                        super::keys::basic_row(app, ui, c2, |app, ui| edit::control(app, ui, d, c2, true));
                    }
                } else {
                    let out = crate::widgets::slider(ui, &edit::REL_TEMP, edit::k_to_rel(d.wb.temp), true, None);
                    edit::apply_slider_out(app, &edit::REL_TEMP, out, |app, v| {
                        app.run("develop.set", json!({"control": "wb.temp", "value": edit::rel_to_k(v)}))
                    });
                    let out = crate::widgets::slider(ui, &edit::REL_TINT, d.wb.tint.clamp(-100.0, 100.0), true, None);
                    edit::apply_slider_out(app, &edit::REL_TINT, out, |app, v| app.run("develop.set", json!({"control": "wb.tint", "value": v})));
                }
            });
            group_box(ui, |ui| {
                group_title_reset(app, ui, t, "Tone", &["light.exposure", "light.contrast", "light.highlights", "light.shadows", "light.whites", "light.blacks"]);
                edit::hdr_row(app, ui, d, id);
                for c2 in ["light.exposure", "light.contrast"] {
                    super::keys::basic_row(app, ui, c2, |app, ui| edit::control(app, ui, d, c2, true));
                }
                ui.add_space(8.0);
                for c2 in ["light.highlights", "light.shadows", "light.whites", "light.blacks"] {
                    super::keys::basic_row(app, ui, c2, |app, ui| edit::control(app, ui, d, c2, true));
                }
            });
            group_box(ui, |ui| {
                group_title_reset(app, ui, t, "Presence", &["effects.texture", "effects.clarity", "effects.dehaze", "color.vibrance", "color.saturation"]);
                for c2 in ["effects.texture", "effects.clarity", "effects.dehaze"] {
                    super::keys::basic_row(app, ui, c2, |app, ui| edit::control(app, ui, d, c2, true));
                }
                ui.add_space(8.0);
                for c2 in ["color.vibrance", "color.saturation"] {
                    super::keys::basic_row(app, ui, c2, |app, ui| edit::control(app, ui, d, c2, true));
                }
            });
        });
    }
    if header(app, ui, t, c, "toneCurve", "Tone Curve", false) {
        panel_box(ui, c, |ui| edit::curve_editor(app, ui, id, d));
    }
    if header(app, ui, t, c, "hsl", if crate::is_bw(d) { "B&W" } else { "HSL / Color" }, false) {
        panel_box(ui, c, |ui| {
            edit::mixer(app, ui, d);
        });
    }
    if header(app, ui, t, c, "grading", "Color Grading", false) {
        panel_box(ui, c, |ui| edit::grading(app, ui, d, id));
    }
    if header(app, ui, t, c, "detail", "Detail", false) {
        panel_box(ui, c, |ui| {
            group_title_reset(app, ui, t, "Sharpening", &["detail.sharpenAmount", "detail.sharpenRadius", "detail.sharpenDetail", "detail.sharpenMasking"]);
            for c2 in ["detail.sharpenAmount", "detail.sharpenRadius", "detail.sharpenDetail", "detail.sharpenMasking"] {
                edit::control(app, ui, d, c2, c2 == "detail.sharpenAmount" || d.detail.sharpen_amount > 0.0);
            }
            group_title(ui, t, "Denoise");
            let applicable = !matches!(app.session.denoise_photo_state(id), lightcraft_engine::denoise::PhotoState::NotApplicable);
            let on = d.enhance.denoise_enabled();
            crate::panels::denoise::detail_toggle(app, ui, id, on, applicable);
            edit::control(app, ui, d, "enhance.denoise", applicable && on);
            crate::panels::denoise::detail_status(app, ui, id, if on { d.enhance.denoise } else { 0.0 });
            group_title_reset(
                app,
                ui,
                t,
                "Manual Noise Reduction",
                &["detail.nrLuminance", "detail.nrDetail", "detail.nrContrast", "detail.nrColor", "detail.nrColorDetail", "detail.nrColorSmoothness"],
            );
            for c2 in
                ["detail.nrLuminance", "detail.nrDetail", "detail.nrContrast", "detail.nrColor", "detail.nrColorDetail", "detail.nrColorSmoothness"]
            {
                edit::control(app, ui, d, c2, true);
            }
        });
    }
    if header(app, ui, t, c, "lens", "Lens Corrections", false) {
        panel_box(ui, c, |ui| {
            let has_lens = app.session.catalog.photo(id).is_some_and(|p| p.embedded_lens.is_some());
            egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 2, bottom: 2 }).show(ui, |ui| {
                let mut ca = d.optics.remove_ca;
                if ui.checkbox(&mut ca, egui::RichText::new(crate::i18n::tr("Remove Chromatic Aberration")).font(t.font(10.5))).changed() {
                    let _ = app.run("develop.merge", json!({"settings": {"optics": {"remove_ca": ca}}, "label": "Remove CA"}));
                }
                let mut lp = d.optics.lens_profile;
                if ui.checkbox(&mut lp, egui::RichText::new(crate::i18n::tr("Enable Profile Corrections")).font(t.font(10.5))).changed() {
                    let ok = app.run("develop.merge", json!({"settings": {"optics": {"lens_profile": lp}}, "label": "Lens Corrections"})).is_ok();
                    if ok && lp {
                        let without = crate::lens_db::to_look_up(&app.session, id);
                        app.ui.lens_lookup_ids.extend(without);
                    }
                }
                if lp && let Some(p) = app.session.catalog.photo(id).cloned() {
                    let text = crate::lens_db::readout(app, &p);
                    if !text.is_empty() {
                        ui.label(egui::RichText::new(text).size(11.0).color(t.text_dim));
                    }
                }
            });
            if d.optics.lens_profile {
                group_title_reset(app, ui, t, "Amount", &["optics.profileDistortion", "optics.profileVignetting"]);
                for c2 in ["optics.profileDistortion", "optics.profileVignetting"] {
                    edit::control(app, ui, d, c2, has_lens);
                }
            }
            group_title_reset(app, ui, t, "Manual", &["optics.distortion", "optics.vignetting", "optics.vignettingMidpoint"]);
            for c2 in ["optics.distortion", "optics.vignetting"] {
                edit::control(app, ui, d, c2, true);
            }
            edit::control(app, ui, d, "optics.vignettingMidpoint", d.optics.vignetting != 0.0);
            group_title_reset(
                app,
                ui,
                t,
                "Defringe",
                &[
                    "optics.defringePurple",
                    "optics.defringePurpleHueLo",
                    "optics.defringePurpleHueHi",
                    "optics.defringeGreen",
                    "optics.defringeGreenHueLo",
                    "optics.defringeGreenHueHi",
                ],
            );
            edit::control(app, ui, d, "optics.defringePurple", true);
            let on = d.optics.defringe_purple_amount > 0.0;
            edit::control(app, ui, d, "optics.defringePurpleHueLo", on);
            edit::control(app, ui, d, "optics.defringePurpleHueHi", on);
            edit::control(app, ui, d, "optics.defringeGreen", true);
            let on = d.optics.defringe_green_amount > 0.0;
            edit::control(app, ui, d, "optics.defringeGreenHueLo", on);
            edit::control(app, ui, d, "optics.defringeGreenHueHi", on);
        });
    }
    if header(app, ui, t, c, "effects", "Effects", false) {
        panel_box(ui, c, |ui| {
            group_title_reset(
                app,
                ui,
                t,
                "Post-Crop Vignetting",
                &["vignette.amount", "vignette.midpoint", "vignette.feather", "vignette.roundness", "vignette.highlights"],
            );
            for c2 in ["vignette.amount", "vignette.midpoint", "vignette.feather", "vignette.roundness", "vignette.highlights"] {
                edit::control(app, ui, d, c2, c2 == "vignette.amount" || d.vignette.amount != 0.0);
            }
            group_title_reset(app, ui, t, "Grain", &["grain.amount", "grain.size", "grain.roughness"]);
            for c2 in ["grain.amount", "grain.size", "grain.roughness"] {
                edit::control(app, ui, d, c2, c2 == "grain.amount" || d.grain.amount != 0.0);
            }
            // Camera Raw's Glow: the style, then Amount, Range, Spread, Warmth (and a direction for the trails)
            group_title_reset(app, ui, t, "Glow", &["glow.amount", "glow.range", "glow.spread", "glow.warmth", "glow.direction", "glow.softness"]);
            egui::Frame::NONE.inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 4 }).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    for style in lightcraft_develop::GlowStyle::ALL {
                        if pill_button(ui, t, &format!("glowStyle:{}", style.label()), style.label(), d.glow.style == style).clicked() {
                            let _ = app.run("develop.merge", json!({"settings": {"glow": {"style": style}}, "label": "Glow Style"}));
                        }
                    }
                });
            });
            let on = d.glow.amount > 0.0;
            edit::control(app, ui, d, "glow.amount", true);
            for c2 in ["glow.range", "glow.spread", "glow.warmth"] {
                edit::control(app, ui, d, c2, on);
            }
            if d.glow.style.directional() {
                edit::control(app, ui, d, "glow.direction", on);
                edit::control(app, ui, d, "glow.softness", on);
            }
        });
    }
    if header(app, ui, t, c, "calibration", "Calibration", false) {
        panel_box(ui, c, |ui| {
            calibration_process_row(app, ui, t);
            group_title_reset(app, ui, t, "Shadows", &["calibration.shadowsTint"]);
            edit::control_override(app, ui, d, "calibration.shadowsTint", true, Some(crate::i18n::tr("Tint")));
            for (title, k) in [("Red Primary", "red"), ("Green Primary", "green"), ("Blue Primary", "blue")] {
                let (hue, sat) = (format!("calibration.{k}Hue"), format!("calibration.{k}Sat"));
                group_title_reset(app, ui, t, title, &[hue.as_str(), sat.as_str()]);
                edit::control_override(app, ui, d, &hue, true, Some(crate::i18n::tr("Hue")));
                edit::control_override(app, ui, d, &sat, true, Some(crate::i18n::tr("Saturation")));
            }
        });
    }
}

/// Lightroom Classic's first Calibration row, `Process :  Version 6 ÷`. LightCraft has no Lightroom process
/// versions (its own `ProcessVersion` is not touched here), so the popup holds the one current version, ticked.
fn calibration_process_row(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    egui::Frame::NONE.inner_margin(egui::Margin { left: 8, right: 8, top: 2, bottom: 2 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(crate::i18n::tr("Process :")).font(t.font(10.5)).color(rgb(0xb4b4b4)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let max = ui.available_width();
                let r = crate::widgets::dropdown_within(ui, "calibrationProcess", crate::i18n::tr("Version 6"), t.font(11.0), t.text_label, max);
                if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
                    use craft::ui::contract::overlay::Trigger;
                    use craft::ui::contract::{Props as _, Show as _, ShowContainer as _};
                    craft::ui::menu::Menu::new(crate::i18n::tr("Process").to_owned())
                        .id_salt(("classic-process-menu", app.session.active()))
                        .opened_by(&r, Trigger::Click)
                        .show(ui, |ui, _| {
                            let _ = craft::ui::menu::MenuItem::new(crate::i18n::tr("Version 6 (Current)").to_owned())
                                .id_salt("process-v6")
                                .entry_checked(true)
                                .show(ui);
                        });
                }
            });
        });
    });
}

/// The top of Lightroom Classic's Healing panel: its name, then `Mode :` with one button per mode, the one in
/// use lit. A mode is always chosen, so a click or a stroke on the photo always makes a spot.
pub(crate) fn heal_header(app: &mut LightcraftApp, ui: &mut egui::Ui, interactive: bool, spots: usize) {
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 6, bottom: 4 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(crate::i18n::tr("Healing")).font(t.semibold(11.0)).color(rgb(0xd8d8d8)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let n = if spots == 1 { crate::i18n::tr("1 spot").to_string() } else { crate::i18n::tr_format!("{} spots", spots) };
                ui.label(egui::RichText::new(n).font(t.font(9.5)).color(t.text_dim));
            });
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            ui.label(egui::RichText::new(crate::i18n::tr("Mode :")).font(t.font(10.0)).color(t.text_label));
            ui.add_space(4.0);
            for (tool, label, tip) in [
                ("fill", "Content-Aware", "Content-Aware Remove: fills the area from its surroundings"),
                ("heal", "Heal", "Heal: matches the texture, light and shading of a sampled area"),
                ("clone", "Clone", "Clone: copies the sampled area exactly"),
                ("remove", "Remove", "Remove: paints the distraction out"),
            ] {
                let on = app.ui.tool == tool;
                let resp = pill_button(ui, &t, &format!("healMode:{tool}"), &crate::i18n::tr(label), on).on_hover_text(crate::i18n::tr(tip));
                if resp.clicked() && interactive {
                    app.ui.tool = tool.to_owned();
                }
            }
        });
        ui.add_space(4.0);
    });
}

/// The foot of the Healing panel: Find Dust on the left, Lightroom's Reset and Close on the right.
pub(crate) fn heal_footer(app: &mut LightcraftApp, ui: &mut egui::Ui, interactive: bool, spots: usize) {
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 6, bottom: 8 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            if pill_button(ui, &t, "healFindDust", &crate::i18n::tr("Find Dust"), false)
                .on_hover_text(crate::i18n::tr("Heal the small, soft dark spots sensor dust leaves on smooth areas"))
                .clicked()
                && interactive
            {
                match app.run("spot.findDust", json!({})) {
                    Ok(r) => {
                        let n = r["added"].as_u64().unwrap_or(0);
                        let msg = if n == 0 { crate::i18n::tr("No dust spots found").to_string() } else { crate::i18n::tr_format!("Healed {} dust spots", n) };
                        app.toast(ui.ctx(), msg);
                    }
                    Err(e) => app.toast(ui.ctx(), e),
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if pill_button(ui, &t, "healClose", &crate::i18n::tr("Close"), false).clicked() {
                    app.ui.tool.clear();
                    let _ = app.run("panel.edit", json!({}));
                }
                if pill_button(ui, &t, "healReset", &crate::i18n::tr("Reset"), false)
                    .on_hover_text(crate::i18n::tr("Delete every spot on this photo"))
                    .clicked()
                    && interactive
                {
                    for i in (0..spots).rev() {
                        let _ = app.run("spot.delete", json!({"index": i}));
                    }
                }
            });
        });
    });
}

/// One of Lightroom Classic's tool-strip glyphs, about 20 points across, centred on `c`.
fn tool_glyph(p: &egui::Painter, id: &str, c: egui::Pos2, ink: Color32) {
    // the user's own glyph images where this Mac has them (`tool_<id>` in the Lightroom Icons folder: white, tinted
    // here), else the ones drawn below
    if lrc::paint_tinted(p, &format!("tool_{id}"), c, 0.78, ink) {
        return;
    }
    let line = Stroke::new(1.5, ink);
    let at = |x: f32, y: f32| pos2(c.x + x, c.y + y);
    match id {
        // Edit: three sliders, each with its knob
        "edit" => {
            for (y, knob) in [(-6.0, 3.5), (0.0, -3.5), (6.0, 1.0)] {
                p.line_segment([at(-9.5, y), at(9.5, y)], line);
                p.circle(at(knob, y), 2.6, rgb(0x404040), line);
            }
        }
        // Crop: the two crossed corners of a crop mark
        "crop" => {
            p.line_segment([at(-5.5, -10.0), at(-5.5, 5.5)], line);
            p.line_segment([at(-6.2, 5.5), at(10.0, 5.5)], line);
            p.line_segment([at(-10.0, -5.5), at(5.5, -5.5)], line);
            p.line_segment([at(5.5, -6.2), at(5.5, 10.0)], line);
        }
        // Healing: a sticking plaster on the slant, its pad marked off and dotted
        "remove" => {
            let (long, short, round) = (10.5_f32, 4.6_f32, 3.2_f32);
            let turn = |x: f32, y: f32| {
                let (s, k) = (-std::f32::consts::FRAC_PI_4).sin_cos();
                at(x * k - y * s, x * s + y * k)
            };
            let mut pts = Vec::new();
            for (cx, cy, from) in [(long - round, short - round, 0.0_f32), (-(long - round), short - round, 90.0), (-(long - round), -(short - round), 180.0), (long - round, -(short - round), 270.0)] {
                for k in 0..=6 {
                    let a = (from + 15.0 * k as f32).to_radians();
                    pts.push(turn(cx + round * a.cos(), cy + round * a.sin()));
                }
            }
            p.add(egui::Shape::closed_line(pts, line));
            for x in [-3.6, 3.6] {
                p.line_segment([turn(x, -short), turn(x, short)], Stroke::new(1.2, ink));
            }
            for (x, y) in [(-1.3, -1.3), (1.3, -1.3), (-1.3, 1.3), (1.3, 1.3)] {
                p.circle_filled(turn(x, y), 0.75, ink);
            }
        }
        // Red Eye: an eye with its pupil, and the plus beside it
        "redeye" => {
            let lid = |up: f32| (0..=16).map(|k| {
                let t = k as f32 / 16.0;
                let x = -9.5 + 17.0 * t;
                at(x - 1.0, 1.0 + up * 6.4 * (std::f32::consts::PI * t).sin())
            }).collect::<Vec<_>>();
            p.add(egui::Shape::line(lid(-1.0), line));
            p.add(egui::Shape::line(lid(1.0), line));
            p.circle(at(-2.0, 1.0), 2.9, ink, Stroke::NONE);
            p.line_segment([at(5.5, -7.5), at(10.5, -7.5)], line);
            p.line_segment([at(8.0, -10.0), at(8.0, -5.0)], line);
        }
        // Masking: a disc inside a dashed ring
        _ => {
            let n = 14;
            for k in 0..n {
                let (a, b) = ((k as f32 / n as f32) * std::f32::consts::TAU, ((k as f32 + 0.55) / n as f32) * std::f32::consts::TAU);
                let arc: Vec<egui::Pos2> = (0..=3).map(|i| {
                    let t = a + (b - a) * i as f32 / 3.0;
                    at(9.5 * t.cos(), 9.5 * t.sin())
                }).collect();
                p.add(egui::Shape::line(arc, line));
            }
            p.circle_filled(c, 5.2, ink);
        }
    }
}

/// The row of tool icons under the histogram: Edit (the sliders), Crop, Remove, Red Eye, Masking.
fn tool_row(app: &mut LightcraftApp, ui: &mut egui::Ui, _c: &Chrome) {
    egui::Frame::NONE.inner_margin(egui::Margin { left: 4, right: 4, top: 2, bottom: 4 }).show(ui, |ui| {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        ui.painter().rect(r, CornerRadius::ZERO, rgb(0x404040), Stroke::new(1.0, rgb(0x000000)), StrokeKind::Inside);
        let has_photo = app.session.active().is_some();
        let tools: [(&str, Icon, RightPanel, &str); 5] = [
            ("edit", Icon::Sliders, RightPanel::Edit, "Edit (D)"),
            ("crop", Icon::Crop, RightPanel::Crop, "Crop & Straighten (R)"),
            ("remove", Icon::Eraser, RightPanel::Remove, "Healing (Q)"),
            ("redeye", Icon::Eye, RightPanel::RedEye, "Red Eye"),
            ("masking", Icon::Mask, RightPanel::Masking, "Masking (Shift+W)"),
        ];
        let n = tools.len() as f32;
        let cell = r.width() / n;
        for (i, (id, icon, panel, tip)) in tools.into_iter().enumerate() {
            let cr = Rect::from_center_size(pos2(r.left() + cell * (i as f32 + 0.5), r.center().y), vec2(36.0, 30.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cr));
            let on = app.ui.right == panel || (panel == RightPanel::Edit && app.ui.right == RightPanel::Profiles);
            // Lightroom's own tool glyphs (drawn here: its image set holds none of them), the open tool lit with a
            // dot under it
            let out = icon_button(&mut child, id, icon, cr.size(), false, has_photo, tip);
            if out.clicked() && !on {
                let _ = app.run(&format!("panel.{id}"), json!({}));
            }
            let hot = has_photo && ui.rect_contains_pointer(cr);
            ui.painter().rect_filled(cr, 0.0, rgb(0x404040));
            let ink = if !has_photo {
                rgb(0x6a6a6a)
            } else if on {
                rgb(0xf4f4f4)
            } else if hot {
                rgb(0xdadada)
            } else {
                rgb(0xb0b0b0)
            };
            tool_glyph(ui.painter(), id, pos2(cr.center().x.round(), cr.center().y.round() - 1.0), ink);
            if on {
                ui.painter().circle_filled(pos2(cr.center().x.round(), r.bottom() - 4.0), 1.6, rgb(0xd0d0d0));
            }
        }
    });
}

/// The White Balance Selector in its dock, as Lightroom draws it: a faint disc, a black dropper across it from the
/// lower left, white in the glass.
fn wb_dropper(p: &egui::Painter, c: egui::Pos2, hot: bool) {
    p.circle_filled(c, 15.5, Color32::from_gray(if hot { 0x40 } else { 0x48 }));
    let tip = c + vec2(-14.5, 14.5);
    let ax = vec2(1.0, -1.0) * std::f32::consts::FRAC_1_SQRT_2;
    // a round-ended bar along the dropper, from `a` to `b` points up from its tip, `w` half-wide
    let bar = |a: f32, b: f32, w: f32, col: Color32| {
        let (from, to) = (tip + ax * (a + w), tip + ax * (b - w));
        p.line_segment([from, to], Stroke::new(w * 2.0, col));
        p.circle_filled(from, w, col);
        p.circle_filled(to, w, col);
    };
    let black = Color32::from_gray(0x06);
    let white = Color32::from_gray(if hot { 0xff } else { 0xf0 });
    // outline: the tube, the glass, the collar across it, the bulb
    bar(0.0, 8.0, 1.7, black);
    bar(5.0, 22.5, 2.7, black);
    bar(26.0, 40.0, 3.1, black);
    let (a, b, n) = (tip + ax * 21.0, tip + ax * 27.0, vec2(1.0, 1.0) * std::f32::consts::FRAC_1_SQRT_2);
    let collar = vec![a - n * 4.6, a + n * 4.6, b + n * 4.6, b - n * 4.6];
    p.add(egui::Shape::convex_polygon(collar, black, Stroke::new(1.2, black)));
    // white in the tube and the lower glass
    bar(0.7, 7.5, 0.85, white);
    bar(6.0, 15.0, 1.6, white);
    // a little light along the upper side of the collar and the bulb
    let lift = vec2(-1.0, -1.0) * std::f32::consts::FRAC_1_SQRT_2;
    p.line_segment([tip + ax * 29.0 + lift * 1.6, tip + ax * 37.5 + lift * 1.6], Stroke::new(1.0, Color32::from_gray(0x3c)));
    p.line_segment([tip + ax * 22.0 + lift * 3.0, tip + ax * 26.0 + lift * 3.0], Stroke::new(1.0, Color32::from_gray(0x34)));
}

/// Lightroom's White Balance Selector in the hand: its dropper follows the pointer, tip on the pixel it will read.
pub fn wb_cursor(app: &mut LightcraftApp, ctx: &egui::Context) {
    let drag = egui::Id::unique("classic-wb-drag");
    if !ctx.input(|i| i.pointer.primary_down()) {
        ctx.data_mut(|d| d.remove::<bool>(drag));
    }
    if app.ui.tool != "wbPicker" || !layout::on(app) {
        return;
    }
    let Some(at) = ctx.input(|i| i.pointer.latest_pos()) else { return };
    let dragging = ctx.data(|d| d.get_temp::<bool>(drag)).unwrap_or(false);
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("classic-wb-cursor")));
    // the loupe over the photo (also with no Lightroom cursor image to draw)
    wb_loupe::loupe(app, ctx, &p, at);
    if lrc::get(ctx, "EyedropperCursor").is_none() {
        return;
    }
    // over the photo's side of the window, or anywhere while it is being carried there
    if !dragging && at.x > ctx.content_rect().right() - 300.0 {
        return;
    }
    ctx.set_cursor_icon(egui::CursorIcon::None);
    lrc::paint(&p, "EyedropperCursor", at + vec2(15.0, -15.0), 1.0);
    ctx.request_repaint();
}

pub use wb_loupe::wb_keep_after_pick;
