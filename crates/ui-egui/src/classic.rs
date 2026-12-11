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

/// The Classic slider, the hybrid Brady asked for: LightCraft's dark groove and upright tab thumb, with Lightroom
/// Classic's ticks above the groove and (in `paint_row`) its plain signed value instead of a boxed field.
pub(crate) fn paint_slider(ui: &egui::Ui, track: egui::Rect, kind: &lightcraft_develop::Track, enabled: bool, thumb_x: f32, hot: bool) {
    use egui::{Stroke, pos2};
    let p = ui.painter();
    let y = track.center().y.round() + 0.5;
    let (l, r) = (track.left() - 4.0, track.right() + 4.0);
    let groove = egui::Rect::from_min_max(pos2(l, y - 1.5), pos2(r, y + 1.5));
    if let Some(stops) = crate::widgets::track_stops(kind).filter(|_| enabled) {
        let n = stops.len().max(2) - 1;
        let steps = 48;
        for i in 0..steps {
            let (a, b) = (i as f32 / steps as f32, (i + 1) as f32 / steps as f32);
            let seg = ((a * n as f32).floor() as usize).min(n);
            let local = a * n as f32 - seg as f32;
            let c = stops[seg].lerp_to_gamma(stops[(seg + 1).min(n)], local);
            p.rect_filled(egui::Rect::from_min_max(pos2(l + (r - l) * a, groove.top()), pos2(l + (r - l) * b + 0.5, groove.bottom())), 0.0, c);
        }
    } else {
        p.rect_filled(groove, 1.5, rgb(0x141414));
        p.line_segment([pos2(l + 1.0, groove.bottom() + 0.5), pos2(r - 1.0, groove.bottom() + 0.5)], Stroke::new(1.0, rgb(0x3c3c3c)));
    }
    // Lightroom's ticks above the groove, at eighths
    for i in 1..8 {
        let x = (track.left() + track.width() * i as f32 / 8.0).round() + 0.5;
        p.line_segment([pos2(x, y - 5.5), pos2(x, y - 3.5)], Stroke::new(1.0, rgb(0x525252)));
    }
    // the thumb: the upright tab, light, outlined dark
    let tab = egui::Rect::from_center_size(pos2(thumb_x, y), egui::vec2(5.0, 13.0));
    let fill = rgb(if !enabled { 0x6a6a6a } else if hot { 0xffffff } else { 0xe2e2e2 });
    p.rect(tab, 2.5, fill, Stroke::new(1.0, rgb(0x0c0c0c)), egui::StrokeKind::Outside);
}

/// A slider's value as Lightroom Classic writes it: "+ 0.30", "– 23", "6,389".
pub(crate) fn value_text(shown: &str) -> String {
    let shown = shown.trim();
    let (sign, rest) = match shown.chars().next() {
        Some('+') => ("+ ", &shown[1..]),
        Some('-') => ("– ", &shown[1..]),
        Some('−') => ("– ", &shown['−'.len_utf8()..]),
        _ => ("", shown),
    };
    let rest = rest.trim();
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits > 3 && rest[digits..].chars().all(|c| !c.is_ascii_digit()) {
        let (head, tail) = rest.split_at(digits);
        let mut grouped = String::new();
        for (i, c) in head.chars().enumerate() {
            if i > 0 && (digits - i) % 3 == 0 {
                grouped.push(',');
            }
            grouped.push(c);
        }
        return format!("{sign}{grouped}{tail}");
    }
    format!("{sign}{rest}")
}

/// Where the framework laid a slider row's parts out in the last pass, for the Classic face drawn over them.
#[derive(Clone, Copy)]
pub(crate) struct RowGeometry {
    pub slider: egui::Rect,
    pub thumb: egui::Rect,
    pub value: Option<egui::Rect>,
    pub typing: bool,
}

/// Lightroom Classic's face over a framework slider row: the row keeps the framework's behaviour (drag, keys, typed
/// values, reset) and shows Classic's groove, thumb and plain value.
pub(crate) fn paint_row(ui: &egui::Ui, g: RowGeometry, kind: &lightcraft_develop::Track, enabled: bool, shown: &str) {
    use egui::pos2;
    let body = rgb(0x222222);
    let right = g.value.map_or(g.slider.right(), |v| v.right());
    let cover = egui::Rect::from_min_max(pos2(g.slider.left() - 1.0, g.slider.top() - 1.0), pos2(if g.typing { g.slider.right() } else { right + 1.0 }, g.slider.bottom() + 1.0));
    ui.painter().rect_filled(cover, 0.0, body);
    if let Some(v) = g.value.filter(|_| !g.typing) {
        ui.painter().rect_filled(v.expand(1.0), 0.0, body);
        let t = Tokens::get(ui.ctx());
        ui.painter().text(pos2(v.right() - 4.0, v.center().y), egui::Align2::RIGHT_CENTER, value_text(shown), t.font(11.0), if enabled { rgb(0xdedede) } else { t.text_disabled });
    }
    let half = (g.thumb.width() * 0.5).min(g.slider.width() * 0.5);
    let hot = enabled && ui.rect_contains_pointer(g.slider);
    paint_slider(ui, g.slider.shrink2(egui::vec2(half, 0.0)), kind, enabled, g.thumb.center().x, hot);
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
    theme.pins.dark.colors.insert(C::SurfaceSunken, Rgba::from(egui::Color32::from_rgb(0x22, 0x22, 0x22)));
    theme.pins.dark.colors.insert(C::LineBorder, Rgba::from(egui::Color32::from_rgb(0x30, 0x30, 0x30)));
}

/// Lightroom Classic's text sizes: panel text is about 11 pt, captions 10, with tighter rows.
pub(crate) fn text_scale(s: &mut egui::Style) {
    use egui::{FontId, TextStyle};
    s.text_styles.insert(TextStyle::Body, FontId::proportional(11.5));
    s.text_styles.insert(TextStyle::Button, FontId::proportional(11.5));
    s.text_styles.insert(TextStyle::Small, FontId::proportional(10.0));
    if let Some(h) = s.text_styles.get_mut(&TextStyle::Heading) {
        h.size = 13.0;
    }
    s.spacing.item_spacing = egui::vec2(5.0, 3.0);
    s.spacing.interact_size.y = 19.0;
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
    // Copy opens the Copy Settings dialog, as Lightroom's does; the plain copy keeps a key of its own
    ("dialog.copySettings", "Cmd+C"),
    ("develop.copy", "Cmd+Alt+C"),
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
    } else if ui.settings.classic_layout {
        // Classic keys added since this keymap was saved; a key the user set themself is kept
        for (id, key) in KEYS {
            ui.settings.keymap.entry((*id).to_string()).or_insert_with(|| (*key).to_string());
        }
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
