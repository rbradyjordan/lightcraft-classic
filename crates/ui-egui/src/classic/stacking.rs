//! Lightroom Classic's stacking, the way a bracketed shoot (real estate, interiors) uses it:
//!
//! - **Auto-Stack by Capture Time**: one slider, Time Between Stacks, from 0:00:00 to 1:00:00, with the count of
//!   stacks it makes and of photos it leaves unstacked beside it. It opens at the gap last used; the first time,
//!   at the gap that keeps each exposure bracket of the shoot in a stack of its own.
//! - **Photo Merge ▸ HDR on collapsed stacks**: a collapsed stack stands for its photos. One selected opens the
//!   merge on its photos; several merge one HDR per stack, without the dialog, with the options last used, and each
//!   result goes on top of its stack.
//! - **The grid's stack marks**: the photo count in a light box on a stack's top photo, the place (`2 of 5`) on
//!   the others under the pointer, and a darker cell under the photos of an open stack.
//!
//! The menu (Photo ▸ Stacking, Lightroom's names and order) is `menus::menubar::classic_stacking`.

use std::collections::HashSet;

use craft::ui::contract::{Bind, Props as _, Show as _};
use craft::ui::value_drag::Slider;
use egui::{Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::{PhotoId, StackId};
use serde_json::Value;

use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::register;

/// The slider's range, Lightroom's: up to an hour between two stacks.
pub(crate) const MAX_GAP: f64 = 3600.0;

/// Lightroom's own starting gap, used when the photos hold no exposure brackets to fit one to.
const DEFAULT_GAP: f32 = 60.0;

/// `h:mm:ss`, as Lightroom writes the time between stacks.
pub(crate) fn fmt_time(secs: f64) -> String {
    let v = secs.round().clamp(0.0, 359_999.0) as u64;
    format!("{}:{:02}:{:02}", v / 3600, v % 3600 / 60, v % 60)
}

/// What is typed for the time between stacks: `h:mm:ss`, `m:ss`, plain seconds, or a written gap (`2 min`).
pub(crate) fn parse_time(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.contains(':') {
        let parts: Vec<&str> = text.split(':').map(str::trim).collect();
        if parts.len() > 3 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|c| c.is_ascii_digit())) {
            return None;
        }
        let mut total = 0.0;
        for p in parts {
            total = total * 60.0 + p.parse::<f64>().ok()?;
        }
        return Some(total);
    }
    crate::dialogs::cull::parse_gap(text)
}

/// The photos Auto-Stack works on: the selection when it holds several, else the view (`stack.auto`'s own rule).
fn pool(app: &mut LightcraftApp) -> Vec<PhotoId> {
    if app.session.selection.ids.len() > 1 { app.session.selected() } else { app.session.visible_cloned() }
}

/// How many times the dialog was opened: what it counted for a gap holds for one opening.
static OPENED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The dialog is opening (its counts are worked out anew).
pub(crate) fn opened() {
    OPENED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// The gap the dialog opens with: the one last used, else one fitted to the shoot's brackets, else a minute.
pub(crate) fn opening_gap(app: &mut LightcraftApp) -> f32 {
    if let Some(g) = app.ui.settings.classic_stack_gap.filter(|g| g.is_finite() && *g >= 0.0) {
        return g.min(MAX_GAP as f32);
    }
    // (at least a second: capture times are whole seconds)
    let ids = pool(app);
    app.session.catalog.bracket_gap(&ids).map_or(DEFAULT_GAP, |g| g.clamp(1, MAX_GAP as i64) as f32)
}

/// Keep the gap for the next time the dialog opens.
pub(crate) fn remember_gap(app: &mut LightcraftApp, gap: f32) {
    app.ui.settings.classic_stack_gap = Some(gap.clamp(0.0, MAX_GAP as f32));
}

/// What a gap does to the photos: `(stacks, unstacked)`, counting the stacks already there, as Lightroom's
/// readout counts the whole result.
pub(crate) fn outcome(app: &mut LightcraftApp, gap: f64) -> (usize, usize) {
    let ids = pool(app);
    let cat = &app.session.catalog;
    let groups = cat.auto_stack_groups(&ids, gap);
    let groups = if app.ui.settings.classic_stack_split { cat.split_brackets(groups) } else { groups };
    let grouped: usize = groups.iter().map(Vec::len).sum();
    let mut existing = HashSet::new();
    let mut stacked = 0;
    for id in &ids {
        if let Some(st) = cat.stack_of(*id) {
            existing.insert(st.id);
            stacked += 1;
        }
    }
    (groups.len() + existing.len(), ids.len().saturating_sub(grouped + stacked))
}

fn measuring(ui: &egui::Ui) -> bool {
    ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx())
}

/// The Auto-Stack dialog's body, Lightroom's: the slider with its time, More Stacks and Fewer Stacks under its
/// ends, and what the gap makes of the photos.
pub(crate) fn auto_stack_body(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, gap: &mut f32) {
    let name = crate::i18n::tr("Time Between Stacks");
    let mut current = f64::from(*gap).clamp(0.0, MAX_GAP);
    let track = ui
        .horizontal(|ui| {
            ui.label(egui::RichText::new(format!("{name}:")).color(t.text_label));
            let (rect, _) = ui.allocate_exact_size(vec2(240.0, 24.0), Sense::hover());
            // (a logarithmic track: a bracket's one or two seconds take as much of it as the minutes do)
            let mut on_track = current.clamp(1.0, MAX_GAP);
            let shown = on_track;
            let slider = Slider::new(Bind::bound(&mut on_track), 1.0..=MAX_GAP)
                .id_salt("classic-auto-stack-gap")
                .label(name.to_owned())
                .scale(craft::ui::value_drag::SliderScale::Log)
                .show_at(ui, rect);
            if !measuring(ui) {
                crate::widgets::register_response("slider:autoStackGap", slider.response.rect, &slider.response);
                if on_track != shown {
                    current = on_track.round();
                }
            }
            // the time: what is typed is read when it is committed; while it is edited the draft stays
            let draft_id = egui::Id::unique(("classic-auto-stack-draft", OPENED.load(std::sync::atomic::Ordering::Relaxed)));
            let mut text: String = ui.data(|d| d.get_temp(draft_id)).unwrap_or_else(|| fmt_time(current));
            let field = crate::text_field::TextField::singleline("value:autoStackGap", &mut text).label(name).width(64.0).select_on_focus(true).show(ui);
            if !measuring(ui) {
                if field.committed()
                    && let Some(typed) = parse_time(&text)
                {
                    current = typed.clamp(0.0, MAX_GAP);
                }
                if field.editing {
                    ui.data_mut(|d| d.insert_temp(draft_id, text));
                } else {
                    ui.data_mut(|d| d.remove::<String>(draft_id));
                }
            }
            rect
        })
        .inner;
    // Lightroom's captions under the two ends of the track
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 13.0), Sense::hover());
    let p = ui.painter();
    p.text(pos2(track.left(), row.center().y), egui::Align2::LEFT_CENTER, crate::i18n::tr("More Stacks"), t.font(10.0), t.text_dim);
    p.text(pos2(track.right(), row.center().y), egui::Align2::RIGHT_CENTER, crate::i18n::tr("Fewer Stacks"), t.font(10.0), t.text_dim);
    ui.add_space(6.0);
    // (counted again only when the gap moves: the photos can't change under an open dialog)
    let memo = egui::Id::unique("classic-auto-stack-outcome");
    // LightCraft's own: brackets shot back to back (no pause to tell them apart by) get a stack each
    ui.add_space(2.0);
    let mut split = app.ui.settings.classic_stack_split;
    let shown = craft::ui::choice::Checkbox::new(Bind::bound(&mut split))
        .id_salt("classic-auto-stack-split")
        .label(crate::i18n::tr("Keep Exposure Brackets Apart").to_owned())
        .show(ui);
    if !measuring(ui) {
        crate::widgets::register_response("check:autoStackSplit", shown.response.interact_rect, &shown.response);
        app.ui.settings.classic_stack_split = split;
    }
    ui.add_space(4.0);
    let key = (OPENED.load(std::sync::atomic::Ordering::Relaxed), (current as f32).to_bits(), split);
    let (stacks, unstacked) = match ui.data(|d| d.get_temp::<((u64, u32, bool), usize, usize)>(memo)) {
        Some((k, s, u)) if k == key => (s, u),
        _ => {
            let (s, u) = outcome(app, current);
            ui.data_mut(|d| d.insert_temp(memo, (key, s, u)));
            (s, u)
        }
    };
    let counts = crate::i18n::tr_format!("{stacks} stacks, {unstacked} unstacked", stacks = stacks, unstacked = unstacked);
    let r = ui.label(egui::RichText::new(counts).color(t.text_dim));
    if !measuring(ui) {
        crate::widgets::register_response("value:autoStackCounts", r.rect, &r);
        *gap = current as f32;
    }
}

// ------------------------------------------------------------------------------ Photo Merge on stacks

/// What Photo Merge ▸ HDR does with the selection `ids`, when collapsed stacks are in it.
#[derive(Debug, PartialEq)]
pub(crate) enum StackMerge {
    /// One collapsed stack and nothing else: merge its photos (the dialog, or the last settings).
    One(Vec<PhotoId>),
    /// Several stacks: one HDR each (and one for each loose bracket selected with them).
    Each(Vec<Vec<PhotoId>>),
}

/// How the selection `ids` reads as stacks. A stack counts when it is collapsed (Lightroom's rule), or when it is
/// open and all of its photos are selected (LightCraft's own: Auto-Stack leaves the stacks open, and Select All then
/// HDR is the next step of a bracketed shoot). One collapsed stack alone is merged in the dialog; two or more stacks
/// are merged one HDR each, bracketed loose photos beside them too. `None` otherwise: the photos selected are merged
/// as without stacks. Earlier merge results in a stack are left out.
pub(crate) fn stack_merge(cat: &lightcraft_catalog::Catalog, ids: &[PhotoId]) -> Option<StackMerge> {
    let selected: HashSet<PhotoId> = ids.iter().copied().collect();
    let result = |id: &PhotoId| cat.photo(*id).is_some_and(|p| lightcraft_catalog::query::merged_kind(&p.file_name).is_some());
    let mut collapsed: HashSet<StackId> = HashSet::new();
    let mut whole: HashSet<StackId> = HashSet::new();
    let mut others = 0;
    for id in ids {
        match cat.stack_of(*id) {
            Some(st) if st.collapsed => {
                collapsed.insert(st.id);
            }
            Some(st) if st.photos.iter().all(|p| selected.contains(p) || result(p)) => {
                whole.insert(st.id);
            }
            _ => others += 1,
        }
    }
    match (collapsed.len(), whole.len(), others) {
        (1, 0, 0) => cat.bracket_sets(ids).into_iter().next().map(StackMerge::One),
        (c, w, _) if c + w >= 2 => {
            // (a stack only partly selected is not merged: its photos are left out)
            let ids: Vec<PhotoId> =
                ids.iter().copied().filter(|id| cat.stack_of(*id).is_none_or(|st| collapsed.contains(&st.id) || whole.contains(&st.id))).collect();
            let sets = cat.bracket_sets(&ids);
            (!sets.is_empty()).then_some(StackMerge::Each(sets))
        }
        _ => None,
    }
}

/// Photo Merge ▸ HDR… (`last`: with Last Settings) on a selection of collapsed stacks, Lightroom's way: `None`
/// when the selection is not one, and the merge goes on as upstream's.
pub(crate) fn merge_hdr(app: &mut LightcraftApp, command: &str, last: bool) -> Option<Result<Value, String>> {
    if command != "merge.hdr" || !super::layout::on(app) {
        return None;
    }
    let ids = app.session.selected();
    match stack_merge(&app.session.catalog, &ids)? {
        StackMerge::One(set) => Some(crate::dialogs::merge::open_on(app, command, set, last)),
        StackMerge::Each(sets) => Some(crate::dialogs::merge::start_sets(app, sets)),
    }
}

/// A batch of stacks being merged, one HDR each: what it has made so far.
#[derive(Debug, Default)]
pub struct StackBatch {
    /// The stacks it set out to merge.
    pub total: usize,
    /// The HDRs added, in order.
    pub done: Vec<PhotoId>,
    /// The stacks that could not be merged.
    pub failed: usize,
}

impl StackBatch {
    /// The activity's detail while a stack is merging: which one, and its stage.
    pub(crate) fn progress(&self, stage: &str) -> String {
        let at = (self.done.len() + self.failed + 1).min(self.total);
        let which = crate::i18n::tr_format!("Stack {at} of {total}", at = at, total = self.total);
        if stage.is_empty() { which } else { format!("{which} · {stage}") }
    }

    /// The last stack is done: say what was made, and select the new HDRs (each on top of its stack).
    pub(crate) fn finish(self, app: &mut LightcraftApp, ctx: &egui::Context) {
        if !self.done.is_empty() {
            app.session.selection = lightcraft_engine::Selection { ids: self.done.clone(), active: self.done.first().copied() };
        }
        app.toast(ctx, batch_message(self.done.len(), self.failed));
    }
}

/// Whether the selection is one Photo Merge ▸ HDR reads as stacks (see [`merge_hdr`]).
pub(crate) fn can_merge(app: &LightcraftApp) -> bool {
    super::layout::on(app) && stack_merge(&app.session.catalog, &app.session.selected()).is_some()
}

/// The toast when a batch of stacks is done: how many HDRs were added, and how many stacks failed.
pub(crate) fn batch_message(done: usize, failed: usize) -> String {
    let added = if done == 1 { crate::i18n::tr("1 HDR photo added").to_string() } else { crate::i18n::tr_format!("{done} HDR photos added", done = done) };
    if failed == 0 {
        added
    } else {
        let lost = if failed == 1 {
            crate::i18n::tr("1 stack could not be merged").to_string()
        } else {
            crate::i18n::tr_format!("{failed} stacks could not be merged", failed = failed)
        };
        format!("{added}\n{lost}")
    }
}

// ------------------------------------------------------------------------------ the grid's marks

/// Whether `id` is in a stack that is open (the grid then shows all its photos, on a darker cell).
pub(crate) fn in_open_stack(app: &LightcraftApp, stack: Option<(StackId, usize)>) -> bool {
    stack.and_then(|(sid, _)| app.session.catalog.stack(sid)).is_some_and(|st| !st.collapsed && st.photos.len() > 1)
}

/// Lightroom's stack mark on a grid thumbnail: the stack's photo count in a light box on its top photo, open or
/// closed; on the other photos of an open stack their place (`2 of 5`), while the pointer is on the cell or the
/// photo is selected (`hot`). A click expands or collapses the stack. Returns where it is and its response.
pub(crate) fn grid_badge(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    t: &Tokens,
    photo: Rect,
    id: PhotoId,
    stack: (StackId, usize),
    hot: bool,
) -> Option<(Rect, egui::Response)> {
    let (sid, pos) = stack;
    let st = app.session.catalog.stack(sid)?;
    let (n, collapsed) = (st.photos.len(), st.collapsed);
    if pos != 0 && !hot {
        return None;
    }
    let text = if pos == 0 { n.to_string() } else { crate::i18n::tr_format!("{place} of {n}", place = pos + 1, n = n) };
    let p = ui.painter().with_clip_rect(photo.intersect(ui.painter().clip_rect()));
    let ink = Color32::from_gray(0x50);
    let g = p.layout_no_wrap(text, t.font(11.0), ink);
    let b = Rect::from_min_size(photo.left_top() + vec2(3.0, 3.0), vec2((g.size().x + 14.0).max(24.0), 18.0));
    let b = Rect::from_min_max(b.min, pos2(b.right().min(photo.right() - 1.0), b.bottom().min(photo.bottom() - 1.0)));
    let tip = crate::i18n::tr(if collapsed { "Stack — click to expand (S)" } else { "Stack — click to collapse (S)" });
    let resp = ui.interact(b, egui::Id::unique(("grid-classic-stack", id.0)), Sense::click()).on_hover_text(tip);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    register(ui, format!("stack:{}", id.0), b);
    // two sheets behind the box on a closed stack: there is more under this photo
    if collapsed {
        for k in [2.0_f32, 1.0] {
            let sheet = b.translate(vec2(k * 2.0, k * 2.0));
            p.rect(sheet, 0.0, Color32::from_gray(0xb4), Stroke::new(1.0, Color32::from_gray(0x14)), StrokeKind::Inside);
        }
    }
    p.rect(b, 0.0, Color32::from_gray(if resp.hovered() { 0xf6 } else { 0xe6 }), Stroke::new(1.0, Color32::from_gray(0x14)), StrokeKind::Inside);
    p.line_segment([pos2(b.left() + 1.0, b.top() + 1.5), pos2(b.right() - 1.0, b.top() + 1.5)], Stroke::new(1.0, Color32::from_gray(0xd0)));
    p.galley(pos2(b.center().x - g.size().x / 2.0, b.center().y - g.size().y / 2.0), g, ink);
    // a double-click (Lightroom's way) toggles once: its second click would undo the first
    if resp.clicked() && !resp.double_clicked() {
        crate::panels::grid::toggle_stack(app, ui.ctx(), id);
    }
    Some((b, resp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_between_stacks_reads_back_what_it_shows() {
        for v in [0.0, 1.0, 2.0, 59.0, 60.0, 61.0, 600.0, 3599.0, 3600.0] {
            assert_eq!(parse_time(&fmt_time(v)), Some(v), "{}", fmt_time(v));
        }
        assert_eq!(fmt_time(2.0), "0:00:02");
        assert_eq!(fmt_time(75.0), "0:01:15");
        assert_eq!(fmt_time(3600.0), "1:00:00");
        // what a person types
        assert_eq!(parse_time("3"), Some(3.0));
        assert_eq!(parse_time("1:30"), Some(90.0));
        assert_eq!(parse_time(" 0:00:05 "), Some(5.0));
        assert_eq!(parse_time("2 min"), Some(120.0));
        for bad in ["", ":", "1::2", "a:b", "1:2:3:4", "-1:00"] {
            assert_eq!(parse_time(bad), None, "{bad:?}");
        }
    }

    /// A shoot of `rooms` brackets of three (a second apart, two stops apart), 40 s between rooms, and one single
    /// frame after them.
    fn shoot(rooms: usize) -> (lightcraft_catalog::Catalog, Vec<PhotoId>) {
        use lightcraft_catalog::{Catalog, Op, Photo, Source};
        let mut c = Catalog::new();
        let mut ids = Vec::new();
        let mut add = |c: &mut Catalog, name: String, secs: usize, shutter: &str| {
            let id = c.alloc_photo_id();
            let mut p = Photo::new(id, Source::Demo { scene: 1 }, &name, "CR3", 60, 40, "2026-01-01T00:00:00");
            p.captured = Some(format!("2026-12-10T10:{:02}:{:02}", secs / 60, secs % 60));
            p.meta.shutter = shutter.into();
            p.meta.iso = Some(100);
            p.meta.aperture = Some(8.0);
            c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
            id
        };
        for room in 0..rooms {
            for (k, shutter) in ["1/500", "1/125", "1/30"].into_iter().enumerate() {
                ids.push(add(&mut c, format!("IMG_{:04}.CR3", room * 3 + k + 1), room * 40 + k, shutter));
            }
        }
        ids.push(add(&mut c, "IMG_9000.CR3".into(), rooms * 40 + 300, "1/125"));
        (c, ids)
    }

    fn stack_all(c: &mut lightcraft_catalog::Catalog, ids: &[PhotoId], gap: f64, collapsed: bool) {
        for g in c.auto_stack_groups(ids, gap) {
            let op = c.group_ops(g[0], &g, collapsed).unwrap();
            c.apply(op).unwrap();
        }
    }

    #[test]
    fn collapsed_stacks_merge_one_hdr_each() {
        let (mut c, ids) = shoot(3);
        let single = ids[9];
        // no stacks: the photos selected are merged as they are
        assert_eq!(stack_merge(&c, &ids[..3]), None);
        // open stacks, some of their photos selected: still the photos selected
        stack_all(&mut c, &ids, 2.0, false);
        assert_eq!(c.stacks().count(), 3);
        assert_eq!(stack_merge(&c, &[ids[0], ids[3]]), None);
        // one open stack, all of it: the photos selected, in the dialog as ever
        assert_eq!(stack_merge(&c, &ids[..3]), None);
        // open stacks selected whole (Select All after Auto-Stack): one HDR each; one only partly selected is left out
        assert_eq!(
            stack_merge(&c, &ids),
            Some(StackMerge::Each(vec![ids[..3].to_vec(), ids[3..6].to_vec(), ids[6..9].to_vec()]))
        );
        assert_eq!(stack_merge(&c, &ids[..7]), Some(StackMerge::Each(vec![ids[..3].to_vec(), ids[3..6].to_vec()])));
        let all: Vec<StackId> = c.stacks().map(|s| s.id).collect();
        for op in c.set_collapsed_ops(&all, true) {
            c.apply(op).unwrap();
        }
        // one collapsed stack: its three photos
        assert_eq!(stack_merge(&c, &[ids[0]]), Some(StackMerge::One(ids[..3].to_vec())));
        // one beside a loose photo: the two photos selected, as without stacks
        assert_eq!(stack_merge(&c, &[ids[0], single]), None);
        // several: one HDR each, in the order selected; a loose single frame with them is no bracket
        assert_eq!(stack_merge(&c, &[ids[3], ids[0]]), Some(StackMerge::Each(vec![ids[3..6].to_vec(), ids[..3].to_vec()])));
        assert_eq!(
            stack_merge(&c, &[ids[0], ids[3], ids[6], single]),
            Some(StackMerge::Each(vec![ids[..3].to_vec(), ids[3..6].to_vec(), ids[6..9].to_vec()]))
        );
        // an earlier result on top of its stack is not merged again
        let hdr = {
            use lightcraft_catalog::{Op, Photo, Source};
            let id = c.alloc_photo_id();
            let p = Photo::new(id, Source::Demo { scene: 1 }, "IMG_0001-HDR.dng", "DNG", 60, 40, "2026-01-01T00:00:00");
            c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
            id
        };
        let op = c.stack_with_ops(hdr, &ids[..3]).unwrap();
        c.apply(op).unwrap();
        assert_eq!(c.stack_of(hdr).map(|s| (s.top(), s.collapsed, s.photos.len())), Some((hdr, true, 4)));
        assert_eq!(stack_merge(&c, &[hdr]), Some(StackMerge::One(ids[..3].to_vec())));
    }

    #[test]
    fn a_batch_says_what_it_added_and_what_it_could_not() {
        assert_eq!(batch_message(1, 0), "1 HDR photo added");
        assert_eq!(batch_message(4, 0), "4 HDR photos added");
        assert_eq!(batch_message(3, 1), "3 HDR photos added\n1 stack could not be merged");
        assert_eq!(batch_message(0, 2), "0 HDR photos added\n2 stacks could not be merged");
    }
}
