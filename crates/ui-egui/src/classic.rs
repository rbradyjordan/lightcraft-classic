//! LightCraft Classic: the Lightroom Classic look and keys, kept in this one file so the fork
//! merges upstream LightCraft cleanly. Upstream code is touched in a few one-line places:
//! [`crate::theme::ThemeKind::Classic`] takes its colours from [`tokens`], and the desktop app
//! seeds a new settings file's keymap from [`keymap`] (the user's keymap is upstream's own
//! override mechanism: Help → Keyboard Shortcuts shows and edits these, and Reset returns a key
//! to upstream's default).
//!
//! Colours are LightCraft Classic's own, chosen against black-box observation of Lightroom
//! Classic's panels (its chrome a stop darker than Lightroom desktop's, flat sections, white as
//! the only highlight). No Adobe asset is copied.

use egui::Color32;

pub mod layout;
pub mod shell;

use crate::shortcuts::Keymap;
use crate::theme::Tokens;

fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Whether sliders draw as Lightroom Classic's one-line rows: on while the Classic shell draws
/// a frame (`shell::show` sets it), off everywhere else.
pub fn compact_sliders(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(compact_id())).unwrap_or(false)
}

pub(crate) fn set_compact_sliders(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(compact_id(), on));
}

fn compact_id() -> egui::Id {
    egui::Id::unique("classic-compact-sliders")
}

/// Lightroom Classic's slider: a pill-shaped groove (dark, with a light rim along its top), a
/// gradient groove for the colour tracks, and a teardrop thumb outlined in black.
pub(crate) fn paint_slider(ui: &egui::Ui, track: egui::Rect, kind: &lightcraft_develop::Track, t: &Tokens, thumb_x: f32, thumb: Color32) {
    use egui::{Stroke, StrokeKind, pos2, vec2};
    let p = ui.painter();
    let y = track.center().y + 1.0;
    let groove = egui::Rect::from_min_max(pos2(track.left(), y - 2.5), pos2(track.right(), y + 2.5));
    if let Some(stops) = crate::widgets::track_stops(kind) {
        let n = stops.len().max(2) - 1;
        let steps = 48;
        let inner = groove.shrink(1.0);
        for i in 0..steps {
            let (a, b) = (i as f32 / steps as f32, (i + 1) as f32 / steps as f32);
            let seg = (a * n as f32).floor() as usize;
            let local = a * n as f32 - seg as f32;
            let c = stops[seg.min(n)].lerp_to_gamma(stops[(seg + 1).min(n)], local);
            p.rect_filled(
                egui::Rect::from_min_max(
                    pos2(inner.left() + inner.width() * a, inner.top()),
                    pos2(inner.left() + inner.width() * b + 0.5, inner.bottom()),
                ),
                0.0,
                c,
            );
        }
        p.rect_stroke(groove, 2.5, Stroke::new(1.0, rgb(0x1c1c1c)), StrokeKind::Inside);
    } else {
        p.rect(groove, 2.5, rgb(0x262626), Stroke::new(1.0, rgb(0x171717)), StrokeKind::Inside);
        // the light rim along the top of the groove
        p.line_segment(
            [pos2(groove.left() + 2.0, groove.top() + 1.5), pos2(groove.right() - 2.0, groove.top() + 1.5)],
            Stroke::new(1.0, rgb(0x6a6a6a)),
        );
    }
    // the thumb: a teardrop, point up, its round end on the groove
    let r = 4.5;
    let cy = y + 0.5;
    let apex = pos2(thumb_x, cy - 9.5);
    let mut pts = vec![apex];
    let steps = 14;
    for i in 0..=steps {
        // the round end, from the right tangent round the bottom to the left tangent
        let a = -0.6 + (std::f32::consts::PI + 1.2) * (i as f32 / steps as f32);
        pts.push(pos2(thumb_x + r * a.cos(), cy + r * a.sin()));
    }
    let fill = if thumb == t.thumb_hover { rgb(0xb8b8b8) } else { rgb(0x8a8a8a) };
    p.add(egui::Shape::convex_polygon(pts.clone(), fill, Stroke::new(1.4, rgb(0x0a0a0a))));
    // a lighter upper half gives it its sheen
    let hi: Vec<_> = pts.iter().filter(|q| q.y <= cy).copied().collect();
    if hi.len() >= 3 {
        p.add(egui::Shape::convex_polygon(hi, Color32::from_white_alpha(22), Stroke::NONE));
    }
    let _ = vec2(0.0, 0.0);
}

/// The Classic theme's shape in the framework: an upright slider knob, as Lightroom Classic's.
pub(crate) fn shape(theme: &mut craft::theme::ThemeDef) {
    let mut shape = theme.shape.unwrap_or(craft::theme::ShapeSeed {
        radius: None,
        radius_offset: None,
        button_radius: None,
        edge: None,
        knob: None,
        wells: None,
        grip: None,
        locator: None,
    });
    shape.knob = Some(craft::theme::KnobShape::Tab);
    shape.button_radius = Some(3.0);
    theme.shape = Some(shape);
    // Lightroom Classic's slider values are plain numbers on the panel: the value fields sit flat on the panel
    // body, with only a faint edge
    use craft::theme::{ColorToken as C, Rgba};
    theme.pins.dark.colors.insert(C::SurfaceSunken, Rgba::from(egui::Color32::from_rgb(0x2b, 0x2b, 0x2b)));
    theme.pins.dark.colors.insert(C::LineBorder, Rgba::from(egui::Color32::from_rgb(0x30, 0x30, 0x30)));
}

/// The Classic theme's tokens over `base` (the shared metrics).
pub fn tokens(base: Tokens) -> Tokens {
    Tokens {
        chrome: rgb(0x161616),  // module picker, top and bottom bars
        canvas: rgb(0x929292),  // Lightroom Classic's default surround, as it measures on this Mac
        grid_bg: rgb(0x1e1e1e), // the grid behind the cells, lighter than desktop's black
        cell: rgb(0x262626),
        cell_selected: rgb(0x4e4e4e),
        skeleton: rgb(0x3c3c3c),
        ring_active: rgb(0xffffff),
        ring_inner: rgb(0x000000),
        ring_selected: rgb(0xdcdcdc),
        divider: rgb(0x111111), // the hairline between panels
        inset: rgb(0x1c1c1c),   // panel bodies: flat, Classic has no wells
        field: rgb(0x161616),
        field_border: rgb(0x3a3a3a),
        button: rgb(0x303030), // raised buttons, a step above the panel
        button_border: rgb(0x151515),
        hover: rgb(0x404040),
        pressed: rgb(0x444444),
        tool_active: rgb(0x444444),
        text: rgb(0xdcdcdc),
        text_label: rgb(0xb4b4b4),
        text_dim: rgb(0x929292),
        text_disabled: rgb(0x5a5a5a),
        icon: rgb(0xa8a8a8),
        track: rgb(0x151515),
        thumb: rgb(0xb8b8b8),
        thumb_hover: rgb(0xf0f0f0),
        accent: rgb(0xf0f0f0), // white is the highlight; no blue in Classic's chrome
        star: rgb(0xd8d8d8),
        pick: rgb(0xf0f0f0),
        reject: rgb(0xe04a4a),
        caution: rgb(0xe3a83c),
        ..base
    }
}

/// Lightroom Classic's keys where they differ from LightCraft's (command id, key). Keys here that
/// upstream gives to another command take it over automatically: a saved key wins over a declared
/// default (`shortcuts::binding`) and the fixed secondary keys yield to it too.
pub const KEYS: &[(&str, &str)] = &[
    // modules and views: D is Develop, E the loupe
    ("panel.edit", "D"),
    ("view.detail", "E"),
    ("view.compare", "C"),
    // tools
    ("panel.crop", "R"),
    ("panel.remove", "Q"),
    ("panel.masking", "Shift+W"),
    ("tool.brush", "K"),
    ("tool.linear", "M"),
    ("tool.radial", "Shift+M"),
    // display
    ("view.lightsOut", "L"),
    ("view.infoOverlay", "I"),
    // develop and file
    ("develop.auto", "Cmd+U"),
    ("dialog.export", "Cmd+Shift+E"),
    // Classic has no key for these; their LightCraft keys now belong to the rows above
    ("panel.info", ""),
    ("panel.keywords", ""),
    ("photo.editInPhotoCraft", ""),
];

/// A keymap holding [`KEYS`]: what a new settings file starts with.
pub fn keymap() -> Keymap {
    KEYS.iter().map(|(id, key)| ((*id).to_string(), (*key).to_string())).collect()
}

/// What a first run of LightCraft Classic starts with: the Classic theme and layout, with the
/// left panel group showing, when there was no settings file (`fresh`), and the Classic keys
/// when the keymap holds none of the user's own. Upstream's defaults are left as they are, so
/// its tests and a merged upstream keep passing.
pub fn seed(ui: &mut crate::state::UiState, fresh: bool) {
    if fresh {
        ui.settings.dark_theme = crate::state::DarkTheme::Classic;
        ui.settings.classic_layout = true;
        ui.left_panel = true;
    }
    if ui.settings.keymap.is_empty() {
        ui.settings.keymap = keymap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::{bindable, conflicts, find_bindable, parse, shortcut_of};

    /// Every Classic key names a command this build has and parses as a key.
    #[test]
    fn classic_keys_name_known_commands() {
        for (id, key) in KEYS {
            assert!(find_bindable(id).is_some(), "unknown command {id}");
            assert!(key.is_empty() || parse(key).is_some(), "{id}: {key} is not a key");
        }
    }

    /// With the Classic keymap, no key fires two commands (contextual pairs excepted), and each
    /// Classic key is the one in force for its command.
    #[test]
    fn classic_keymap_has_no_conflicts() {
        let keymap = keymap();
        for (id, key) in KEYS {
            let now = shortcut_of(&keymap, id);
            assert_eq!(now, (!key.is_empty()).then_some(*key), "{id}");
            if !key.is_empty() {
                assert!(conflicts(&keymap, id, key).is_empty(), "{id}: {key} also fires {:?}", conflicts(&keymap, id, key));
            }
        }
        // the commands whose default key a Classic row took over keep no key of their own
        for b in bindable() {
            if let Some(sc) = shortcut_of(&keymap, b.id) {
                assert!(conflicts(&keymap, b.id, sc).is_empty(), "{}: {sc} also fires {:?}", b.id, conflicts(&keymap, b.id, sc));
            }
        }
    }

    /// Seeding leaves a keymap the user has touched alone.
    #[test]
    fn seeding_respects_a_users_keymap() {
        let mut s = crate::state::UiState::default();
        s.settings.keymap.insert("panel.crop".into(), "Shift+R".into());
        seed(&mut s, false);
        assert_eq!(s.settings.keymap.len(), 1);
        assert_eq!(s.settings.dark_theme, crate::state::DarkTheme::default(), "an existing settings file keeps its theme");
        let mut fresh = crate::state::UiState::default();
        seed(&mut fresh, true);
        assert_eq!(fresh.settings.keymap, keymap());
        assert_eq!(fresh.settings.dark_theme, crate::state::DarkTheme::Classic);
        assert!(fresh.settings.classic_layout);
        assert!(fresh.left_panel);
    }
}
