//! Lightroom's identity plate at work: while a background task runs (previews, an import, an export, an AI mask),
//! the plate's top line names it and a thin bar under it shows how far it is, with a small ✕ to stop it. Several
//! tasks take turns every few seconds ("1 of 3"); a click on the name lists them all. With the top bar on show the
//! floating activity card stays away ([`plate_took_tasks`]); with it folded away (F5, full screen) the card shows.
//! With no task, the same place says for a few seconds that the library was backed up ([`crate::classic::backup`]),
//! and otherwise holds a card put in, with Import… and ✕ ([`crate::classic::cards`]).

use egui::{Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use super::{rgb, text_shadowed};
use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::register;

/// One task as the plate shows it.
#[derive(Clone)]
struct Shown {
    /// the activity row's id; `None` for a task with no row (an AI mask being found)
    id: Option<u64>,
    label: String,
    done: u64,
    total: u64,
    cancellable: bool,
}

fn took_id() -> egui::Id {
    egui::Id::unique("classic-plate-took-tasks")
}

/// Whether the plate showed the tasks this frame (and forget it): the floating card then stays away.
pub fn plate_took_tasks(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(took_id())).unwrap_or(false)
}

fn tasks(app: &LightcraftApp) -> Vec<Shown> {
    let mut v: Vec<Shown> = app
        .session
        .activity
        .list()
        .into_iter()
        .filter(|t| !t.waiting && t.age_ms >= crate::panels::activity::SHOW_AFTER_MS)
        .map(|t| Shown { id: Some(t.id), label: crate::i18n::tr(&t.label).to_string(), done: t.done, total: t.total, cancellable: t.cancellable && !t.cancelling })
        .collect();
    // (Select Objects and Describe run on the mask worker, and Subject, Sky, Background, People, Landscape and Text on
    // threads of their own: none has an activity row)
    if app.session.segmenter.analyzing() || app.session.segmenter.vision_busy() {
        v.push(Shown { id: None, label: crate::i18n::tr("Finding mask").to_string(), done: 0, total: 0, cancellable: false });
    }
    v
}

/// A thin progress bar: a dark track with a hairline edge, the part done light; with nothing known yet a short
/// segment runs along it.
fn bar(p: &egui::Painter, r: Rect, done: u64, total: u64, time: f64) {
    p.rect(r, CornerRadius::ZERO, rgb(0x1a1a1a), Stroke::new(1.0, rgb(0x3a3a3a)), StrokeKind::Outside);
    if total > 0 {
        let f = (done as f32 / total as f32).clamp(0.0, 1.0);
        p.rect_filled(Rect::from_min_size(r.min, vec2(r.width() * f, r.height())), 0.0, rgb(0xa8a8a8));
    } else {
        let seg = (r.width() * 0.22).max(12.0);
        let x = r.left() - seg + ((time * 0.6).fract() as f32) * (r.width() + seg);
        let s = Rect::from_min_max(pos2(x.max(r.left()), r.top()), pos2((x + seg).min(r.right()), r.bottom()));
        if s.width() > 0.0 {
            p.rect_filled(s, 0.0, rgb(0xa8a8a8));
        }
    }
}

/// The small ✕ that stops a task: a dim disc with a cross, lit under the pointer.
fn cancel_button(ui: &mut egui::Ui, c: egui::Pos2, id: &str, salt: u64) -> bool {
    let r = Rect::from_center_size(c, vec2(12.0, 12.0));
    let resp = ui.interact(r, egui::Id::unique(("classic-plate-cancel", salt)), Sense::click()).on_hover_text(crate::i18n::tr("Stop"));
    register(ui, id, r);
    let hot = resp.hovered();
    let p = ui.painter();
    p.circle_filled(c, 5.0, if hot { rgb(0x9a9a9a) } else { rgb(0x5a5a5a) });
    let k = Stroke::new(1.2, if hot { rgb(0x101010) } else { rgb(0x1c1c1c) });
    p.line_segment([c + vec2(-2.2, -2.2), c + vec2(2.2, 2.2)], k);
    p.line_segment([c + vec2(-2.2, 2.2), c + vec2(2.2, -2.2)], k);
    resp.clicked()
}

/// The plate's two lines at `x` on the top bar `full`: the task (or "LightCraft Classic") over its bar (or the
/// library's name). Called each frame the top bar is drawn.
pub(super) fn plate_lines(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, x: f32, full: Rect, library: String) {
    ui.ctx().data_mut(|d| d.insert_temp(took_id(), true));
    let list = tasks(app);
    let p = ui.painter().clone();
    let top_y = full.center().y - 9.0;
    if list.is_empty() {
        // one status area: a task first (above), then "Library backed up · 14:02" passing, then a card waiting
        let passing = crate::classic::backup::plate_line(app);
        if passing.is_none() && crate::classic::cards::plate(app, ui, t, x, full) {
            return;
        }
        let top = passing.unwrap_or_else(|| "LightCraft Classic".to_string());
        p.text(pos2(x, top_y), Align2::LEFT_CENTER, top, t.font(9.5), rgb(0xb4b4b4));
        p.text(pos2(x, full.center().y + 7.0), Align2::LEFT_CENTER, library, t.font(14.5), rgb(0xc6c6c6));
        return;
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    let time = ui.input(|i| i.time);
    let n = list.len();
    let k = ((time / 4.0) as usize) % n;
    let task = list[k].clone();
    // the task's name, and which of several it is
    let name_w = 190.0;
    let label_r = Rect::from_min_size(pos2(x, top_y - 7.0), vec2(name_w + 18.0, 14.0));
    let resp = ui.interact(label_r, egui::Id::unique("classic-plate-task"), Sense::click()).on_hover_text(crate::i18n::tr("Show every task"));
    register(ui, "plate:task", label_r);
    register(ui, "plate:list", label_r);
    let ink = if resp.hovered() { rgb(0xdcdcdc) } else { rgb(0xb4b4b4) };
    let g = p.layout_no_wrap(task.label.clone(), t.font(9.5), ink);
    p.with_clip_rect(Rect::from_min_max(label_r.min, pos2(x + name_w - if n > 1 { 34.0 } else { 0.0 }, label_r.bottom())))
        .galley(pos2(x, top_y - g.size().y / 2.0), g, ink);
    if n > 1 {
        p.text(pos2(x + name_w, top_y), Align2::RIGHT_CENTER, crate::i18n::tr_format!("{k} of {n}", k = k + 1, n = n), t.font(8.5), rgb(0x7a7a7a));
    }
    // the bar where the library's name was, the ✕ beside it
    let bar_r = Rect::from_min_size(pos2(x, full.center().y + 5.0), vec2(name_w, 5.0));
    bar(&p, bar_r, task.done, task.total, time);
    let mut stop = None;
    if task.cancellable
        && let Some(id) = task.id
        && cancel_button(ui, pos2(bar_r.right() + 11.0, bar_r.center().y), "plate:cancel", id)
    {
        stop = Some(id);
    }
    // every task, each with its own bar and ✕
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(280.0);
        for (i, task) in list.iter().enumerate() {
            let (r, _) = ui.allocate_exact_size(vec2(280.0, 30.0), Sense::hover());
            let p = ui.painter();
            text_shadowed(p, pos2(r.left() + 6.0, r.top() + 9.0), Align2::LEFT_CENTER, &task.label, t.font(10.5), rgb(0xd0d0d0));
            let b = Rect::from_min_size(pos2(r.left() + 6.0, r.top() + 18.0), vec2(r.width() - 34.0, 5.0));
            bar(p, b, task.done, task.total, time);
            if task.cancellable
                && let Some(id) = task.id
                && cancel_button(ui, pos2(b.right() + 12.0, b.center().y), &format!("plate:cancel:{i}"), id)
            {
                stop = Some(id);
            }
        }
    });
    if let Some(id) = stop {
        crate::panels::activity::cancel(app, id);
    }
}
