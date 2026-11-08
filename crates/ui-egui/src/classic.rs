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

use crate::shortcuts::Keymap;
use crate::theme::Tokens;

fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// The Classic theme's tokens over `base` (the shared metrics).
pub fn tokens(base: Tokens) -> Tokens {
    Tokens {
        chrome: rgb(0x1c1c1c),         // module picker, top and bottom bars
        canvas: rgb(0x4a4a4a),         // Lightroom Classic's default "Medium Gray" surround
        grid_bg: rgb(0x262626),        // the grid behind the cells, lighter than desktop's black
        cell: rgb(0x2e2e2e),
        cell_selected: rgb(0x4e4e4e),
        skeleton: rgb(0x3c3c3c),
        ring_active: rgb(0xffffff),
        ring_inner: rgb(0x000000),
        ring_selected: rgb(0xdcdcdc),
        divider: rgb(0x111111),        // the hairline between panels
        inset: rgb(0x292929),          // panel bodies: flat, Classic has no wells
        field: rgb(0x1f1f1f),
        field_border: rgb(0x3a3a3a),
        button: rgb(0x383838),         // raised buttons, a step above the panel
        button_border: rgb(0x151515),
        hover: rgb(0x404040),
        pressed: rgb(0x444444),
        tool_active: rgb(0x444444),
        text: rgb(0xdcdcdc),
        text_label: rgb(0xb4b4b4),
        text_dim: rgb(0x929292),
        text_disabled: rgb(0x5a5a5a),
        icon: rgb(0xa8a8a8),
        track: rgb(0x5e5e5e),
        thumb: rgb(0xb8b8b8),
        thumb_hover: rgb(0xf0f0f0),
        accent: rgb(0xf0f0f0),         // white is the highlight; no blue in Classic's chrome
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

/// What a first run of LightCraft Classic starts with: the Classic theme when there was no
/// settings file (`fresh`), and the Classic keys when the keymap holds none of the user's own.
/// Upstream's defaults are left as they are, so its tests and a merged upstream keep passing.
pub fn seed(settings: &mut crate::state::AppSettings, fresh: bool) {
    if fresh {
        settings.dark_theme = crate::state::DarkTheme::Classic;
        settings.classic_layout = true;
    }
    if settings.keymap.is_empty() {
        settings.keymap = keymap();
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
        let mut s = crate::state::AppSettings::default();
        s.keymap.insert("panel.crop".into(), "Shift+R".into());
        seed(&mut s, false);
        assert_eq!(s.keymap.len(), 1);
        assert_eq!(s.dark_theme, crate::state::DarkTheme::default(), "an existing settings file keeps its theme");
        let mut fresh = crate::state::AppSettings::default();
        seed(&mut fresh, true);
        assert_eq!(fresh.keymap, keymap());
        assert_eq!(fresh.dark_theme, crate::state::DarkTheme::Classic);
        assert!(fresh.classic_layout);
    }
}
