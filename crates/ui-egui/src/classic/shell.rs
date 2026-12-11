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

// Measured on Lightroom Classic 15 (macOS, 1× points): a 286-pt left group and 280-pt right
// group with 18-pt edge strips, a 55-pt top bar, 27-pt panel headers, 18-pt slider rows, a 36-pt
// toolbar, a 25-pt status strip and a 98-pt filmstrip.
const LEFT_W: f32 = 272.0;
const RIGHT_W: f32 = 266.0;
const TOP_H: f32 = 55.0;
const HEADER_H: f32 = 27.0;
const STATUS_H: f32 = 25.0;
const TOOLBAR_H: f32 = 36.0;
const EDGE: f32 = 18.0;
const FILM_H: f32 = 98.0;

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
        // (panel fields a good two stops darker than Lightroom's #505050, as Brady asked)
        group: rgb(0x1c1c1c),
        box_fill: rgb(0x222222),
        box_edge: rgb(0x1e1e1e),
        rule: rgb(0x141414),
        toolbar: rgb(0x2e2e2e),
        film: rgb(0x1a1a1a),
    }
}

fn hidden(ctx: &egui::Context, what: &str) -> bool {
    ctx.data_mut(|d| d.get_persisted::<bool>(egui::Id::unique(("classic-hidden", what)))).unwrap_or(false)
}

fn set_hidden(ctx: &egui::Context, what: &str, on: bool) {
    ctx.data_mut(|d| d.insert_persisted(egui::Id::unique(("classic-hidden", what)), on));
}

/// The whole window below the system title bar.
pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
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
            egui::Panel::bottom("classic_film").exact_size(FILM_H).frame(egui::Frame::NONE.fill(c.film)).show(ui, |ui| {
                // the filmstrip paints the canvas colour; here it is Lightroom's dark strip
                let film_tokens = Tokens { canvas: c.film, cell_selected: rgb(0xc3c8cb), ..t };
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL, film_tokens));
                crate::panels::detail::filmstrip(app, ui, ui.max_rect());
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL, t));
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
            egui::Panel::left("classic_left")
                .default_size(LEFT_W)
                .size_range(200.0..=480.0)
                .frame(egui::Frame::NONE.fill(c.group).inner_margin(egui::Margin { left: 6, right: 6, top: 6, bottom: 6 }))
                .show(ui, |ui| {
                    crate::widgets::announce_region(ui, egui::accesskit::Role::Navigation, crate::i18n::tr("Left panels"));
                    register(ui, "panel:left_panel", ui.max_rect());
                    left_group(app, ui, &t, &c, module);
                });
        }
        edge(ui, "right", &c);
        if !hidden(ui.ctx(), "right") {
            egui::Panel::right("classic_right")
                .default_size(RIGHT_W)
                .size_range(260.0..=520.0)
                .frame(egui::Frame::NONE.fill(c.group).inner_margin(egui::Margin { left: 6, right: 6, top: 6, bottom: 6 }))
                .show(ui, |ui| {
                    crate::widgets::announce_region(ui, egui::accesskit::Role::Complementary, crate::i18n::tr("Right panels"));
                    register(ui, "panel:right_panel", ui.max_rect());
                    right_group(app, ui, &t, &c, module);
                });
        }
    }
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(c.window)).show(ui, |ui| centre(app, ui, &t, &c, module));
    super::set_compact_sliders(ui.ctx(), false);
}

// ------------------------------------------------------------------------------ edges

/// A window edge's show / hide triangle: the strip is the window colour, the triangle points at
/// the group when it shows and away when it is hidden; a click flips it.
fn edge(ui: &mut egui::Ui, side: &str, c: &Chrome) {
    let id = format!("classic_edge_{side}");
    let panel = match side {
        "top" => egui::Panel::top(id).exact_size(EDGE),
        "bottom" => egui::Panel::bottom(id).exact_size(EDGE),
        "left" => egui::Panel::left(id).exact_size(EDGE).resizable(false),
        _ => egui::Panel::right(id).exact_size(EDGE).resizable(false),
    };
    panel.frame(egui::Frame::NONE.fill(c.window)).show(ui, |ui| {
        let r = ui.max_rect();
        let resp = ui.interact(r, egui::Id::unique(("classic-edge", side)), Sense::click());
        crate::widgets::announce(&resp, crate::i18n::tr_format!("Show or hide the {side} panels", side = side));
        let shown = !hidden(ui.ctx(), side);
        let col = if resp.hovered() { Color32::from_gray(0xd0) } else { Color32::from_gray(0x6e) };
        let cx = r.center();
        let s = 4.0;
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
        (false, _) => 10,
    };
    egui::Panel::top("top_bar")
        .exact_size(TOP_H)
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
            let badge = Rect::from_min_size(pos2(full.left() + 6.0, full.center().y - 13.0), vec2(26.0, 26.0));
            // Lightroom's badge: a dark rounded square with a light rim and light letters
            p.rect(badge, CornerRadius::same(5), rgb(0x1f1f1f), Stroke::new(1.5, rgb(0xa8a8a8)), StrokeKind::Inside);
            p.text(badge.center(), Align2::CENTER_CENTER, "LcC", t.semibold(10.5), rgb(0xd0d0d0));
            let x = badge.right() + 11.0;
            p.text(pos2(x, full.center().y - 9.0), Align2::LEFT_CENTER, "LightCraft Classic", t.font(10.0), rgb(0xb4b4b4));
            let library = crate::panels::settings::open_library_name(app).unwrap_or_else(|| crate::i18n::tr("Library").to_string());
            p.text(pos2(x, full.center().y + 7.0), Align2::LEFT_CENTER, library, t.font(16.0), rgb(0xc6c6c6));
            register(ui, "label:identityPlate", Rect::from_min_max(badge.min, pos2(x + 220.0, full.bottom())));
            // in-window menus where there is no native menu bar
            let mut menus_right = x + 230.0;
            if !app.native_menu {
                let mut row = ui.new_child(
                    egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(menus_right, full.top()), pos2(full.right() - 520.0, full.bottom()))),
                );
                row.horizontal_centered(|ui| crate::menubar::show_in_window(app, ui, full.width() * 0.3));
                menus_right += full.width() * 0.3;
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
    if !app.ui.fullscreen {
        if module == Module::Develop {
            develop_toolbar(app, ui, t, c);
        } else {
            crate::panels::bottombar::show(app, ui);
        }
    }
    let bg = if matches!(app.ui.view, ViewMode::Detail | ViewMode::Compare | ViewMode::Survey | ViewMode::Reference) { t.canvas } else { t.grid_bg };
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
}

/// Develop's toolbar: Loupe · Before/After (Y, Y|Y) · Soft Proofing, and the view popup.
fn develop_toolbar(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome) {
    egui::Panel::bottom("classic_dev_toolbar")
        .exact_size(TOOLBAR_H)
        .frame(egui::Frame::NONE.fill(c.toolbar).inner_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 0 }))
        .show(ui, |ui| {
            crate::widgets::announce_region(ui, egui::accesskit::Role::Toolbar, crate::i18n::tr("Toolbar"));
            let ba = app.ui.before_after;
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if icon_button(ui, "loupe", Icon::Single, vec2(34.0, 26.0), !ba.is_layout(), true, crate::i18n::tr("Loupe View (D)")).clicked()
                    && ba.is_layout()
                {
                    let _ = app.run("view.beforeAfter", json!({"mode": "off"}));
                }
                let split =
                    icon_button(ui, "beforeAfter", Icon::BeforeAfter, vec2(34.0, 26.0), ba.is_layout(), true, crate::i18n::tr("Before / After (Y)"));
                if split.clicked() {
                    let _ = app.run("view.beforeAfter", json!({}));
                }
                let (sep, _) = ui.allocate_exact_size(vec2(1.0, 20.0), Sense::hover());
                ui.painter().rect_filled(sep, 0.0, rgb(0x1a1a1a));
                ui.add_space(8.0);
                let mut proof = app.ui.soft_proof;
                let r = ui.checkbox(&mut proof, egui::RichText::new(crate::i18n::tr("Soft Proofing")).font(t.font(12.0)).color(t.text_label));
                if r.changed() {
                    let _ = app.run("view.softProof", json!({}));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (tr, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
                    let col = if resp.hovered() { t.text } else { t.text_dim };
                    paint(ui.painter(), tr.shrink(4.0), Icon::ChevronDown, col);
                    egui::Popup::menu(&resp).show(|ui| {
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
    // the two window buttons
    for (n, tip, cmd) in [("1", "Main window", ""), ("2", "Second window (Cmd+F11)", "view.secondWindow")] {
        let (b, resp) = child.allocate_exact_size(vec2(20.0, 16.0), Sense::click());
        let on = n == "1";
        child.painter().rect(
            b,
            CornerRadius::same(2),
            if on { rgb(0xd0d0d0) } else { rgb(0x3a3a3a) },
            Stroke::new(1.0, rgb(0x141414)),
            StrokeKind::Inside,
        );
        child.painter().text(b.center(), Align2::CENTER_CENTER, n, t.semibold(10.0), if on { rgb(0x202020) } else { rgb(0xb0b0b0) });
        if resp.on_hover_text(crate::i18n::tr(tip)).clicked() && !cmd.is_empty() {
            let _ = app.run(cmd, json!({}));
        }
    }
    child.add_space(8.0);
    if icon_button(&mut child, "stripGrid", Icon::GridSquare, vec2(22.0, 20.0), false, true, crate::i18n::tr("Grid (G)")).clicked() {
        let _ = app.run("view.gridToggle", json!({}));
    }
    if icon_button(&mut child, "stripBack", Icon::Back, vec2(20.0, 20.0), false, true, crate::i18n::tr("Back")).clicked() {
        let _ = app.run("view.back", json!({}));
    }
    icon_button(&mut child, "stripForward", Icon::Forward, vec2(20.0, 20.0), false, false, crate::i18n::tr("Forward"));
    child.add_space(10.0);
    child.label(egui::RichText::new(source).font(t.font(11.5)).color(rgb(0xc8c8c8)));
    child.add_space(10.0);
    child.label(egui::RichText::new(text).font(t.font(11.5)).color(rgb(0x9a9a9a)));
    paint(child.painter(), Rect::from_center_size(child.cursor().left_center() + vec2(8.0, 0.0), vec2(8.0, 8.0)), Icon::ChevronDown, rgb(0x9a9a9a));
    child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let filtered = app.session.filter != Default::default();
        let (dd, resp) = ui.allocate_exact_size(vec2(118.0, 18.0), Sense::click());
        ui.painter().rect(dd, CornerRadius::same(2), rgb(0x3a3a3a), Stroke::new(1.0, rgb(0x141414)), StrokeKind::Inside);
        ui.painter().text(
            pos2(dd.left() + 6.0, dd.center().y),
            Align2::LEFT_CENTER,
            crate::i18n::tr(if filtered { "Custom Filter" } else { "Filters Off" }),
            t.font(10.5),
            rgb(0xd0d0d0),
        );
        paint(ui.painter(), Rect::from_center_size(pos2(dd.right() - 9.0, dd.center().y), vec2(7.0, 7.0)), Icon::ChevronDown, rgb(0xb0b0b0));
        if resp.on_hover_text(crate::i18n::tr("Filter Bar (\\)")).clicked() {
            let _ = app.run("view.filterBar", json!({}));
        }
        ui.add_space(6.0);
        // colour labels, stars, flags: the attribute filter at a glance
        for col in [rgb(0x9e5bd0), rgb(0x4f7fd6), rgb(0x5aa85a), rgb(0xd6c044), rgb(0xd05252)] {
            let (sw, _) = ui.allocate_exact_size(vec2(11.0, 11.0), Sense::hover());
            ui.painter().rect_filled(sw, 1.0, col.gamma_multiply(0.75));
        }
        ui.add_space(6.0);
        for _ in 0..5 {
            let (sr, _) = ui.allocate_exact_size(vec2(13.0, 13.0), Sense::hover());
            paint(ui.painter(), sr, Icon::Star, rgb(0x8a8a8a));
        }
        ui.label(egui::RichText::new("≥").font(t.font(11.0)).color(rgb(0x8a8a8a)));
        ui.add_space(6.0);
        for icon in [Icon::FlagReject, Icon::FlagPick, Icon::FlagPickFilled] {
            let (fr, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
            paint(ui.painter(), fr, icon, rgb(0x8a8a8a));
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new(crate::i18n::tr("Filter:")).font(t.font(11.5)).color(rgb(0x9a9a9a)));
    });
}

// ------------------------------------------------------------------------------ panel boxes

/// A Lightroom Classic panel header: flat, the title bold with the fold triangle on the group's
/// outer side (left group: left; right group: right). Says whether the panel is open.
fn header(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, id: &str, title: &str, left: bool) -> bool {
    let key = format!("classic.{id}");
    let open = !app.ui.section_folded(&key);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::click());
    let title = crate::i18n::tr(title);
    crate::widgets::announce_disclosure(&resp, true, open, title);
    register(ui, format!("section:{key}"), r);
    let p = ui.painter();
    let (top, bottom) = if resp.hovered() { (rgb(0x262626), rgb(0x1e1e1e)) } else { (rgb(0x202020), rgb(0x181818)) };
    let _ = c;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(r.left_top(), top);
    mesh.colored_vertex(r.right_top(), top);
    mesh.colored_vertex(r.right_bottom(), bottom);
    mesh.colored_vertex(r.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(mesh));
    p.line_segment([pos2(r.left(), r.top() + 0.5), pos2(r.right(), r.top() + 0.5)], Stroke::new(1.0, rgb(0x0e0e0e)));
    p.line_segment([pos2(r.left(), r.bottom() - 0.5), pos2(r.right(), r.bottom() - 0.5)], Stroke::new(1.0, rgb(0x0e0e0e)));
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
    p.add(egui::Shape::convex_polygon(tri, rgb(0xd2d2d2), Stroke::NONE));
    p.text(pos2(text_x, cy), align, title, t.font(13.5), rgb(0xdadada));
    if !left {
        // the panel's on / off eye, as Lightroom's (decorative here)
        paint(p, Rect::from_center_size(pos2(r.left() + 14.0, cy), vec2(13.0, 13.0)), Icon::Eye, rgb(0x8a8a8a));
    }
    if resp.clicked() {
        app.ui.toggle_folded(&key);
    }
    open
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
        cell: rgb(0x343434),
        cell_selected: rgb(0x4a4a4a),
        skeleton: rgb(0x383838),
        divider: rgb(0x1c1c1c),
        field: rgb(0x1f1f1f),
        field_border: rgb(0x3a3a3a),
        button: rgb(0x3a3a3a),
        button_border: rgb(0x161616),
        hover: rgb(0x3c3c3c),
        pressed: rgb(0x262626),
        tool_active: rgb(0x4a4a4a),
        text: rgb(0xe0e0e0),
        text_label: rgb(0xb8b8b8),
        text_dim: rgb(0x8e8e8e),
        text_disabled: rgb(0x5c5c5c),
        icon: rgb(0xb0b0b0),
        track: rgb(0x151515),
        ..t
    };
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL, body));
    egui::Frame::NONE.fill(c.box_fill).inner_margin(egui::Margin { left: 4, right: 4, top: 6, bottom: 8 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL, t));
}

/// One group inside a panel body (Profile, WB, Tone, Presence): flat on the body, parted from
/// the group above by Lightroom's etched line (a dark hairline over a light one).
fn group_box(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 7.0), Sense::hover());
    let y = line.center().y;
    ui.painter().line_segment([pos2(line.left(), y - 1.5), pos2(line.right(), y - 1.5)], Stroke::new(1.0, rgb(0x101010)));
    ui.painter().line_segment([pos2(line.left(), y + 0.5), pos2(line.right(), y + 0.5)], Stroke::new(1.0, rgb(0x383838)));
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
    ui.painter().text(
        pos2(r.left() + 6.0 + name_w + 10.0, r.center().y + 1.0),
        Align2::LEFT_CENTER,
        crate::i18n::tr(title),
        t.font(11.0),
        rgb(0xb4b4b4),
    );
}

/// Two wide buttons at the foot of a group ("Copy… Paste", "Previous Reset").
fn foot_buttons(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, left: (&str, &str), right: (&str, &str)) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let gap = 8.0;
    let w = (r.width() - gap - 8.0) / 2.0;
    for (i, (label, cmd)) in [left, right].into_iter().enumerate() {
        let b = Rect::from_min_size(pos2(r.left() + 4.0 + i as f32 * (w + gap), r.top() + 6.0), vec2(w, 24.0));
        let resp = ui.interact(b, egui::Id::unique(("classic-foot", cmd)), Sense::click());
        let fill = if resp.is_pointer_button_down_on() {
            rgb(0x242424)
        } else if resp.hovered() {
            rgb(0x424242)
        } else {
            rgb(0x363636)
        };
        ui.painter().rect(b, CornerRadius::same(3), fill, Stroke::new(1.0, rgb(0x0e0e0e)), StrokeKind::Inside);
        ui.painter().text(b.center(), Align2::CENTER_CENTER, crate::i18n::tr(label), t.font(13.0), rgb(0xc8c8c8));
        let _ = c;
        register(ui, format!("button:classic-{cmd}"), b);
        if resp.clicked() {
            let _ = app.run(cmd, json!({}));
        }
    }
}

// ------------------------------------------------------------------------------ left group

fn left_group(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome, module: Module) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let foot = 34.0;
    let avail = ui.available_height() - foot;
    ui.allocate_ui(vec2(ui.available_width(), avail), |ui| {
        ui.set_min_height(avail);
        ui.spacing_mut().item_spacing.y = 0.0;
        let nav_top = ui.cursor().min;
        let nav_open = header(app, ui, t, c, "navigator", "Navigator", true);
        navigator_zoom(app, ui, t, Rect::from_min_size(nav_top, vec2(ui.available_width(), HEADER_H)));
        if nav_open {
            navigator(app, ui, t, c);
        }
        match module {
            Module::Develop => {
                let id = app.session.active();
                if header(app, ui, t, c, "presets", "Presets", true) {
                    let h = (ui.available_height() * 0.5).clamp(120.0, 460.0);
                    panel_box(ui, c, |ui| {
                        ui.allocate_ui(vec2(ui.available_width(), h), |ui| crate::panels::presets::show(app, ui));
                    });
                }
                egui::ScrollArea::vertical().id_salt("classic-left-scroll").auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if header(app, ui, t, c, "snapshots", "Snapshots", true)
                        && let Some(id) = id
                    {
                        panel_box(ui, c, |ui| crate::panels::right::body(app, ui, id, RightPanel::Versions));
                    }
                    if header(app, ui, t, c, "history", "History", true)
                        && let Some(id) = id
                    {
                        panel_box(ui, c, |ui| crate::panels::right::body(app, ui, id, RightPanel::Activity));
                    }
                });
            }
            _ => {
                // Catalog, Folders, Collections: the My Photos sidebar, with its own sections
                panel_box(ui, c, |ui| {
                    ui.allocate_ui(vec2(ui.available_width(), ui.available_height()), |ui| crate::panels::left::show(app, ui));
                });
            }
        }
    });
    match module {
        Module::Develop => foot_buttons(app, ui, t, c, ("Copy…", "dialog.copySettings"), ("Paste", "develop.paste")),
        _ => foot_buttons(app, ui, t, c, ("Import…", "file.addPhotos"), ("Export…", "dialog.export")),
    }
}

/// The active photo at Navigator size in its well, FIT · FILL · 100% under it.
fn navigator(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, _c: &Chrome) {
    let w = ui.available_width();
    egui::Frame::NONE.inner_margin(egui::Margin { left: 4, right: 4, top: 2, bottom: 6 }).show(ui, |ui| {
        let (r, _) = ui.allocate_exact_size(vec2(w - 8.0, ((w - 8.0) * 0.68).min(260.0)), Sense::hover());
        let p = ui.painter();
        p.rect(r, CornerRadius::same(2), rgb(0x303030), Stroke::new(1.0, rgb(0x262626)), StrokeKind::Inside);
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
                p.rect_stroke(fr.expand(1.0), 0.0, Stroke::new(1.0, rgb(0xd8d8d8)), StrokeKind::Outside);
            } else {
                p.rect_filled(area, 0.0, t.skeleton);
            }
        }
    });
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
        egui::ScrollArea::vertical().id_salt("classic-right-scroll").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if header(app, ui, t, c, "histogram", "Histogram", false) {
                panel_box(ui, c, |ui| edit::histogram(app, ui, id));
            }
            match module {
                Module::Develop => develop_panels(app, ui, t, c, id),
                _ => library_panels(app, ui, t, c, id),
            }
            ui.add_space(24.0);
        });
    });
    match module {
        Module::Develop => foot_buttons(app, ui, t, c, ("Previous", "develop.pastePrevious"), ("Reset", "develop.reset")),
        _ => foot_buttons(app, ui, t, c, ("Sync Metadata", "photo.pasteMetadata"), ("Sync Settings", "dialog.pasteSettings")),
    }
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
                .line_segment([pos2(sep.center().x, sep.top() + 4.0), pos2(sep.center().x, sep.bottom() - 4.0)], Stroke::new(1.0, rgb(0x3a3a3a)));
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
fn pill_button(ui: &mut egui::Ui, t: &Tokens, id: &str, label: &str, on: bool) -> egui::Response {
    let text = crate::i18n::tr(label);
    let font = t.font(11.5);
    let w = ui.painter().layout_no_wrap(text.to_string(), font.clone(), t.text).size().x + 24.0;
    let (r, resp) = ui.allocate_exact_size(vec2(w, 20.0), Sense::click());
    register(ui, format!("button:{id}"), r);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    let fill = if on {
        rgb(0x9a9a9a)
    } else if resp.is_pointer_button_down_on() {
        rgb(0x262626)
    } else if resp.hovered() {
        rgb(0x444444)
    } else {
        rgb(0x383838)
    };
    let p = ui.painter();
    p.rect(r, CornerRadius::same(10), fill, Stroke::new(1.0, if on { rgb(0x6e6e6e) } else { rgb(0x202020) }), StrokeKind::Inside);
    p.text(r.center(), Align2::CENTER_CENTER, text, font, if on { rgb(0x141414) } else { rgb(0xd4d4d4) });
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
                        ui.label(egui::RichText::new(crate::i18n::tr("Profile:")).font(t.font(11.5)).color(rgb(0x9a9a9a)));
                        let name = app.session.profile_info(&d.profile.id).map(|(name, _)| name).unwrap_or("Color");
                        let max = ui.available_width() - 28.0 - ui.spacing().item_spacing.x;
                        let r = crate::widgets::dropdown_within(
                            ui,
                            "profile",
                            crate::i18n::profile_label(&d.profile.id, name),
                            t.font(12.5),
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
                        if icon_button(ui, "wbPicker", Icon::Picker, vec2(26.0, 24.0), active, true, crate::i18n::tr("White Balance Selector (W)"))
                            .clicked()
                        {
                            if active {
                                app.ui.tool.clear();
                            } else if let Err(e) = app.run("tool.wbPicker", json!({})) {
                                app.toast(ui.ctx(), e);
                            }
                        }
                        ui.add_space(14.0);
                        ui.label(egui::RichText::new(crate::i18n::tr("WB:")).font(t.font(11.5)).color(rgb(0x9a9a9a)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(8.0);
                            let r = crate::widgets::dropdown(ui, "wbMode", crate::i18n::tr(d.wb.mode.label()), t.font(12.5), t.text_label);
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
                    edit::control(app, ui, d, "wb.temp", true);
                    edit::control(app, ui, d, "wb.tint", true);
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
                group_title(ui, t, "Tone");
                edit::hdr_row(app, ui, d, id);
                edit::control(app, ui, d, "light.exposure", true);
                edit::control(app, ui, d, "light.contrast", true);
                ui.add_space(8.0);
                for c2 in ["light.highlights", "light.shadows", "light.whites", "light.blacks"] {
                    edit::control(app, ui, d, c2, true);
                }
            });
            group_box(ui, |ui| {
                group_title(ui, t, "Presence");
                for c2 in ["effects.texture", "effects.clarity", "effects.dehaze"] {
                    edit::control(app, ui, d, c2, true);
                }
                ui.add_space(8.0);
                edit::control(app, ui, d, "color.vibrance", true);
                edit::control(app, ui, d, "color.saturation", true);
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
            group_title(ui, t, "Sharpening");
            for c2 in ["detail.sharpenAmount", "detail.sharpenRadius", "detail.sharpenDetail", "detail.sharpenMasking"] {
                edit::control(app, ui, d, c2, c2 == "detail.sharpenAmount" || d.detail.sharpen_amount > 0.0);
            }
            group_title(ui, t, "Denoise");
            let applicable = !matches!(app.session.denoise_photo_state(id), lightcraft_engine::denoise::PhotoState::NotApplicable);
            let on = d.enhance.denoise_enabled();
            crate::panels::denoise::detail_toggle(app, ui, id, on, applicable);
            edit::control(app, ui, d, "enhance.denoise", applicable && on);
            crate::panels::denoise::detail_status(app, ui, id, if on { d.enhance.denoise } else { 0.0 });
            group_title(ui, t, "Manual Noise Reduction");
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
                if ui.checkbox(&mut ca, egui::RichText::new(crate::i18n::tr("Remove Chromatic Aberration")).font(t.font(11.5))).changed() {
                    let _ = app.run("develop.merge", json!({"settings": {"optics": {"remove_ca": ca}}, "label": "Remove CA"}));
                }
                let mut lp = d.optics.lens_profile;
                if ui.checkbox(&mut lp, egui::RichText::new(crate::i18n::tr("Enable Profile Corrections")).font(t.font(11.5))).changed() {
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
                group_title(ui, t, "Amount");
                for c2 in ["optics.profileDistortion", "optics.profileVignetting"] {
                    edit::control(app, ui, d, c2, has_lens);
                }
            }
            group_title(ui, t, "Manual");
            for c2 in ["optics.distortion", "optics.vignetting"] {
                edit::control(app, ui, d, c2, true);
            }
            edit::control(app, ui, d, "optics.vignettingMidpoint", d.optics.vignetting != 0.0);
            group_title(ui, t, "Defringe");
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
            group_title(ui, t, "Post-Crop Vignetting");
            for c2 in ["vignette.amount", "vignette.midpoint", "vignette.feather", "vignette.roundness", "vignette.highlights"] {
                edit::control(app, ui, d, c2, c2 == "vignette.amount" || d.vignette.amount != 0.0);
            }
            group_title(ui, t, "Grain");
            for c2 in ["grain.amount", "grain.size", "grain.roughness"] {
                edit::control(app, ui, d, c2, c2 == "grain.amount" || d.grain.amount != 0.0);
            }
        });
    }
    if header(app, ui, t, c, "calibration", "Calibration", false) {
        panel_box(ui, c, |ui| {
            group_title(ui, t, "Shadows");
            edit::control(app, ui, d, "calibration.shadowsTint", true);
            for (title, k) in [("Red Primary", "red"), ("Green Primary", "green"), ("Blue Primary", "blue")] {
                group_title(ui, t, title);
                edit::control(app, ui, d, &format!("calibration.{k}Hue"), true);
                edit::control(app, ui, d, &format!("calibration.{k}Sat"), true);
            }
        });
    }
}

/// The top of Lightroom Classic's Healing panel: its name, then `Mode :` with one button per mode, the one in
/// use lit. A mode is always chosen, so a click or a stroke on the photo always makes a spot.
pub(crate) fn heal_header(app: &mut LightcraftApp, ui: &mut egui::Ui, interactive: bool, spots: usize) {
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 6, bottom: 4 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(crate::i18n::tr("Healing")).font(t.semibold(12.0)).color(rgb(0xd8d8d8)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let n = if spots == 1 { crate::i18n::tr("1 spot").to_string() } else { crate::i18n::tr_format!("{} spots", spots) };
                ui.label(egui::RichText::new(n).font(t.font(10.5)).color(t.text_dim));
            });
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            ui.label(egui::RichText::new(crate::i18n::tr("Mode :")).font(t.font(11.0)).color(t.text_label));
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

/// The row of tool icons under the histogram: Edit (the sliders), Crop, Remove, Red Eye, Masking.
fn tool_row(app: &mut LightcraftApp, ui: &mut egui::Ui, _c: &Chrome) {
    egui::Frame::NONE.inner_margin(egui::Margin { left: 4, right: 4, top: 2, bottom: 4 }).show(ui, |ui| {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        ui.painter().rect(r, CornerRadius::same(4), rgb(0x242424), Stroke::new(1.0, rgb(0x121212)), StrokeKind::Inside);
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
            // Lightroom marks the open tool with a dot under its icon, not a box
            if icon_button(&mut child, id, icon, cr.size(), false, has_photo, tip).clicked() && !on {
                let _ = app.run(&format!("panel.{id}"), json!({}));
            }
            if on {
                paint(ui.painter(), Rect::from_center_size(cr.center(), vec2(18.0, 18.0)), icon, rgb(0xf0f0f0));
                ui.painter().circle_filled(pos2(cr.center().x, r.bottom() - 4.0), 1.6, rgb(0xd0d0d0));
            }
        }
    });
}
