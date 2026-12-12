use super::{Align2, Color32, LightcraftApp, PhotoId, Pos2, Rect, Sense, Stroke, StrokeKind, Tokens, host, json, pos2, register, vec2};

/// Size of the Navigator mini map (points).
const NAV_W: f32 = 180.0;

/// The Navigator: while zoomed in, a mini map of the photo at the canvas' bottom right with the
/// visible region outlined; click or drag on it to pan. Returns the area it covers.
pub(super) fn navigator(app: &mut LightcraftApp, ui: &mut egui::Ui, canvas: Rect, img: Rect, id: PhotoId) -> Option<Rect> {
    let zoomed = img.width() > canvas.width() + 1.0 || img.height() > canvas.height() + 1.0;
    if !app.ui.navigator || !zoomed || app.ui.fullscreen {
        return None;
    }
    let aspect = img.width() / img.height().max(1.0);
    let (w, h) = if aspect >= 1.0 { (NAV_W, NAV_W / aspect) } else { (NAV_W * aspect, NAV_W) };
    let ppp = ui.ctx().pixels_per_point();
    let tex = app.renderer.thumb(id).or_else(|| app.renderer.main_for_fit(id, [w * ppp, h * ppp]));
    let frame = Rect::from_min_size(pos2(canvas.right() - w - 16.0, canvas.bottom() - h - 16.0), vec2(w, h));
    let p = ui.painter_at(canvas);
    p.rect_filled(frame.expand(5.0), 4.0, Color32::from_black_alpha(190));
    match tex {
        Some(t) => p.image(t.id(), frame, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE),
        None => p.rect_filled(frame, 0.0, Tokens::get(ui.ctx()).skeleton),
    };
    // the visible part of the photo, in normalized image coordinates
    let vis = canvas.intersect(img);
    let n = |q: Pos2| pos2((q.x - img.left()) / img.width(), (q.y - img.top()) / img.height());
    let (a, b) = (n(vis.min), n(vis.max));
    let to_nav = |q: Pos2| pos2(frame.left() + q.x * frame.width(), frame.top() + q.y * frame.height());
    let view = Rect::from_min_max(to_nav(a), to_nav(b));
    p.rect_stroke(view, 0.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Inside);
    p.rect_stroke(view.expand(1.5), 0.0, Stroke::new(1.0, Color32::from_black_alpha(160)), StrokeKind::Outside);
    register(ui, "canvas:navigator", frame);
    let resp = ui.interact(frame.expand(5.0), egui::Id::unique("navigator"), Sense::click_and_drag());
    crate::widgets::announce(&resp, crate::i18n::tr("Navigator"));
    if (resp.clicked() || resp.dragged())
        && let Some(q) = resp.interact_pointer_pos()
    {
        // centre the view on the point under the pointer
        let u = ((q.x - frame.left()) / frame.width()).clamp(0.0, 1.0);
        let v = ((q.y - frame.top()) / frame.height()).clamp(0.0, 1.0);
        app.ui.pan = (u, v);
    }
    Some(frame.expand(5.0))
}

// ------------------------------------------------------------------------ filmstrip

/// A filmstrip cell's file-name label: names longer than 14 characters are cut to 13 and an
/// ellipsis. Counts characters, not bytes, so a CJK name is never cut inside a character (#266).
pub(super) fn film_label(name: &str) -> String {
    if name.chars().nth(14).is_some() { format!("{}…", name.chars().take(13).collect::<String>()) } else { name.to_string() }
}

/// Draw the horizontal filmstrip in `r`: selectable thumbnail cells with names and format when
/// film names are on, badges when film badges are on, and stack counts, following the active
/// photo and scrolling sideways with the wheel. Clicks select: Command toggles and Shift extends
/// the range; in Compare they adjust the pair's selection, and a plain click replaces the active
/// side.
pub(crate) fn filmstrip(app: &mut LightcraftApp, ui: &mut egui::Ui, r: Rect) {
    let t = Tokens::get(ui.ctx());
    // LightCraft Classic: Lightroom's strip is dark where it has no photos, a shade lighter towards the top
    let classic = crate::classic::compact_sliders(ui.ctx());
    if classic {
        let mut mesh = egui::Mesh::default();
        let (top, bottom) = (Color32::from_gray(0x2c), Color32::from_gray(0x16));
        mesh.colored_vertex(r.left_top(), top);
        mesh.colored_vertex(r.right_top(), top);
        mesh.colored_vertex(r.left_bottom(), bottom);
        mesh.colored_vertex(r.right_bottom(), bottom);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 3, 2);
        ui.painter().add(egui::Shape::mesh(mesh));
    } else {
        ui.painter().rect_filled(r, 0.0, t.canvas);
    }
    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width(), 4.0)), 0.0, Color32::from_gray(0x20));
    let (_, ids) = app.session.visible_shared();
    let active = app.session.selection.active;
    // (LightCraft Classic: the cells grow with the strip, as Lightroom's do when its edge is dragged)
    let cell_w = if crate::classic::compact_sliders(ui.ctx()) { (89.0 * r.height() / 105.0).clamp(64.0, 320.0) } else { 120.0 };
    let ppp = ui.ctx().pixels_per_point();
    if ids.is_empty() {
        let why = if app.session.filter != Default::default() { "No photos match the filters (View → Clear Filters)" } else { "No photos" };
        // a label, not painted text, so a screen reader reads the reason; the region keeps the strip navigable
        let mut empty = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::centered_and_justified(egui::Direction::TopDown)));
        crate::widgets::announce_region(&empty, egui::accesskit::Role::Region, crate::i18n::tr("Filmstrip"));
        empty.add(egui::Label::new(egui::RichText::new(why).font(t.font(12.5)).color(t.text_dim)).selectable(false));
        return;
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(0.0, 4.0))));
    crate::widgets::announce_region(&child, egui::accesskit::Role::Region, crate::i18n::tr("Filmstrip"));
    // a vertical mouse wheel scrolls the strip sideways (horizontal trackpad scrolls still work)
    child.style_mut().always_scroll_the_only_direction = true;
    // only a new active photo (or the strip appearing) scrolls it; see `grid::follow_active`
    let follow = crate::panels::grid::follow_active(child.ctx(), egui::Id::unique("film-follow-active"), active, app.session.source);
    // a wheel notch scrolls a third of its width; see `grid::wheel_step`
    register(ui, "filmstrip", child.max_rect());
    let wheel = crate::panels::grid::wheel_step(&child, egui::Id::unique("film-wheel"), child.max_rect(), child.max_rect().width(), true);
    egui::ScrollArea::horizontal().id_salt("filmstrip").auto_shrink([false, false]).scroll_source(crate::panels::grid::WHEEL_OFF).show_viewport(
        &mut child,
        |ui, vp| {
            if wheel != egui::Vec2::ZERO {
                ui.scroll_with_delta_animation(wheel, egui::style::ScrollAnimation::none());
            }
            let (area, _) = ui.allocate_exact_size(vec2(ids.len() as f32 * cell_w, r.height() - 16.0), Sense::hover());
            app.film_scroll = Some(vp.left());
            let cell = |i: usize| Rect::from_min_size(pos2(area.left() + i as f32 * cell_w, area.top()), vec2(cell_w, area.height()));
            if follow && let Some(i) = active.and_then(|id| ids.iter().position(|p| *p == id)) {
                let left = i as f32 * cell_w;
                if left < vp.left() || left + cell_w > vp.right() {
                    ui.scroll_to_rect(cell(i), Some(egui::Align::Center));
                }
            }
            let padded = vp.expand2(vec2(cell_w * 4.0, 0.0));
            let start = ((padded.left() / cell_w).ceil() as usize).saturating_sub(1).min(ids.len());
            let end = ((padded.right() / cell_w) as usize).saturating_add(1).min(ids.len());
            for (i, id) in ids.iter().enumerate().take(end).skip(start) {
                let cr = cell(i);
                let resp = ui.interact(cr, egui::Id::unique(("film", id.0)), Sense::click_and_drag());
                let failure = app.renderer.thumb(*id).is_none().then(|| app.renderer.thumb_failure(*id)).flatten();
                let name = app.session.catalog.photo(*id).map_or("", |p| p.file_name.as_str());
                let spoken = match failure {
                    // not a failure: opening the photo downloads it
                    Some(e) if crate::thumb::online_only(e) => film_spoken_online_only(name),
                    other => film_spoken(name, other.is_some()),
                };
                crate::widgets::announce(&resp, spoken);
                register(ui, format!("film:{}", id.0), cr);
                let state = app.session.selection.state_of(*id);
                let p = ui.painter();
                let label = app.session.catalog.photo(*id).and_then(|ph| ph.label);
                let selected = state != lightcraft_engine::SelectionState::NotSelected;
                let base = if selected {
                    t.cell_selected
                } else if resp.hovered() {
                    t.cell_selected.gamma_multiply(0.6)
                } else {
                    t.canvas
                };
                p.rect_filled(cr, 0.0, crate::theme::label_background(base, label, selected));
                let names = app.ui.settings.film_names && !classic;
                if classic {
                    // Lightroom's cell: its place in the strip at the top left, a hairline between cells
                    let ink = if selected { Color32::from_black_alpha(96) } else { Color32::from_black_alpha(84) };
                    p.text(pos2(cr.left() + 5.0, cr.top() + 8.5), Align2::LEFT_CENTER, (i + 1).to_string(), t.semibold(11.0), ink);
                    p.line_segment([cr.right_top(), cr.right_bottom()], Stroke::new(1.0, Color32::from_black_alpha(46)));
                }
                if let Some(ph) = app.session.catalog.photo(*id).filter(|_| names) {
                    let name = ph.file_name.rsplit_once('.').map(|(n, _)| n).unwrap_or(&ph.file_name);
                    p.text(pos2(cr.left() + 8.0, cr.top() + 10.0), Align2::LEFT_CENTER, film_label(name), t.font(10.0), t.text_dim);
                    p.text(pos2(cr.right() - 8.0, cr.top() + 10.0), Align2::RIGHT_CENTER, &ph.format, t.semibold(8.5), t.text_dim);
                }
                let img_area = if classic {
                    Rect::from_min_max(cr.min + vec2(9.0, 15.0), cr.max - vec2(9.0, 11.0))
                } else {
                    Rect::from_min_max(cr.min + vec2(10.0, 22.0), cr.max - vec2(10.0, 8.0))
                };
                crate::panels::grid::request_thumb(app, *id, (256.0 * ppp.min(2.0) / 2.0) as usize * 2, 8);
                let mut badge = None;
                if let Some(photo) = app.session.catalog.photo(*id).cloned() {
                    let (photo_rect, failure) = if let Some(tex) = app.renderer.thumb(*id) {
                        let [tw, th] = tex.size;
                        let s = (img_area.width() / tw as f32).min(img_area.height() / th as f32);
                        let fr = Rect::from_center_size(img_area.center(), vec2(tw as f32 * s, th as f32 * s));
                        p.image(tex.id(), fr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        crate::panels::grid::selection_ring(p, &t, fr, state);
                        (fr, None)
                    } else {
                        let ph = crate::thumb::placeholder_rect(img_area, crate::panels::grid::photo_aspect(Some(&*photo)));
                        crate::thumb::paint_placeholder(p, ph, &t);
                        crate::panels::grid::selection_ring(p, &t, ph, state);
                        (ph, app.renderer.thumb_failure(*id).map(str::to_owned))
                    };
                    let stack = app.session.catalog.stack_of(*id).map(|st| (st.id, st.position(*id).unwrap_or(0)));
                    if classic {
                        badge = classic_marks(app, ui, &t, &photo, cr, photo_rect, selected, failure.is_some());
                        if resp.clicked() && badge.as_ref().is_some_and(|b| b.clicked()) {
                            continue;
                        }
                    }
                    let overlay = crate::thumb::Thumb {
                        surface: crate::thumb::Surface::Film,
                        photo: &photo,
                        rect: photo_rect,
                        stack,
                        marks: app.ui.settings.film_badges,
                        extras: app.ui.settings.film_badges,
                        hot: false,
                        failure,
                        surround: true,
                    };
                    if !classic {
                        badge = crate::thumb::overlay(app, ui, &overlay);
                    }
                }
                if resp.clicked() {
                    let m = ui.input(|i| i.modifiers);
                    let compare = app.ui.view == crate::state::ViewMode::Compare;
                    let r = if compare && !m.command && !m.shift {
                        // Compare: the clicked photo replaces the active side (or swaps with the other one)
                        app.run("compare.set", json!({"id": id.0}))
                    } else if compare {
                        // ⌘/Ctrl- and Shift-clicks change the selection; the pair on screen stays (#187)
                        crate::panels::compare::select_with_modifier(app, *id, !m.command)
                    } else {
                        let mode = if m.command {
                            "toggle"
                        } else if m.shift {
                            "range"
                        } else {
                            "replace"
                        };
                        app.run("library.select", json!({"ids": [id.0], "mode": mode}))
                    };
                    if compare && let Err(e) = r {
                        app.toast(ui.ctx(), e);
                    }
                }
                // drag the selection to a sidebar row, as from the grid (a plain click never starts one); in
                // Compare an unselected photo is dragged alone, so the pair and its active photo stay (#744).
                // Only the primary button drags: a right-button drag must not replace the selection
                if resp.drag_started_by(egui::PointerButton::Primary) {
                    if app.ui.view == crate::state::ViewMode::Compare && !app.session.selection.contains(*id) {
                        app.ui.dragging_photos = Some(vec![id.0]);
                    } else {
                        crate::panels::grid::begin_photo_drag(app, *id);
                    }
                }
                // the same photo actions as the grid and loupe (Restore / Delete Permanently in Recently Deleted)
                host::context_menu_with_badge(ui, &resp, badge.as_ref(), crate::i18n::tr("Photo"), |ui| {
                    crate::panels::grid::context_menu(app, ui, *id);
                });
            }
        },
    );
}

/// What a screen reader says for a filmstrip thumbnail whose original is online only (the cloud mark).
pub(crate) fn film_spoken_online_only(file_name: &str) -> String {
    let hint = crate::i18n::tr("Online only · no preview kept");
    if file_name.is_empty() { hint.to_string() } else { format!("{file_name}, {hint}") }
}

/// What a screen reader says for a filmstrip thumbnail: the file, and why there is no picture
/// when the thumbnail failed (the painted `!` has no name of its own). The name is empty when the
/// catalog no longer has the photo (or its file name is blank); the reason then stands alone.
pub(crate) fn film_spoken(file_name: &str, failed: bool) -> String {
    match (file_name.is_empty(), failed) {
        (_, false) => file_name.to_string(),
        (true, true) => crate::i18n::tr("This photo can't be opened").to_string(),
        (false, true) => format!("{file_name}, {}", crate::i18n::tr("This photo can't be opened")),
    }
}

/// Lightroom Classic's filmstrip marks on one cell: the stack count in its box at the photo's top left, the
/// badges at its lower right (cropped, developed), the virtual copy's turned corner at its lower left, and
/// the stars under it. Returns the stack box's response (a click expands or collapses the stack).
fn classic_marks(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    t: &Tokens,
    photo: &lightcraft_engine::catalog::Photo,
    cell: Rect,
    r: Rect,
    selected: bool,
    failed: bool,
) -> Option<egui::Response> {
    let p = ui.painter().clone();
    if photo.flag == lightcraft_engine::catalog::Flag::Reject {
        p.rect_filled(r, 0.0, Color32::from_black_alpha(120));
    }
    // a white hairline around the photo of a selected cell, as Lightroom draws it
    if selected {
        p.rect_stroke(r.expand(1.0), 0.0, Stroke::new(1.0, Color32::from_gray(0xf2)), StrokeKind::Outside);
    }
    // the badges, right to left
    let side = 11.0;
    let mut right = r.right() - 2.0;
    let y = r.bottom() - 2.0 - side;
    let mut badge = |draw: &dyn Fn(&egui::Painter, Rect, Color32)| {
        let b = Rect::from_min_size(pos2(right - side, y), vec2(side, side));
        p.rect(b, 1.0, Color32::from_gray(0x26), Stroke::new(1.0, Color32::from_gray(0xc8)), StrokeKind::Inside);
        draw(&p, b.shrink(2.5), Color32::from_gray(0xe6));
        right -= side + 1.0;
    };
    if failed || photo.preview_only.is_some() {
        badge(&|p, b, ink| {
            p.line_segment([pos2(b.center().x, b.top()), pos2(b.center().x, b.bottom() - 2.5)], Stroke::new(1.3, ink));
            p.circle_filled(pos2(b.center().x, b.bottom() - 0.3), 0.8, ink);
        });
    }
    if photo.is_edited() {
        // Lightroom's "has develop adjustments": a plus over a minus across a slash
        badge(&|p, b, ink| {
            let s = Stroke::new(1.0, ink);
            p.line_segment([b.left_bottom(), b.right_top()], s);
            p.line_segment([pos2(b.left(), b.top() + 1.5), pos2(b.left() + 3.0, b.top() + 1.5)], s);
            p.line_segment([pos2(b.left() + 1.5, b.top()), pos2(b.left() + 1.5, b.top() + 3.0)], s);
            p.line_segment([pos2(b.right() - 3.0, b.bottom() - 1.5), pos2(b.right(), b.bottom() - 1.5)], s);
        });
    }
    if photo.is_cropped() {
        badge(&|p, b, ink| {
            let s = Stroke::new(1.0, ink);
            p.line_segment([pos2(b.left() + 1.5, b.top() - 0.5), pos2(b.left() + 1.5, b.bottom() - 1.5)], s);
            p.line_segment([pos2(b.left() + 1.5, b.bottom() - 1.5), pos2(b.right() + 0.5, b.bottom() - 1.5)], s);
            p.line_segment([pos2(b.left() - 0.5, b.top() + 1.5), pos2(b.right() - 1.5, b.top() + 1.5)], s);
            p.line_segment([pos2(b.right() - 1.5, b.top() + 1.5), pos2(b.right() - 1.5, b.bottom() + 0.5)], s);
        });
    }
    // a virtual copy: the page's lower-left corner turned up
    if photo.copy_of.is_some() || photo.copy_name.is_some() {
        let c = r.left_bottom();
        let k = (r.width() * 0.22).clamp(8.0, 14.0);
        p.add(egui::Shape::convex_polygon(vec![c, pos2(c.x + k, c.y), pos2(c.x, c.y - k)], Color32::from_gray(0x1c), Stroke::NONE));
        p.add(egui::Shape::convex_polygon(vec![pos2(c.x + k, c.y), pos2(c.x, c.y - k), pos2(c.x + k, c.y - k)], Color32::from_gray(0xee), Stroke::NONE));
    }
    // the stars, under the photo
    if photo.rating > 0 {
        let stars: String = "★".repeat(photo.rating.min(5) as usize);
        p.text(pos2(cell.left() + 5.0, cell.bottom() - 5.5), Align2::LEFT_CENTER, stars, t.font(7.5), Color32::from_gray(if selected { 0x30 } else { 0xf0 }));
    }
    // the stack: "3" on the top of a collapsed one, "2 of 3" inside an open one
    let st = app.session.catalog.stack_of(photo.id)?;
    let (n, collapsed, pos) = (st.photos.len(), st.collapsed, st.position(photo.id).unwrap_or(0));
    let text = if collapsed { n.to_string() } else { format!("{} of {n}", pos + 1) };
    let g = p.layout_no_wrap(text, t.font(9.0), Color32::from_gray(0x20));
    let b = Rect::from_min_size(r.left_top() + vec2(2.0, 2.0), vec2(g.size().x + 8.0, 13.0));
    let resp = ui.interact(b, egui::Id::unique(("film-classic-stack", photo.id.0)), Sense::click());
    register(ui, format!("film:stack:{}", photo.id.0), b);
    p.rect(b, 1.0, Color32::from_gray(if resp.hovered() { 0xff } else { 0xe4 }), Stroke::new(1.0, Color32::from_gray(0x30)), StrokeKind::Inside);
    p.galley(pos2(b.center().x - g.size().x / 2.0, b.center().y - g.size().y / 2.0), g, Color32::from_gray(0x20));
    if resp.clicked() {
        crate::panels::grid::toggle_stack(app, ui.ctx(), photo.id);
    }
    Some(resp)
}
