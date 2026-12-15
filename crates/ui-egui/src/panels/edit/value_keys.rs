//! Arrow keys while the pointer rests on an enabled Develop value readout (`sliderValue:*`) in the Edit panel (under
//! the Classic shell: anywhere on the row, with Lightroom Classic's amounts and Option for a fine one):
//! Up/Down (Shift: five) nudge that value, wherever the keyboard focus is, and Left/Right keep navigating the
//! photos instead of moving a focused slider. Without a hovered readout the keys keep their usual owners.
//!
//! This reads host input before the framework's key stage. The nudge itself is applied by the hovered row's own
//! slider, found by the control's name (`widgets::queue_value_nudge`), as one `Set` on its display scale, so every
//! adapter treats it as the typed value it already handles.

use lightcraft_catalog::PhotoId;
use lightcraft_develop::controls;

use crate::LightcraftApp;

/// The Left/Right presses taken from the input this batch, for the shortcut pass to read back.
#[derive(Clone, Default)]
struct HeldKeys(Vec<egui::Event>);

/// The photo the waiting nudge was made for.
#[derive(Clone)]
struct NudgePhoto(PhotoId);

fn held_key() -> egui::Id {
    egui::Id::unique("lc-hover-value-held")
}

fn photo_key() -> egui::Id {
    egui::Id::unique("lc-hover-value-photo")
}

/// Whether the hover keys may act: the Edit panel is on screen and nothing else owns the keyboard or the pointer.
fn available(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    app.ui.right == crate::state::RightPanel::Edit
        && !app.ui.fullscreen
        && app.ui.dialog.is_none()
        && app.ui.name_edit.is_none()
        && app.recording_shortcut.is_none()
        && !crate::panels::notices::blocks_input(app)
        && !crate::panels::library_problem::blocks_dialog_input(app)
        && !crate::updates_ui::blocks_input(app)
        && crate::docking::exposed(app, crate::docking::Panel::Tools)
        && app.ui.slideshow.is_none()
        && !egui::Popup::is_any_open(ctx)
        && !craft::ui::menu::bar::is_open(ctx)
        && !craft::ui::runtime::overlay::any_open(ctx, craft::ui::runtime::overlay::OpenFilter::Keys)
        && !app.ui.drag_active()
        && !(app.ui.dragging_control.is_some() && ctx.input(|input| input.pointer.any_down()))
}

/// How far left of a Classic row's track its name reaches (the row gives the name at most 92 pt, `widgets::slider`).
const ROW_NAME_W: f32 = 92.0;

/// A Develop control's readout: a control spec, or one of the white balance rows that have none.
fn develop_control(name: &str) -> bool {
    control_spec(name).is_some()
}

/// The spec of a Develop control's row: the white balance rows of rendered photos have their own.
fn control_spec(name: &str) -> Option<&'static lightcraft_develop::ControlSpec> {
    match name {
        "wb.tempRel" => Some(&super::sliders::REL_TEMP),
        "wb.tintRel" => Some(&super::sliders::REL_TINT),
        _ => controls::find(name),
    }
}

/// Runs first among the Edit panel's key hooks (see `edit::prepare_keys`). A nudge belongs to this one host pass.
pub(crate) fn prepare_keys(app: &LightcraftApp, ctx: &egui::Context, raw: &mut egui::RawInput) {
    crate::widgets::drop_value_nudge(ctx);
    ctx.data_mut(|data| {
        data.remove::<HeldKeys>(held_key());
        data.remove::<NudgePhoto>(photo_key());
    });
    if !available(app, ctx) {
        return;
    }
    let Some(photo) = app.session.active() else { return };
    // Typing, an input method or a handle on the photo keep their keys; a selected slider or nothing at all do not.
    let nothing_focused = craft::ui::runtime::focus::focused_rec(ctx).is_none() && !ctx.egui_wants_keyboard_input();
    if !nothing_focused && !crate::widgets::slider_has_focus(ctx) {
        return;
    }
    let mut pointer = ctx.pointer_hover_pos();
    for event in &raw.events {
        match event {
            egui::Event::PointerMoved(pos) => pointer = Some(*pos),
            egui::Event::PointerGone => pointer = None,
            _ => {}
        }
    }
    let Some(pos) = pointer else { return };
    // LightCraft Classic: as in Lightroom Classic, the pointer anywhere on a slider's row (its name, track or value)
    // takes Up and Down, with Lightroom's amounts and Option for the fine one (`widgets::key_steps`)
    // (the input hooks run before the shell draws, so they ask whether the shell is on, not whether rows are compact)
    let classic = crate::classic::shell_on_in(ctx);
    let hovered = app.widget_hits.iter().rev().find_map(|(id, hit)| {
        let name = id.strip_prefix("sliderValue:").or_else(|| if classic { id.strip_prefix("slider:") } else { None })?;
        (develop_control(name) && hit.enabled && crate::control::widget_target_visible(ctx, Some(*hit), pos)).then_some(name)
    });
    // the row's name, left of its track, registers no target of its own
    let hovered = hovered.or_else(|| {
        if !classic {
            return None;
        }
        app.widget_hits.iter().rev().find_map(|(id, hit)| {
            let name = id.strip_prefix("slider:")?;
            let track = ctx.layer_transform_to_global(hit.layer_id).map_or(hit.interact_rect, |to_global| to_global * hit.interact_rect);
            let label = egui::Rect::from_min_max(egui::pos2(track.left() - ROW_NAME_W, track.top()), egui::pos2(track.left(), track.bottom()));
            (develop_control(name) && hit.enabled && label.contains(pos) && ctx.layer_id_at(pos) == Some(hit.layer_id)).then_some(name)
        })
    });
    let Some(control) = hovered else { return };
    let Some(spec) = control_spec(control) else { return };
    let mut steps = 0i32;
    let mut horizontal = Vec::new();
    raw.events.retain(|event| {
        let egui::Event::Key { key, pressed, modifiers, .. } = event else { return true };
        match key {
            egui::Key::ArrowUp | egui::Key::ArrowDown => {
                if modifiers.command || modifiers.ctrl {
                    return true;
                }
                let Some(amount) = crate::widgets::key_steps(spec, classic, modifiers.shift, modifiers.alt) else { return true };
                if *pressed {
                    steps = steps.saturating_add(if *key == egui::Key::ArrowUp { amount } else { -amount });
                }
                false
            }
            egui::Key::ArrowLeft | egui::Key::ArrowRight => {
                if !crate::shortcuts::bound(app, ctx, *modifiers, *key) {
                    return true;
                }
                if *pressed {
                    horizontal.push(event.clone());
                }
                false
            }
            _ => true,
        }
    });
    if !horizontal.is_empty() {
        ctx.data_mut(|data| data.insert_temp(held_key(), HeldKeys(horizontal)));
        ctx.request_repaint();
    }
    if steps != 0 {
        crate::widgets::queue_value_nudge(ctx, control, steps);
        ctx.data_mut(|data| data.insert_temp(photo_key(), NudgePhoto(photo)));
        ctx.request_repaint();
    }
}

/// Drops a waiting nudge that has nothing to land on: the photo changed, or the hover keys are no longer available.
/// The row that would apply it drops it too when it is disabled.
pub(crate) fn guard(app: &LightcraftApp, ctx: &egui::Context) {
    if !crate::widgets::value_nudge_pending(ctx) {
        return;
    }
    let photo = ctx.data(|data| data.get_temp::<NudgePhoto>(photo_key()));
    if !available(app, ctx) || photo.is_none_or(|photo| app.session.active() != Some(photo.0)) {
        crate::widgets::drop_value_nudge(ctx);
    }
}

/// The Left/Right presses [`prepare_keys`] took from the input, and whether a nudge is waiting in the same batch (the
/// keys then run after the panels drew, so the nudge lands on the photo that is on screen).
pub(crate) fn take_horizontal(ctx: &egui::Context) -> (Vec<egui::Event>, bool) {
    let held = ctx.data_mut(|data| data.remove_temp::<HeldKeys>(held_key())).map(|held| held.0).unwrap_or_default();
    let nudged = !held.is_empty() && crate::widgets::value_nudge_pending(ctx);
    (held, nudged)
}
