//! Lightroom Classic's Library module, drawn at its own sizes: the Catalog, Folders and Collections panels of the
//! left group (20-pt rows, a light bar on the chosen one), the Library Filter bar over the grid, the grid's flush
//! bevelled cells with their large index numbers, and the toolbar (view keys, Sort, Thumbnails).
//!
//! Measured on Brady's capture of Lightroom Classic 15 (Dec 12 2026, 1512 pt wide): rows 20 pt, the chosen row
//! #d8d8d8 to #bebebe with black type, other type #e1e1e1; filter bar 26 pt, #676767; cells #929292, the active
//! one #cbcbcb, a dark line and a light one between cells; toolbar 41 pt.

use super::{json, Rect, Color32, pos2, Stroke, vec2, CornerRadius, StrokeKind, Tokens, Sense, register, rgb, Align2, text_shadowed, LightcraftApp, Chrome, rail_scroll, header, shown, HEADER_H, end_sliding, note_scroll, lrc, TOOLBAR_H, ViewMode};
use lightcraft_catalog::{AlbumId, FolderNode, SortKey};
use lightcraft_engine::{LibrarySource, SelectionState};

const ROW_H: f32 = 20.0;

#[derive(Clone, Copy, PartialEq)]
enum Glyph {
    None,
    Folder,
    Album,
    Smart,
    Set,
}

struct Row<'a> {
    id: String,
    depth: usize,
    /// `Some(open)` when the row has rows under it
    open: Option<bool>,
    glyph: Glyph,
    name: &'a str,
    count: Option<usize>,
    selected: bool,
    enabled: bool,
}

struct Hit {
    clicked: bool,
    toggled: bool,
}

fn vertical(p: &egui::Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(r.left_top(), top);
    mesh.colored_vertex(r.right_top(), top);
    mesh.colored_vertex(r.right_bottom(), bottom);
    mesh.colored_vertex(r.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(mesh));
}

fn triangle(p: &egui::Painter, c: egui::Pos2, open: bool, ink: Color32) {
    let s = 3.5;
    let pts = if open {
        vec![pos2(c.x - s, c.y - s * 0.6), pos2(c.x + s, c.y - s * 0.6), pos2(c.x, c.y + s * 0.8)]
    } else {
        vec![pos2(c.x - s * 0.6, c.y - s), pos2(c.x - s * 0.6, c.y + s), pos2(c.x + s * 0.8, c.y)]
    };
    p.add(egui::Shape::convex_polygon(pts, ink, Stroke::NONE));
}

fn glyph(p: &egui::Painter, kind: Glyph, c: egui::Pos2, ink: Color32) {
    let line = Stroke::new(1.0, ink);
    match kind {
        Glyph::None => {}
        Glyph::Folder => {
            let body = Rect::from_center_size(c + vec2(0.0, 1.0), vec2(13.0, 8.0));
            p.rect(body, CornerRadius::same(1), Color32::TRANSPARENT, line, StrokeKind::Inside);
            p.rect_filled(Rect::from_min_size(pos2(body.left(), body.top() - 2.0), vec2(5.5, 2.5)), 0.5, ink);
        }
        Glyph::Album | Glyph::Smart => {}
        Glyph::Set => {
            let body = Rect::from_center_size(c + vec2(0.0, 0.5), vec2(13.0, 9.0));
            p.rect(body, CornerRadius::same(1), Color32::TRANSPARENT, line, StrokeKind::Inside);
            p.line_segment([pos2(body.left() + 1.0, body.top() + 3.0), pos2(body.right() - 1.0, body.top() + 3.0)], line);
        }
    }
}

/// One row of a Library list.
fn row(ui: &mut egui::Ui, t: &Tokens, r: &Row) -> Hit {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    register(ui, format!("classic:{}", r.id), rect);
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    // the chosen row's bar fades in and out instead of switching
    let lit = ui.ctx().animate_bool_with_time(resp.id.with("lit"), r.selected, 0.10);
    let warm = ui.ctx().animate_bool_with_time(resp.id.with("warm"), resp.hovered() && r.enabled && !r.selected, 0.10);
    if lit > 0.0 {
        let a = |v: u8| Color32::from_gray(v).gamma_multiply(lit);
        vertical(&p, Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 1.0)), a(0xd8), a(0xbe));
    } else if warm > 0.0 {
        p.rect_filled(rect, 0.0, Color32::from_white_alpha((14.0 * warm) as u8));
    }
    let dark = r.selected && lit > 0.5;
    let ink = if dark {
        rgb(0x0a0a0a)
    } else if r.enabled {
        rgb(0xe1e1e1)
    } else {
        rgb(0x9c9c9c)
    };
    let cy = rect.center().y;
    let mut x = rect.left() + 9.0 + r.depth as f32 * 14.0;
    let mut toggled = false;
    if let Some(open) = r.open {
        triangle(&p, pos2(x + 3.0, cy), open, if dark { rgb(0x2a2a2a) } else { rgb(0xa8a8a8) });
        let zone = Rect::from_min_max(pos2(x - 6.0, rect.top()), pos2(x + 12.0, rect.bottom()));
        toggled = resp.clicked() && resp.interact_pointer_pos().is_some_and(|at| zone.contains(at));
    }
    x += 14.0;
    if r.glyph != Glyph::None {
        glyph_on(&p, r.glyph, pos2(x + 7.0, cy), if dark { rgb(0x2a2a2a) } else { rgb(0xb4b4b4) }, dark);
        x += 21.0;
    }
    let count = r.count.map(|n| n.to_string());
    let count_w = count.as_ref().map_or(0.0, |c| p.layout_no_wrap(c.clone(), t.font(10.5), ink).size().x + 10.0);
    let names = p.with_clip_rect(Rect::from_min_max(rect.min, pos2(rect.right() - 8.0 - count_w, rect.bottom())).intersect(ui.clip_rect()));
    if dark {
        names.text(pos2(x, cy), Align2::LEFT_CENTER, r.name, t.font(11.0), ink);
    } else {
        text_shadowed(&names, pos2(x, cy), Align2::LEFT_CENTER, r.name, t.font(11.0), ink);
    }
    if let Some(c) = count {
        let col = if dark { rgb(0x1a1a1a) } else { rgb(0xb4b4b4) };
        p.text(pos2(rect.right() - 9.0, cy), Align2::RIGHT_CENTER, c, t.font(10.5), col);
    }
    let name = r.name.to_string();
    crate::widgets::announce(&resp, name);
    Hit { clicked: resp.clicked() && !toggled, toggled }
}

/// The row glyph; an album's front sheet is filled with what is behind it.
fn glyph_on(p: &egui::Painter, kind: Glyph, c: egui::Pos2, ink: Color32, on_bar: bool) {
    let line = Stroke::new(1.0, ink);
    match kind {
        Glyph::Album | Glyph::Smart => {
            let back = Rect::from_center_size(c + vec2(1.5, -1.5), vec2(10.0, 8.0));
            let front = Rect::from_center_size(c + vec2(-1.0, 1.0), vec2(10.0, 8.0));
            p.rect(back, CornerRadius::ZERO, Color32::TRANSPARENT, line, StrokeKind::Inside);
            p.rect(front, CornerRadius::ZERO, if on_bar { rgb(0xcbcbcb) } else { rgb(0x505050) }, line, StrokeKind::Inside);
            if kind == Glyph::Smart {
                p.circle_filled(front.center(), 1.6, ink);
            }
        }
        other => glyph(p, other, c, ink),
    }
}

fn open_state(ui: &egui::Ui, key: egui::Id, default: bool) -> bool {
    ui.data_mut(|d| *d.get_persisted_mut_or_insert_with(key, || default))
}

fn set_open(ui: &egui::Ui, key: egui::Id, open: bool) {
    ui.data_mut(|d| d.insert_persisted(key, open));
}

// ------------------------------------------------------------------------------ left group

/// Catalog, Folders, Collections under the Navigator.
pub(super) fn left_panels(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome) {
    let out = rail_scroll(ui, "left", "classic-library-left").show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if header(app, ui, t, c, "catalog", "Catalog", true) {
            list_box(ui, c, |ui| catalog(app, ui, t));
        }
        if header(app, ui, t, c, "folders", "Folders", true) {
            list_box(ui, c, |ui| folders(app, ui, t));
        }
        let top = ui.cursor().min;
        let open = header(app, ui, t, c, "collections", "Collections", true);
        if shown(ui.ctx(), "collections") {
            new_collection(app, ui, Rect::from_min_size(top, vec2(ui.available_width(), HEADER_H)));
        }
        if open {
            list_box(ui, c, |ui| collections(app, ui, t));
        }
        end_sliding(ui);
    });
    note_scroll(ui, "left", &out);
}

/// A list's box: Lightroom's panel body with the rows edge to edge in it.
pub(super) fn list_box(ui: &mut egui::Ui, c: &Chrome, add: impl FnOnce(&mut egui::Ui)) {
    let made = egui::Frame::NONE.fill(c.box_fill).stroke(Stroke::new(1.0, c.box_edge)).inner_margin(egui::Margin { left: 1, right: 1, top: 3, bottom: 4 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
    let b = made.response.rect.shrink(1.0);
    ui.painter().line_segment([pos2(b.left(), b.top() + 0.5), pos2(b.right(), b.top() + 0.5)], Stroke::new(1.0, rgb(0x626262)));
}

/// The "+" on the Collections header.
pub(super) fn new_collection(app: &mut LightcraftApp, ui: &mut egui::Ui, hr: Rect) {
    let r = Rect::from_center_size(pos2(hr.right() - 16.0, hr.center().y), vec2(20.0, 20.0));
    let resp = ui.interact(r, egui::Id::unique("classic-new-collection"), Sense::click()).on_hover_text(crate::i18n::tr("New Collection"));
    register(ui, "classic:new-collection", r);
    let ink = if resp.hovered() { rgb(0xe8e8e8) } else { rgb(0xa8a8a8) };
    let c = r.center();
    ui.painter().line_segment([pos2(c.x - 4.5, c.y), pos2(c.x + 4.5, c.y)], Stroke::new(1.2, ink));
    ui.painter().line_segment([pos2(c.x, c.y - 4.5), pos2(c.x, c.y + 4.5)], Stroke::new(1.2, ink));
    if resp.clicked() {
        match app.run("album.create", json!({"name": crate::i18n::tr("Untitled Collection")})) {
            Ok(_) => {}
            Err(e) => app.toast(ui.ctx(), e),
        }
    }
}

fn catalog(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let counts = app.caches.counts(&app.session.catalog);
    let src = app.session.source;
    let quick = app.session.catalog.quick_collection();
    let quick_n = quick.map(|q| app.session.catalog.album_count(q));
    let mut pick: Option<serde_json::Value> = None;
    let mut line = |ui: &mut egui::Ui, id: &str, name: &str, count: Option<usize>, selected: bool, to: serde_json::Value| {
        let name = crate::i18n::tr(name);
        let r = Row { id: format!("catalog:{id}"), depth: 0, open: None, glyph: Glyph::None, name, count, selected, enabled: true };
        if row(ui, t, &r).clicked {
            pick = Some(to);
        }
    };
    line(ui, "all", "All Photographs", Some(counts.total), src == LibrarySource::All, json!({"kind": "all"}));
    // always there, as Lightroom's is (made when first shown); "+" while it is the target collection
    let quick_target = app.session.target_album.is_none_or(|t| Some(t) == quick);
    let quick_name = if quick_target { "Quick Collection +" } else { "Quick Collection" };
    line(ui, "quick", quick_name, Some(quick_n.unwrap_or(0)), quick.is_some_and(|q| src == LibrarySource::Album(q)), json!({"showQuick": true}));
    line(ui, "previous", "Previous Import", None, src == LibrarySource::RecentlyAdded, json!({"kind": "recentlyAdded"}));
    line(ui, "picks", "Picks", Some(counts.picks), src == LibrarySource::Picks, json!({"kind": "picks"}));
    if src == LibrarySource::Missing {
        line(ui, "missing", "Missing Photographs", None, true, json!({"kind": "missing"}));
    }
    if counts.deleted > 0 || src == LibrarySource::RecentlyDeleted {
        line(ui, "deleted", "Recently Deleted", Some(counts.deleted), src == LibrarySource::RecentlyDeleted, json!({"kind": "recentlyDeleted"}));
    }
    if let Some(to) = pick {
        let _ = if to["showQuick"] == true { app.run("album.showQuick", json!({})) } else { app.run("library.source", to) };
    }
}

fn folders(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let tree = app.caches.folder_tree(&app.session.catalog);
    let chosen = app.session.library_folder.clone().filter(|_| app.session.source == LibrarySource::LibraryFolder);
    if tree.is_empty() {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
        ui.painter().text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr("No folders yet"), t.font(10.5), rgb(0x9c9c9c));
        return;
    }
    let mut pick = None;
    for n in tree.iter() {
        folder_node(ui, t, n, 0, chosen.as_deref(), &mut pick);
    }
    if let Some(path) = pick {
        let _ = app.run("library.source", json!({"kind": "libraryFolder", "path": path}));
    }
}

fn holds(node: &FolderNode, chosen: Option<&str>) -> bool {
    chosen.is_some_and(|c| c != node.path && c.starts_with(node.path.as_str()))
}

fn folder_node(ui: &mut egui::Ui, t: &Tokens, n: &FolderNode, depth: usize, chosen: Option<&str>, pick: &mut Option<String>) {
    let key = egui::Id::unique(("classic-folder-open", n.path.clone()));
    if n.volume {
        // a disk: Lightroom's bar with its light, its name and the photos on it
        let open = open_state(ui, key, true);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
        let bar = rect.shrink2(vec2(4.0, 2.0));
        let p = ui.painter();
        p.rect_filled(bar, 3.0, rgb(0x2a2a2a));
        vertical(p, bar.shrink(1.0), rgb(0x4c4c4c), rgb(0x3e3e3e));
        p.rect_filled(Rect::from_center_size(pos2(bar.left() + 9.0, bar.center().y), vec2(3.0, 8.0)), 1.0, rgb(0x5fcf4e));
        text_shadowed(p, pos2(bar.left() + 20.0, bar.center().y), Align2::LEFT_CENTER, &n.name, t.font(11.0), rgb(0xd8d8d8));
        triangle(p, pos2(bar.right() - 11.0, bar.center().y), open, rgb(0xd0d0d0));
        p.text(pos2(bar.right() - 24.0, bar.center().y), Align2::RIGHT_CENTER, n.count.to_string(), t.font(9.5), rgb(0xa8a8a8));
        register(ui, format!("classic:volume:{}", n.path), rect);
        if resp.clicked() {
            set_open(ui, key, !open);
        }
        if open {
            for child in &n.children {
                folder_node(ui, t, child, depth, chosen, pick);
            }
        }
        return;
    }
    let has_children = !n.children.is_empty();
    let open = has_children && (open_state(ui, key, false) || holds(n, chosen));
    let r = Row {
        id: format!("folder:{}", n.path),
        depth,
        open: has_children.then_some(open),
        glyph: Glyph::Folder,
        name: &n.name,
        count: Some(n.count),
        selected: chosen == Some(n.path.as_str()),
        enabled: true,
    };
    let hit = row(ui, t, &r);
    if hit.toggled {
        set_open(ui, key, !open);
    }
    if hit.clicked {
        if n.selectable {
            *pick = Some(n.path.clone());
        } else if has_children {
            set_open(ui, key, !open);
        }
    }
    if open && depth < 24 {
        for child in &n.children {
            folder_node(ui, t, child, depth + 1, chosen, pick);
        }
    }
}

struct AlbumRow {
    id: AlbumId,
    parent: Option<AlbumId>,
    name: String,
    set: bool,
    smart: bool,
}

pub(super) fn collections(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let now = (app.session.clock)();
    let counts = app.caches.album_counts(&app.session.catalog, app.session.library_generation(), &now, ui.ctx());
    let all: Vec<AlbumRow> = app
        .session
        .catalog
        .albums()
        .filter(|a| !a.quick)
        .map(|a| AlbumRow { id: a.id, parent: a.parent, name: a.name.clone(), set: a.folder, smart: a.smart.is_some() })
        .collect();
    if all.is_empty() {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
        ui.painter().text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr("No collections yet"), t.font(10.5), rgb(0x9c9c9c));
        return;
    }
    let src = app.session.source;
    let mut pick = None;
    album_level(ui, t, &all, None, 0, &counts, src, &mut pick);
    if let Some(id) = pick {
        let _ = app.run("library.source", json!({"kind": "album", "id": id}));
    }
}

#[allow(clippy::too_many_arguments)]
fn album_level(
    ui: &mut egui::Ui,
    t: &Tokens,
    all: &[AlbumRow],
    parent: Option<AlbumId>,
    depth: usize,
    counts: &std::collections::HashMap<AlbumId, usize>,
    src: LibrarySource,
    pick: &mut Option<u64>,
) {
    for a in all.iter().filter(|a| a.parent == parent) {
        let key = egui::Id::unique(("classic-collection-open", a.id.0));
        let open = a.set && open_state(ui, key, depth == 0);
        let r = Row {
            id: format!("collection:{}", a.id.0),
            depth,
            open: a.set.then_some(open),
            glyph: if a.set {
                Glyph::Set
            } else if a.smart {
                Glyph::Smart
            } else {
                Glyph::Album
            },
            name: &a.name,
            count: if a.set { None } else { counts.get(&a.id).copied() },
            selected: src == LibrarySource::Album(a.id),
            enabled: true,
        };
        let hit = row(ui, t, &r);
        if a.set && (hit.toggled || hit.clicked) {
            set_open(ui, key, !open);
        } else if hit.clicked {
            *pick = Some(a.id.0);
        }
        if open && depth < 24 {
            album_level(ui, t, all, Some(a.id), depth + 1, counts, src, pick);
        }
    }
}

// ------------------------------------------------------------------------------ filter bar

/// "Library Filter :" over the grid: Text | Attribute | Metadata | None, and what the filter is on the right.
pub(crate) fn filter_bar(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let p = ui.painter();
    vertical(p, r, rgb(0x5a5a5a), rgb(0x676767));
    vertical(p, Rect::from_min_max(pos2(r.left(), r.top() + 8.0), r.max), rgb(0x6c6c6c), rgb(0x676767));
    p.line_segment([pos2(r.left(), r.bottom() - 0.5), pos2(r.right(), r.bottom() - 0.5)], Stroke::new(1.0, rgb(0x000000)));
    text_shadowed(p, pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Library Filter :"), t.font(13.0), rgb(0xbcbcbc));
    let filtered = !lightcraft_engine::filter_chips(&app.session.filter, &app.session.catalog).is_empty();
    let current = if app.ui.filter_bar { "Attribute" } else { "None" };
    let names = ["Text", "Attribute", "Metadata", "None"];
    let font = t.font(10.5);
    let widths: Vec<f32> = names.iter().map(|n| p.layout_no_wrap(crate::i18n::tr(n).to_string(), font.clone(), Color32::WHITE).size().x).collect();
    let gap = 28.0;
    let total: f32 = widths.iter().sum::<f32>() + gap * (names.len() - 1) as f32;
    let mut x = (r.center().x + 90.0 - total * 0.5).max(r.left() + 150.0);
    for (i, name) in names.iter().enumerate() {
        let hit = Rect::from_min_max(pos2(x - 8.0, r.top()), pos2(x + widths[i] + 8.0, r.bottom()));
        let resp = ui.interact(hit, egui::Id::unique(("classic-filter", *name)), Sense::click());
        register(ui, format!("classic:filter:{name}"), hit);
        let on = *name == current;
        let warm = ui.ctx().animate_bool_with_time(resp.id.with("warm"), resp.hovered() || on, 0.10);
        let grey = (0xb0 as f32 + (0xff - 0xb0) as f32 * warm) as u8;
        text_shadowed(ui.painter(), pos2(x, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr(name), font.clone(), Color32::from_gray(grey));
        if resp.clicked() {
            if *name == "None" {
                app.ui.filter_bar = false;
                if filtered {
                    let _ = app.run("library.clearFilter", json!({}));
                }
            } else {
                app.ui.filter_bar = true;
            }
        }
        x += widths[i];
        if i + 1 < names.len() {
            // Lightroom's dotted divider
            for k in 0..4 {
                ui.painter().circle_filled(pos2(x + gap * 0.5, r.center().y - 4.5 + k as f32 * 3.0), 0.6, rgb(0x3c3c3c));
            }
        }
        x += gap;
    }
    let state = if filtered { "Custom Filter" } else { "Filters Off" };
    let p = ui.painter();
    text_shadowed(p, pos2(r.right() - 36.0, r.center().y), Align2::RIGHT_CENTER, crate::i18n::tr(state), t.font(10.5), rgb(0xb4b4b4));
    if !lrc::paint(p, "filter_unlock", pos2(r.right() - 16.0, r.center().y), 1.0) {
        let c = pos2(r.right() - 16.0, r.center().y + 1.0);
        p.rect_filled(Rect::from_center_size(c + vec2(0.0, 2.0), vec2(9.0, 7.0)), 1.0, rgb(0xb8a060));
        p.circle_stroke(c + vec2(2.0, -3.0), 3.0, Stroke::new(1.2, rgb(0xb8a060)));
    }
}

// ------------------------------------------------------------------------------ grid cells

/// Lightroom's grid cell under a thumbnail: a flat grey tile, lighter when it is selected, its index large and
/// faint in the corner, a dark line and a light one where it meets its neighbours. Returns where the photo goes.
pub(crate) fn grid_cell(p: &egui::Painter, t: &Tokens, r: Rect, index: usize, state: SelectionState, open_stack: bool) -> Rect {
    // (the photos of an open stack sit on a darker tile, so the stack reads as one group)
    let bg: u8 = match (state, open_stack) {
        (SelectionState::Active, false) => 0xcb,
        (SelectionState::Selected, false) => 0xb0,
        (SelectionState::NotSelected, false) => 0x92,
        (SelectionState::Active, true) => 0xb9,
        (SelectionState::Selected, true) => 0x9a,
        (SelectionState::NotSelected, true) => 0x6c,
    };
    let cell = p.with_clip_rect(r.intersect(p.clip_rect()));
    cell.rect_filled(r, 0.0, Color32::from_gray(bg));
    let size = (r.width() * 0.285).clamp(16.0, 110.0);
    cell.text(pos2(r.left() - size * 0.02, r.top() - size * 0.10), Align2::LEFT_TOP, (index + 1).to_string(), t.semibold(size), Color32::from_gray(bg.saturating_add(13)));
    cell.line_segment([pos2(r.right() - 0.5, r.top()), pos2(r.right() - 0.5, r.bottom())], Stroke::new(1.0, rgb(0x454545)));
    cell.line_segment([pos2(r.left(), r.bottom() - 0.5), pos2(r.right(), r.bottom() - 0.5)], Stroke::new(1.0, rgb(0x454545)));
    let light = Color32::from_gray(bg.saturating_add(14));
    cell.line_segment([pos2(r.left() + 0.5, r.top()), pos2(r.left() + 0.5, r.bottom() - 1.0)], Stroke::new(1.0, light));
    cell.line_segment([pos2(r.left(), r.top() + 0.5), pos2(r.right() - 1.0, r.top() + 0.5)], Stroke::new(1.0, light));
    let w = r.width();
    Rect::from_min_max(r.min + vec2((w * 0.058).max(5.0), (w * 0.076).max(6.0)), r.max - vec2((w * 0.058).max(5.0), (w * 0.066).max(6.0)))
}

/// The line round a thumbnail in its cell: black, and for a selected photo Lightroom's light frame outside it.
pub(crate) fn grid_thumb_frame(p: &egui::Painter, photo: Rect, state: SelectionState) {
    p.rect_stroke(photo.expand(0.5), 0.0, Stroke::new(1.0, rgb(0x0a0a0a)), StrokeKind::Outside);
    if state != SelectionState::NotSelected {
        p.rect_stroke(photo.expand(1.5), 0.0, Stroke::new(2.0, rgb(0xe4e4e4)), StrokeKind::Outside);
        p.rect_stroke(photo.expand(3.5), 0.0, Stroke::new(1.0, rgb(0x101010)), StrokeKind::Outside);
    }
}

// ------------------------------------------------------------------------------ toolbar

fn sort_name(key: SortKey) -> &'static str {
    match key {
        SortKey::CaptureDate => "Capture Time",
        SortKey::ImportDate => "Added Order",
        SortKey::EditDate => "Edit Time",
        SortKey::FileName => "File Name",
        SortKey::Rating => "Rating",
        SortKey::FileSize => "File Size",
        SortKey::Random => "Random",
        // (Lightroom Classic's names: Pick, and User Order for the order set by hand in a collection)
        SortKey::Flag => "Pick",
        SortKey::Custom => "User Order",
    }
}

/// One of the toolbar's view keys.
fn key(ui: &mut egui::Ui, r: Rect, id: &str, on: bool, tip: &str, draw: &dyn Fn(&egui::Painter, Rect, Color32)) -> bool {
    let resp = ui.interact(r, egui::Id::unique(("classic-lib-key", id.to_owned())), Sense::click()).on_hover_text(crate::i18n::tr(tip));
    register(ui, format!("classic:view:{id}"), r);
    let face = if on {
        "toolbar_button_sm_down"
    } else if resp.hovered() {
        "toolbar_button_sm_over"
    } else {
        "toolbar_button_sm"
    };
    let ink = if on || (lrc::present() && resp.hovered()) {
        rgb(0x2a2a2a)
    } else if resp.hovered() {
        rgb(0xc8c8c8)
    } else {
        rgb(0xa0a0a0)
    };
    if !lrc::paint_nine_within(ui.painter(), face, r, [4.0, 4.0, 4.0, 4.0], [7.0, 9.0, 7.0, 9.0]) {
        let (top, bottom) = if on {
            (rgb(0xd4d4d4), rgb(0xb4b4b4))
        } else if resp.hovered() {
            (rgb(0x6c6c6c), rgb(0x5a5a5a))
        } else {
            (rgb(0x626262), rgb(0x505050))
        };
        vertical(ui.painter(), r, top, bottom);
        ui.painter().rect_stroke(r, 2.0, Stroke::new(1.0, rgb(0x262626)), StrokeKind::Inside);
    }
    draw(ui.painter(), r, ink);
    resp.clicked()
}

/// Library's toolbar: Grid · Loupe · Compare · Survey · People, Sort, and Thumbnails on the right.
pub(super) fn toolbar(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, c: &Chrome) {
    egui::Panel::bottom("classic_lib_toolbar").exact_size(TOOLBAR_H).frame(egui::Frame::NONE.fill(c.toolbar)).show(ui, |ui| {
        crate::widgets::announce_region(ui, egui::accesskit::Role::Toolbar, crate::i18n::tr("Toolbar"));
        let bar = ui.max_rect();
        let p = ui.painter();
        vertical(p, bar, rgb(0x4b4b4b), rgb(0x585858));
        p.line_segment([pos2(bar.left(), bar.top() + 0.5), pos2(bar.right(), bar.top() + 0.5)], Stroke::new(1.0, rgb(0x000000)));
        p.line_segment([pos2(bar.left(), bar.top() + 1.5), pos2(bar.right(), bar.top() + 1.5)], Stroke::new(1.0, rgb(0x646464)));
        let cy = bar.center().y + 1.0;
        let mut x = bar.left() + 10.0;
        let view = app.ui.view;
        let mut go: Option<&str> = None;
        let mut place = |w: f32| {
            let r = Rect::from_min_size(pos2(x, cy - 10.0), vec2(w, 20.0));
            x += w + 5.0;
            r
        };
        let grid_on = matches!(view, ViewMode::PhotoGrid | ViewMode::SquareGrid);
        if key(ui, place(30.0), "grid", grid_on, "Grid view (G)", &|p, r, ink| {
            for i in 0..4 {
                for j in 0..3 {
                    p.rect_filled(Rect::from_min_size(pos2(r.center().x - 9.5 + i as f32 * 5.0, r.center().y - 6.5 + j as f32 * 4.6), vec2(3.8, 3.6)), 0.0, ink);
                }
            }
        }) {
            go = Some("view.photoGrid");
        }
        if key(ui, place(30.0), "loupe", view == ViewMode::Detail, "Loupe view (E)", &|p, r, ink| {
            p.rect_stroke(Rect::from_center_size(r.center(), vec2(18.0, 12.0)), 0.0, Stroke::new(1.6, ink), StrokeKind::Inside);
        }) {
            go = Some("view.detail");
        }
        let font = t.semibold(10.0);
        if key(ui, place(30.0), "compare", view == ViewMode::Compare, "Compare view (C)", &|p, r, ink| {
            for (dx, s) in [(-5.0, "X"), (5.0, "Y")] {
                let b = Rect::from_center_size(r.center() + vec2(dx, 0.0), vec2(9.0, 12.0));
                p.rect_stroke(b, 0.0, Stroke::new(1.0, ink), StrokeKind::Inside);
                p.text(b.center(), Align2::CENTER_CENTER, s, font.clone(), ink);
            }
        }) {
            go = Some("view.compare");
        }
        if key(ui, place(30.0), "survey", view == ViewMode::Survey, "Survey view (N)", &|p, r, ink| {
            p.rect_stroke(Rect::from_min_size(r.center() + vec2(-9.0, -6.0), vec2(8.0, 6.0)), 0.0, Stroke::new(1.0, ink), StrokeKind::Inside);
            p.rect_stroke(Rect::from_min_size(r.center() + vec2(1.0, -6.0), vec2(8.0, 6.0)), 0.0, Stroke::new(1.0, ink), StrokeKind::Inside);
            p.rect_stroke(Rect::from_min_size(r.center() + vec2(-9.0, 1.5), vec2(5.0, 4.5)), 0.0, Stroke::new(1.0, ink), StrokeKind::Inside);
            p.rect_filled(Rect::from_min_size(r.center() + vec2(-2.0, 3.5), vec2(11.0, 1.0)), 0.0, ink);
        }) {
            go = Some("view.survey");
        }
        if key(ui, place(30.0), "people", view == ViewMode::People, "People view (O)", &|p, r, ink| {
            p.rect_stroke(Rect::from_center_size(r.center(), vec2(18.0, 13.0)), 2.0, Stroke::new(1.2, ink), StrokeKind::Inside);
            p.circle_stroke(r.center(), 3.6, Stroke::new(1.2, ink));
            p.circle_filled(r.center() + vec2(-1.3, -0.8), 0.6, ink);
            p.circle_filled(r.center() + vec2(1.3, -0.8), 0.6, ink);
        }) {
            go = Some("view.people");
        }
        if let Some(command) = go
            && let Err(e) = app.run(command, json!({}))
        {
            app.toast(ui.ctx(), e);
        }
        // Sort
        x += 26.0;
        let p = ui.painter();
        p.line_segment([pos2(x - 16.0, bar.top() + 9.0), pos2(x - 16.0, bar.bottom() - 8.0)], Stroke::new(1.0, rgb(0x3a3a3a)));
        p.line_segment([pos2(x - 15.0, bar.top() + 9.0), pos2(x - 15.0, bar.bottom() - 8.0)], Stroke::new(1.0, rgb(0x626262)));
        let label = crate::i18n::tr("Sort:");
        let lw = p.layout_no_wrap(label.to_string(), t.font(11.0), Color32::WHITE).size().x;
        text_shadowed(p, pos2(x, cy), Align2::LEFT_CENTER, label, t.font(11.0), rgb(0xb0b0b0));
        let value = crate::i18n::tr(sort_name(app.session.sort.key));
        let vw = p.layout_no_wrap(value.to_string(), t.font(11.0), Color32::WHITE).size().x;
        let hit = Rect::from_min_max(pos2(x + lw + 4.0, bar.top() + 6.0), pos2(x + lw + 10.0 + vw + 16.0, bar.bottom() - 5.0));
        let resp = ui.interact(hit, egui::Id::unique("classic-lib-sort"), Sense::click());
        register(ui, "classic:sort", hit);
        let ink = if resp.hovered() { rgb(0xffffff) } else { rgb(0xdcdcdc) };
        text_shadowed(ui.painter(), pos2(x + lw + 9.0, cy), Align2::LEFT_CENTER, value, t.font(11.0), ink);
        let ax = x + lw + 9.0 + vw + 8.0;
        for (dy, up) in [(-2.6, true), (2.6, false)] {
            let s = 2.4;
            let tip = if up { -s } else { s };
            ui.painter().add(egui::Shape::convex_polygon(vec![pos2(ax - s, cy + dy), pos2(ax + s, cy + dy), pos2(ax, cy + dy + tip)], rgb(0xa0a0a0), Stroke::NONE));
        }
        crate::panels::bottombar::sort_menu(app, ui, &resp, true);
        // Thumbnails
        let (min, max) = (crate::state::THUMB_SIZE_MIN, crate::state::THUMB_SIZE_MAX);
        let track = Rect::from_min_max(pos2(bar.right() - 172.0, cy + 5.0), pos2(bar.right() - 60.0, cy + 9.0));
        let grab = track.expand2(vec2(7.0, 9.0));
        let resp = ui.interact(grab, egui::Id::unique("classic-lib-thumbs"), Sense::click_and_drag());
        register(ui, "classic:thumbnails", grab);
        if (resp.dragged() || resp.clicked())
            && let Some(at) = resp.interact_pointer_pos()
        {
            let f = ((at.x - track.left()) / track.width()).clamp(0.0, 1.0);
            app.ui.thumb_size = (min + (max - min) * f).round();
        }
        let p = ui.painter();
        text_shadowed(p, pos2(track.center().x, cy - 8.0), Align2::CENTER_CENTER, crate::i18n::tr("Thumbnails"), t.font(10.5), rgb(0xb8b8b8));
        p.rect_filled(track, 2.0, rgb(0x1f1f1f));
        p.rect_filled(track.shrink(1.0), 1.0, rgb(0x3d3d3d));
        p.line_segment([pos2(track.left() + 1.5, track.bottom() + 0.5), pos2(track.right() - 1.5, track.bottom() + 0.5)], Stroke::new(1.0, rgb(0x6a6a6a)));
        for i in 1..8 {
            let tx = (track.left() + track.width() * i as f32 / 8.0).round() + 0.5;
            p.line_segment([pos2(tx, track.top() - 4.0), pos2(tx, track.top() - 2.0)], Stroke::new(1.0, rgb(0x2c2c2c)));
        }
        let f = ((app.ui.thumb_size - min) / (max - min)).clamp(0.0, 1.0);
        let knob = pos2((track.left() + track.width() * f).round() + 0.5, track.center().y - 0.5);
        let hot = resp.hovered() || resp.dragged();
        if !lrc::paint(p, if hot { "DarkSliderThumbOver" } else { "DarkSliderThumb" }, knob, 1.0) {
            p.circle_filled(knob, 5.5, rgb(0x101010));
            p.circle_filled(knob, 4.5, if hot { rgb(0xc8c8c8) } else { rgb(0x9a9a9a) });
        }
        // the toolbar's own menu triangle at the far right
        let tc = pos2(bar.right() - 22.0, cy);
        p.line_segment([pos2(tc.x - 20.0, bar.top() + 9.0), pos2(tc.x - 20.0, bar.bottom() - 8.0)], Stroke::new(1.0, rgb(0x3a3a3a)));
        p.add(egui::Shape::closed_line(vec![pos2(tc.x - 5.0, tc.y - 3.0), pos2(tc.x + 5.0, tc.y - 3.0), pos2(tc.x, tc.y + 4.0)], Stroke::new(1.0, rgb(0xa0a0a0))));
    });
}
