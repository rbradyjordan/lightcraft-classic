//! The Classic layout: Lightroom Classic's window, drawn over LightCraft's own panels.
//!
//! - The top bar is an identity plate on the left and the Module Picker on the right
//!   (Library · Develop · Map · Book · Slideshow · Print · Web). Library and Develop are
//!   LightCraft's views and panels under other names; Slideshow and Print run what LightCraft
//!   has; Map, Book and Web are shown greyed, as the modules this fork does not have.
//! - There is no vertical tool strip: the right panel starts with a row of tabs, the Develop
//!   module's tools (Edit · Crop · Remove · Masking · Red Eye) or the Library module's panels
//!   (Metadata · Keywords · Versions · History).
//!
//! Everything else (the left panel, the filmstrip, the toolbar under the photo, the dock) is
//! upstream's. `Settings → Interface → Classic Layout` (`view.classicLayout`) turns the layout
//! off, which gives upstream's window back.

use egui::{Align2, Rect, Sense, pos2, vec2};
use serde_json::json;

use crate::LightcraftApp;
use crate::state::{RightPanel, ViewMode};
use crate::theme::Tokens;
use crate::widgets::{register, text_button};

/// Whether the Classic layout is on.
pub fn on(app: &LightcraftApp) -> bool {
    app.ui.settings.classic_layout
}

/// Lightroom Classic's modules, as this fork maps them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Module {
    Library,
    Develop,
    Map,
    Book,
    Slideshow,
    Print,
    Web,
}

impl Module {
    pub const ALL: [Module; 7] = [Module::Library, Module::Develop, Module::Map, Module::Book, Module::Slideshow, Module::Print, Module::Web];

    pub fn label(self) -> &'static str {
        match self {
            Module::Library => "Library",
            Module::Develop => "Develop",
            Module::Map => "Map",
            Module::Book => "Book",
            Module::Slideshow => "Slideshow",
            Module::Print => "Print",
            Module::Web => "Web",
        }
    }

    /// Modules this fork has something for.
    pub fn available(self) -> bool {
        matches!(self, Module::Library | Module::Develop | Module::Slideshow | Module::Print)
    }
}

/// The module the window is in: Develop is the loupe with a develop tool open; everything
/// else is Library (Slideshow and Print open their own windows and dialogs).
pub fn current(app: &LightcraftApp) -> Module {
    if app.ui.view == ViewMode::Detail && app.ui.right.is_edit_tool() { Module::Develop } else { Module::Library }
}

/// Go to `module`: the commands Lightroom Classic's keys would run (`G` / `D`, Slideshow, Print).
pub fn switch(app: &mut LightcraftApp, module: Module) {
    match module {
        Module::Library => {
            if app.ui.view == ViewMode::Detail && !matches!(app.ui.view, ViewMode::PhotoGrid | ViewMode::SquareGrid) {
                let _ = app.run("view.gridToggle", json!({}));
            }
            if app.ui.right.is_edit_tool() {
                let _ = app.run("panel.info", json!({}));
            }
        }
        Module::Develop => {
            if app.ui.view != ViewMode::Detail {
                let _ = app.run("view.detail", json!({}));
            }
            if !app.ui.right.is_edit_tool() {
                let _ = app.run("panel.edit", json!({}));
            }
        }
        Module::Slideshow => {
            let _ = app.run("view.slideshow", json!({}));
        }
        Module::Print => {
            let _ = app.run("dialog.print", json!({}));
        }
        Module::Map | Module::Book | Module::Web => {}
    }
}

/// The top bar: identity plate, back / forward, the Module Picker, and upstream's utility icons.
pub fn topbar(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let left = match (app.integrated_titlebar, app.window_is_fullscreen) {
        (true, false) => 78,
        (true, true) => 16,
        (false, _) => 10,
    };
    let sheet = app.integrated_titlebar && !app.window_is_fullscreen && app.ui.dialog.is_some();
    let slot = sheet.then(|| ui.ctx().layer_painter(ui.layer_id()).add(egui::Shape::Noop));
    let fill = if sheet { egui::Color32::TRANSPARENT } else { t.chrome };
    let panel = egui::Panel::top("top_bar")
        .exact_size(t.top_bar_h)
        .frame(egui::Frame::NONE.fill(fill).inner_margin(egui::Margin { left, right: 12, top: 0, bottom: 0 }))
        .show(ui, |ui| {
            crate::widgets::announce_region(ui, egui::accesskit::Role::Toolbar, crate::i18n::tr("Top bar"));
            let full = ui.max_rect();
            let bar = Rect::from_min_max(pos2(full.left() - left as f32, full.top()), pos2(full.right() + 12.0, full.bottom()));
            if app.integrated_titlebar {
                crate::panels::topbar::window_handle(ui, bar);
            }
            // left: sidebar, back / forward, the in-window menus where there is no native bar, the plate
            let plate_right = ui
                .horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if crate::widgets::icon_button(
                        ui,
                        "sidebar",
                        crate::icons::Icon::Sidebar,
                        vec2(30.0, 30.0),
                        app.ui.left_panel,
                        true,
                        crate::i18n::tr("Show/hide My Photos panel"),
                    )
                    .clicked()
                    {
                        let _ = app.run("view.leftPanel", json!({}));
                    }
                    ui.add_space(8.0);
                    if crate::widgets::icon_button(ui, "back", crate::icons::Icon::Back, vec2(30.0, 30.0), false, true, crate::i18n::tr("Back")).clicked() {
                        let _ = app.run("view.back", json!({}));
                    }
                    crate::widgets::icon_button(ui, "forward", crate::icons::Icon::Forward, vec2(30.0, 30.0), false, false, crate::i18n::tr("Forward"));
                    if !app.native_menu {
                        ui.add_space(10.0);
                        let room = (full.width() * 0.4 - ui.cursor().left()).max(120.0);
                        crate::menubar::show_in_window(app, ui, room);
                    }
                    ui.add_space(14.0);
                    identity_plate(ui, &t);
                })
                .response
                .rect
                .right();
            // right: upstream's utility icons, then the Module Picker to their left
            let x = crate::panels::topbar::right_icons(app, ui, &t, full);
            crate::panels::topbar::appearance_button(app, ui, &t, full, x);
            let picker_right = x - 14.0 - 34.0;
            module_picker(app, ui, &t, full, plate_right + 24.0, picker_right);
        });
    if let Some(slot) = slot {
        ui.ctx().layer_painter(ui.layer_id()).set(slot, egui::Shape::rect_filled(panel.response.rect, 0.0, t.chrome));
    }
}

/// The identity plate: the product's name, as Lightroom Classic's text plate.
fn identity_plate(ui: &mut egui::Ui, t: &Tokens) {
    let (r, _) = ui.allocate_exact_size(vec2(150.0, 30.0), Sense::hover());
    register(ui, "label:identityPlate", r);
    let p = ui.painter();
    p.text(pos2(r.left(), r.center().y + 1.0), Align2::LEFT_CENTER, "LightCraft", t.semibold(15.0), t.text);
    let w = p.layout_no_wrap("LightCraft".into(), t.semibold(15.0), t.text).size().x;
    p.text(pos2(r.left() + w + 5.0, r.center().y + 1.0), Align2::LEFT_CENTER, "Classic", t.font(15.0), t.text_dim);
}

/// The Module Picker: the active module bright, the others dim, the ones this fork lacks fainter
/// still. Right-aligned at `right`, never past `left`.
fn module_picker(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, full: Rect, left: f32, right: f32) {
    let font = t.semibold(14.0);
    let gap = 14.0;
    let widths: Vec<f32> = Module::ALL.iter().map(|m| ui.painter().layout_no_wrap(crate::i18n::tr(m.label()).into(), font.clone(), t.text).size().x).collect();
    let total: f32 = widths.iter().sum::<f32>() + gap * (Module::ALL.len() as f32 - 1.0);
    // a narrow window shows the modules that fit, from the left
    let mut x = (right - total).max(left);
    let now = current(app);
    for (m, w) in Module::ALL.iter().zip(widths) {
        if x + w > right {
            break;
        }
        let r = Rect::from_min_max(pos2(x, full.top()), pos2(x + w, full.bottom()));
        let resp = ui.interact(r, egui::Id::unique(("module", m.label())), if m.available() { Sense::click() } else { Sense::hover() });
        register(ui, format!("module:{}", m.label()), r);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, m.available(), *m == now, crate::i18n::tr(m.label())));
        let color = if *m == now {
            t.text
        } else if !m.available() {
            t.text_disabled
        } else if resp.hovered() {
            t.text
        } else {
            t.text_dim
        };
        ui.painter().text(pos2(x, full.center().y + 1.0), Align2::LEFT_CENTER, crate::i18n::tr(m.label()), font.clone(), color);
        if !m.available() {
            resp.on_hover_text(crate::i18n::tr("Not in LightCraft Classic"));
        } else if resp.clicked() {
            switch(app, *m);
        }
        x += w + gap;
    }
}

/// The row of tabs at the top of the right panel, in place of the vertical tool strip.
pub fn tabs(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let has_photo = app.session.active().is_some();
    let develop: &[(&str, &str, RightPanel)] = &[
        ("edit", "Edit", RightPanel::Edit),
        ("crop", "Crop", RightPanel::Crop),
        ("remove", "Remove", RightPanel::Remove),
        ("masking", "Masking", RightPanel::Masking),
        ("redeye", "Red Eye", RightPanel::RedEye),
    ];
    let library: &[(&str, &str, RightPanel)] = &[
        ("info", "Metadata", RightPanel::Info),
        ("keywords", "Keywords", RightPanel::Keywords),
        ("versions", "Versions", RightPanel::Versions),
        ("activity", "History", RightPanel::Activity),
    ];
    let row = if current(app) == Module::Develop { develop } else { library };
    let (bg, _) = ui.allocate_exact_size(vec2(ui.available_width(), 0.0), Sense::hover());
    ui.painter().rect_filled(Rect::from_min_size(bg.min, vec2(bg.width(), 38.0)), 0.0, t.chrome);
    egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 10, top: 7, bottom: 7 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (id, label, panel) in row {
                let on = app.ui.right == *panel || (*panel == RightPanel::Edit && app.ui.right == RightPanel::Profiles);
                let resp = text_button(ui, &format!("tab-{id}"), label, on);
                if resp.clicked() && (has_photo || *panel == RightPanel::Keywords || *panel == RightPanel::Activity) {
                    let _ = app.run(&format!("panel.{id}"), json!({}));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if text_button(ui, "tab-presets", "Presets", app.ui.presets).clicked() {
                    let _ = app.run("panel.presets", json!({}));
                }
            });
        });
    });
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(line, 0.0, t.divider);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;

    #[test]
    fn develop_is_the_loupe_with_a_tool_and_library_everything_else() {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default());
        app.ui.settings.classic_layout = true;
        assert_eq!(current(&app), Module::Library);
        switch(&mut app, Module::Develop);
        assert_eq!(app.ui.view, ViewMode::Detail);
        assert!(app.ui.right.is_edit_tool());
        assert_eq!(current(&app), Module::Develop);
        switch(&mut app, Module::Library);
        assert_eq!(current(&app), Module::Library);
        assert!(!app.ui.right.is_edit_tool());
    }
}
