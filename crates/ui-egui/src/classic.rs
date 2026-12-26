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
pub mod lrc;
pub mod mask_icons;
pub mod about;
#[cfg(not(target_arch = "wasm32"))]
pub mod backup;
/// (the web has no library folder to back up)
#[cfg(target_arch = "wasm32")]
pub mod backup {
    use crate::LightcraftApp;
    use serde_json::Value;
    #[derive(Default)]
    pub struct Backup;
    pub fn tick(_: &mut LightcraftApp, _: &egui::Context) {}
    pub fn may_close(_: &mut LightcraftApp) -> bool {
        true
    }
    pub fn show(_: &mut LightcraftApp, _: &egui::Context) {}
    pub fn plate_line(_: &LightcraftApp) -> Option<String> {
        None
    }
    pub fn settings_page(_: &mut LightcraftApp, ui: &mut egui::Ui, t: &crate::theme::Tokens) {
        crate::panels::settings::hint(ui, t, crate::i18n::tr("The web version keeps its library in the browser: there is nothing to back up here."));
    }
    pub fn state(_: &LightcraftApp) -> Value {
        Value::Null
    }
    pub fn answer(_: &mut LightcraftApp, _: &str) -> Result<Value, String> {
        Err("not available here".into())
    }
    pub fn at_quit(_: &mut LightcraftApp) -> Value {
        Value::Null
    }
    pub fn library(_: &LightcraftApp) -> Option<std::path::PathBuf> {
        None
    }
    pub fn back_up_now(_: &mut LightcraftApp) -> Result<Value, String> {
        Err("not available here".into())
    }
}
pub mod cards;
pub mod copy;
pub mod film;
pub mod import;
pub mod keys;
pub mod setup;
pub mod remove;
pub mod setup_icons;
pub mod shell;
pub mod stacking;
pub mod wheel;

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

static SHELL_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the Classic shell is what the window shows (for code with no `Context` at hand).
pub(crate) fn shell_on() -> bool {
    SHELL_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the Classic shell is what `ctx`'s window shows. Prefer it to [`shell_on`] where a `Context` is at hand:
/// the process-wide switch follows whichever window drew last (in the test suite, another test's).
pub(crate) fn shell_on_in(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(shell_on_id())).unwrap_or(false)
}

fn shell_on_id() -> egui::Id {
    egui::Id::unique("classic-shell-on")
}

pub(crate) fn set_shell_on(ctx: &egui::Context, on: bool, develop: bool) {
    ctx.data_mut(|d| d.insert_temp(shell_on_id(), on));
    SHELL_ON.store(on, std::sync::atomic::Ordering::Relaxed);
    // (the engine's Classic behaviours: Reset to the camera default, no whole-view preview build while editing)
    lightcraft_engine::classic_defaults::CLASSIC_SHELL.store(on, std::sync::atomic::Ordering::Relaxed);
    DEVELOP.store(develop, std::sync::atomic::Ordering::Relaxed);
}

static DEVELOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Lightroom Classic's menu bar for the module on screen, when the Classic shell is: Library has Library and
/// Metadata menus, Develop has Develop, Settings and Tools.
pub fn menu_titles() -> Option<&'static [&'static str]> {
    if !shell_on() {
        return None;
    }
    Some(if DEVELOP.load(std::sync::atomic::Ordering::Relaxed) {
        &["File", "Edit", "Develop", "Photo", "Settings", "Tools", "View", "Window", "Help"]
    } else {
        &["File", "Edit", "Library", "Photo", "Metadata", "View", "Window", "Help"]
    })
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
    // Lightroom's groove: a black channel four points tall with the fill inside it and a light line under it
    let channel = egui::Rect::from_min_max(pos2(l, y - 2.5), pos2(r, y + 2.0));
    p.rect_filled(channel, 2.0, rgb(0x1f1f1f));
    p.line_segment([pos2(l + 1.5, y + 2.5), pos2(r - 1.5, y + 2.5)], Stroke::new(1.0, rgb(0x5c5c5c)));
    let (fl, fr) = (l + 1.0, r - 1.0);
    if let Some(stops) = crate::widgets::track_stops(kind).filter(|_| enabled) {
        let n = stops.len().max(2) - 1;
        let steps = 48;
        for i in 0..steps {
            let (a, b) = (i as f32 / steps as f32, (i + 1) as f32 / steps as f32);
            let seg = ((a * n as f32).floor() as usize).min(n);
            let local = a * n as f32 - seg as f32;
            let c = stops[seg].lerp_to_gamma(stops[(seg + 1).min(n)], local);
            p.rect_filled(egui::Rect::from_min_max(pos2(fl + (fr - fl) * a, y - 1.5), pos2(fl + (fr - fl) * b + 0.5, y + 1.0)), 0.0, c);
        }
    } else {
        p.rect_filled(egui::Rect::from_min_max(pos2(fl, y - 1.5), pos2(fr, y + 1.0)), 1.0, rgb(if enabled { 0x3d3d3d } else { 0x343434 }));
    }
    // Lightroom's ticks: short dark marks standing just over the groove, at eighths
    for i in 1..8 {
        let x = (track.left() + track.width() * i as f32 / 8.0).round() + 0.5;
        p.line_segment([pos2(x, y - 7.0), pos2(x, y - 4.0)], Stroke::new(1.0, rgb(0x262626)));
    }
    // the thumb: Lightroom's own image where this Mac has it, else the drawn teardrop
    if enabled && lrc::paint(p, if hot { "DarkSliderThumbOver" } else { "DarkSliderThumb" }, pos2(thumb_x.round() + 0.5, y - 0.5), 1.0) {
        return;
    }
    if !enabled && lrc::paint_tinted(p, "DarkSliderThumb", pos2(thumb_x.round() + 0.5, y - 0.5), 1.0, egui::Color32::from_white_alpha(120)) {
        return;
    }
    let (top, mid, bottom) = if !enabled { (0x6a, 0x62, 0x58) } else if hot { (0xd8, 0xc0, 0xa0) } else { (0xb0, 0x98, 0x74) };
    let x = thumb_x.round() + 0.5;
    let drop = |grow: f32| -> Vec<egui::Pos2> {
        let (w, tip, base) = (5.0 + grow, y - 8.0 - grow * 1.4, y + 5.5 + grow);
        let mut pts = vec![pos2(x, tip)];
        let cy = base - w;
        for k in 0..=14 {
            // from the right shoulder round the bottom to the left shoulder
            let a = -0.2 + (std::f32::consts::PI + 0.4) * k as f32 / 14.0;
            pts.push(pos2(x + w * a.cos(), cy + w * a.sin()));
        }
        pts
    };
    p.add(egui::Shape::convex_polygon(drop(1.0), rgb(0x161616), Stroke::NONE));
    let body = drop(0.0);
    let (y0, y1) = (y - 8.0, y + 5.5);
    let mut mesh = egui::Mesh::default();
    let shade = |py: f32| {
        let f = ((py - y0) / (y1 - y0)).clamp(0.0, 1.0);
        let v = if f < 0.5 { top as f32 + (mid as f32 - top as f32) * f * 2.0 } else { mid as f32 + (bottom as f32 - mid as f32) * (f - 0.5) * 2.0 };
        egui::Color32::from_gray(v as u8)
    };
    mesh.colored_vertex(pos2(x, y + 0.5), shade(y + 0.5));
    for q in &body {
        mesh.colored_vertex(*q, shade(q.y));
    }
    let n = body.len() as u32;
    for k in 0..n {
        mesh.add_triangle(0, 1 + k, 1 + (k + 1) % n);
    }
    p.add(egui::Shape::mesh(mesh));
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
/// values, reset) and shows Classic's groove, thumb and plain value. `glide` is the row's own id: it keeps the thumb's
/// glide.
pub(crate) fn paint_row(ui: &egui::Ui, g: RowGeometry, glide: egui::Id, kind: &lightcraft_develop::Track, enabled: bool, shown: &str) {
    use egui::pos2;
    let body = rgb(0x505050);
    let right = g.value.map_or(g.slider.right(), |v| v.right());
    let cover = egui::Rect::from_min_max(pos2(g.slider.left() - 1.0, g.slider.top() - 1.0), pos2(if g.typing { g.slider.right() } else { right + 1.0 }, g.slider.bottom() + 1.0));
    ui.painter().rect_filled(cover, 0.0, body);
    if let Some(v) = g.value.filter(|_| !g.typing) {
        ui.painter().rect_filled(v.expand(1.0), 0.0, body);
        let t = Tokens::get(ui.ctx());
        ui.painter().text(pos2(v.right() - 3.0, v.center().y + 1.0), egui::Align2::RIGHT_CENTER, value_text(shown), t.font(10.0), egui::Color32::from_black_alpha(150));
        ui.painter().text(pos2(v.right() - 4.0, v.center().y), egui::Align2::RIGHT_CENTER, value_text(shown), t.font(10.0), if enabled { rgb(0xc6c6c6) } else { rgb(0x7c7c7c) });
    }
    let half = (g.thumb.width() * 0.5).min(g.slider.width() * 0.5);
    let hot = enabled && ui.rect_contains_pointer(g.slider);
    // The handle glides to a value that changed under it (a reset, a preset, undo, a typed number), as Lightroom's
    // does; under the pointer's own drag it follows at once
    // Remembered per row (`glide`, the row's own id) and along its track, never by where the row is on screen: a
    // panel that scrolls brings a row to where another one was, and keyed by place it would glide from that row's
    // thumb. Kept from the track's left end, so a row that only moves (a scroll, a panel resize) never glides.
    let target = g.thumb.center().x - g.slider.left();
    let key = glide.with("classic-thumb-glide");
    let held = ui.input(|i| i.pointer.any_down());
    let last = ui.data_mut(|d| d.get_temp::<f32>(key));
    let x = match last {
        Some(from) if !held && (from - target).abs() > 0.5 && (from - target).abs() <= g.slider.width() => {
            // a critically eased step: about 110 ms to settle, whatever the frame rate
            let dt = ui.input(|i| i.stable_dt).min(0.05);
            let x = target + (from - target) * (-dt / 0.035).exp();
            ui.ctx().request_repaint();
            x
        }
        _ => target,
    };
    ui.data_mut(|d| d.insert_temp(key, x));
    paint_slider(ui, g.slider.shrink2(egui::vec2(half, 0.0)), kind, enabled, g.slider.left() + x, hot);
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
    });
    shape.knob = Some(craft::theme::KnobShape::Tab);
    shape.button_radius = Some(3.0);
    theme.shape = Some(shape);
    // Lightroom Classic's slider values are plain numbers on the panel: the value fields sit flat on the panel
    // body, with only a faint edge
    use craft::theme::{ColorToken as C, Rgba};
    // The framework's own widgets (the preset list, Snapshots, History, the tools' panels, dialogs) sit in
    // Lightroom's panel bodies: mid-grey #505050 fields, a light bar with dark text for the chosen row
    let g = |v: u8| Rgba::from(egui::Color32::from_gray(v));
    for (token, color) in [
        (C::SurfaceBackground, g(0x2e)),
        (C::SurfaceChrome, g(0x50)),
        (C::SurfacePanel, g(0x50)),
        (C::SurfaceRaised, g(0x58)),
        (C::SurfaceSunken, g(0x50)),
        (C::SurfaceControl, g(0x5e)),
        (C::TextNormal, g(0xe4)),
        (C::TextMuted, g(0xc4)),
        (C::TextFaint, g(0xa6)),
        (C::TextDisabled, g(0x7c)),
        (C::LineDivider, g(0x3a)),
        (C::LineBorder, g(0x44)),
        (C::LineControlEdge, g(0x2c)),
        (C::StateHover, g(0x5e)),
        (C::StatePressed, g(0x3c)),
        (C::StateSelected, g(0xcc)),
        (C::StateSelectedHover, g(0xd6)),
        (C::TextOnSelected, g(0x10)),
        // the highlighted row of a menu is the accent (Classic's near-white) under dark text, as Lightroom's light
        // menu bar: never light text on it
        (C::TextOnAccent, g(0x10)),
    ] {
        theme.pins.dark.colors.insert(token, color);
    }
}

/// How much smaller the widget library's type roles are set under the Classic shell (`app::shell::shell_sizes`).
pub const TEXT_SCALE: f32 = 0.88;

/// Lightroom Classic's text sizes: panel text is about 11 pt, captions 10, with tighter rows.
pub(crate) fn text_scale(s: &mut egui::Style) {
    use egui::{FontId, TextStyle};
    // Inter runs wider than Adobe Clean, so half a point under Lightroom's 11 sets lines of the same length
    s.text_styles.insert(TextStyle::Body, FontId::proportional(10.5));
    s.text_styles.insert(TextStyle::Button, FontId::proportional(10.5));
    s.text_styles.insert(TextStyle::Small, FontId::proportional(9.5));
    if let Some(h) = s.text_styles.get_mut(&TextStyle::Heading) {
        h.size = 13.0;
    }
    s.spacing.item_spacing = egui::vec2(5.0, 3.0);
    s.spacing.interact_size.y = 18.0;
}

/// The Classic theme's tokens over `base` (the shared metrics).
pub fn tokens(base: Tokens) -> Tokens {
    Tokens {
        chrome: rgb(0x000000),  // module picker, top and bottom bars
        canvas: rgb(0x929292),  // Lightroom Classic's default surround, as it measures on this Mac
        grid_bg: rgb(0x1e1e1e), // the grid behind the cells, lighter than desktop's black
        cell: rgb(0x262626),
        cell_selected: rgb(0x4e4e4e),
        skeleton: rgb(0x3c3c3c),
        ring_active: rgb(0xffffff),
        ring_inner: rgb(0x000000),
        ring_selected: rgb(0xdcdcdc),
        divider: rgb(0x111111), // the hairline between panels
        inset: rgb(0x2e2e2e),   // panel bodies: flat, Classic has no wells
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
    ("classic.toolbar", "T"),
    // B adds to the Quick Collection (the target collection); ⌘B shows it, ⌥⌘B saves it, ⇧⌘B empties it
    ("album.toggleTarget", "B"),
    ("album.showQuick", "Cmd+B"),
    ("classic.saveQuick", "Cmd+Alt+B"),
    ("album.clearQuick", "Cmd+Shift+B"),
    // develop and file
    ("develop.auto", "Cmd+U"),
    // Copy opens the Copy Settings dialog, as Lightroom's does (⇧⌘C too, see `ALIASES`); the plain copy keeps a key
    // of its own
    ("dialog.copySettings", "Cmd+C"),
    ("develop.copy", "Cmd+Alt+C"),
    // Paste is ⇧⌘V (⌘V too), Paste from Previous ⌥⌘V; Lightroom has no paste dialog key
    ("develop.paste", "Cmd+Shift+V"),
    ("develop.pastePrevious", "Cmd+Alt+V"),
    ("dialog.pasteSettings", ""),
    // ⌘N: New Snapshot in Develop, New Collection in Library (`shortcuts::CONTEXTUAL`)
    ("classic.newSnapshot", "Cmd+N"),
    // Develop: `.` / `,` choose the next / previous Basic setting (`=` / `-` move it)
    ("classic.nextSetting", "Period"),
    ("classic.previousSetting", "Comma"),
    // Photo ▸ Stacking: ⇧[ and ⇧] move a photo up and down its stack (S opens and closes it, ⇧S moves it to the top)
    ("stack.moveUp", "Shift+["),
    ("stack.moveDown", "Shift+]"),
    // Photo ▸ Delete Rejected Photos…
    ("classic.deleteRejected", "Cmd+Delete"),
    ("dialog.export", "Cmd+Shift+E"),
    // Classic has no key for these; their LightCraft keys now belong to the rows above (and ⇧= / ⇧- to [`ALIASES`],
    // which move the chosen setting Lightroom's larger amount)
    ("develop.increaseFocusedLarge", ""),
    ("develop.decreaseFocusedLarge", ""),
    ("panel.info", ""),
    ("panel.keywords", ""),
    ("photo.editInPhotoCraft", ""),
];

/// Second keys Lightroom Classic has, on while the Classic shell is on (`shortcuts` reads them with its own
/// `ALIASES`): ⇧⌘C is Copy Settings…, as Lightroom's menu says, while ⌘C (Brady's choice) stays its main key; ⌘V
/// keeps pasting now that Paste shows Lightroom's ⇧⌘V; ⇧= and ⇧- move a Develop setting Lightroom's larger amount, ⌥=
/// and ⌥- its smaller one.
pub const ALIASES: &[(&str, &str, &str)] = &[
    ("Cmd+Shift+C", "dialog.copySettings", "{}"),
    ("Cmd+V", "develop.paste", "{}"),
    ("Shift+=", "view.thumbSizeUp", r#"{"classicBig": true}"#),
    ("Shift+-", "view.thumbSizeDown", r#"{"classicBig": true}"#),
    ("Alt+=", "view.thumbSizeUp", r#"{"classicFine": true}"#),
    ("Alt+-", "view.thumbSizeDown", r#"{"classicFine": true}"#),
];

/// [`ALIASES`] while the Classic shell is on in `ctx`'s window, else none.
pub(crate) fn aliases(ctx: &egui::Context) -> &'static [(&'static str, &'static str, &'static str)] {
    if shell_on_in(ctx) { ALIASES } else { &[] }
}

/// A keymap holding [`KEYS`]: what a new settings file starts with.
pub fn keymap() -> Keymap {
    KEYS.iter().map(|(id, key)| ((*id).to_string(), (*key).to_string())).collect()
}

/// The first-run reset LightCraft Classic's own settings file (`ui-classic.json`) has had
/// (`AppSettings::classic_seed`). Raise it to start every installation's settings again as a first run once
/// more. (Since 0.22.1 Classic has a file of its own: upstream LightCraft's `ui.json`, which Classic up to
/// 0.22.0 also wrote, is only read for what [`carry_over`] takes.)
pub const SEED: u32 = 1;

/// Saved Classic settings that must start again as a first run: from before the current [`SEED`].
pub fn needs_reset(ui: &crate::state::UiState) -> bool {
    ui.settings.classic_seed < SEED
}

/// Start `fresh` (a first run's settings) from earlier settings: Classic's own file due a reset ([`needs_reset`]),
/// or upstream LightCraft's `ui.json` (also written by Classic up to 0.22.0). Only facts about the libraries and
/// the machine carry over: which library to open and the recent ones, the language, the GPU and window
/// compositing switches (one may be off because it crashed), the monitor profile, memory and preview limits,
/// and the external editors. The look, panels, keys and the Setup Assistant are a first run's.
pub fn carry_over(saved: crate::state::UiState, fresh: &mut crate::state::UiState) {
    let (from, to) = (saved.settings, &mut fresh.settings);
    to.library_path = from.library_path;
    to.recent_libraries = from.recent_libraries;
    to.recent_opened = from.recent_opened;
    to.at_launch = from.at_launch;
    to.gpu = from.gpu;
    to.compose_window = from.compose_window;
    to.display_profile = from.display_profile;
    to.memory_mb = from.memory_mb;
    to.preview_limit = from.preview_limit;
    to.external_editor = from.external_editor;
    to.external_file = from.external_file;
    to.photocraft_path = from.photocraft_path;
    to.photocraft_file = from.photocraft_file;
    fresh.language = saved.language;
}

/// LightCraft Classic never seeds demo photos; take out those an earlier build (upstream, or Classic up to
/// 0.22.0) put in the library `session` just opened. Called at launch and on every library switch; does
/// nothing to a library without them.
pub fn sweep_demo(session: &mut lightcraft_engine::Session) {
    if session.library.as_ref().is_none_or(|l| !l.on_disk) {
        return;
    }
    match lightcraft_engine::demo::remove(session) {
        Ok(0) => {}
        Ok(n) => log::info!("{n} demo photos taken out of the library (LightCraft Classic starts libraries empty)"),
        Err(e) => log::warn!("the demo photos couldn't be taken out of the library: {e}"),
    }
}

/// What a first run of LightCraft Classic starts with: the Classic theme (dark) and layout, with
/// the left panel group showing and the Setup Assistant due, when there was no settings file
/// (`fresh`) or the file [`needs_reset`], and the Classic keys when the keymap holds none of the
/// user's own. Once seeded, the user's own choices stay. Upstream's defaults are left as they are,
/// so its tests and a merged upstream keep passing.
pub fn seed(ui: &mut crate::state::UiState, fresh: bool) {
    if fresh || needs_reset(ui) {
        ui.settings.dark_theme = crate::state::DarkTheme::Classic;
        ui.settings.appearance_mode = crate::state::AppearanceMode::Dark;
        ui.settings.classic_layout = true;
        ui.left_panel = true;
        // no version seen: the window opens with the Setup Assistant (`app::frame`)
        ui.seen_version = None;
    }
    ui.settings.classic_seed = SEED;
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

    /// No Classic alias is the key of another command, so an alias never fires a second command.
    #[test]
    fn classic_aliases_do_not_collide() {
        let keymap = keymap();
        for (sc, id, _) in ALIASES {
            assert!(find_bindable(id).is_some(), "unknown command {id}");
            let key = parse(sc).unwrap_or_else(|| panic!("{sc} is not a key"));
            for b in bindable() {
                if b.id != *id {
                    assert_ne!(shortcut_of(&keymap, b.id).and_then(parse), Some(key), "{sc} ({id}) is also {}'s key", b.id);
                }
            }
            assert!(!crate::shortcuts::ALIASES.iter().any(|(other, _, _)| parse(other) == Some(key)), "{sc} is an alias already");
        }
    }

    /// Lightroom's paste keys: ⇧⌘V pastes, ⌥⌘V pastes from the previous photo, and nothing opens a paste dialog.
    #[test]
    fn pastes_like_lightroom() {
        let keymap = keymap();
        assert_eq!(shortcut_of(&keymap, "develop.paste"), Some("Cmd+Shift+V"));
        assert_eq!(shortcut_of(&keymap, "develop.pastePrevious"), Some("Cmd+Alt+V"));
        assert_eq!(shortcut_of(&keymap, "dialog.pasteSettings"), None);
        assert_eq!(shortcut_of(&keymap, "dialog.copySettings"), Some("Cmd+C"));
        assert_eq!(shortcut_of(&keymap, "album.toggleTarget"), Some("B"));
        assert_eq!(shortcut_of(&keymap, "tool.brush"), Some("K"));
        // ⌘N is both, told apart by the module
        assert_eq!(shortcut_of(&keymap, "classic.newSnapshot"), Some("Cmd+N"));
        assert_eq!(shortcut_of(&keymap, "dialog.newAlbum"), Some("Cmd+N"));
    }

    /// Seeding leaves a keymap the user has touched alone.
    #[test]
    fn seeding_respects_a_users_keymap() {
        let mut s = crate::state::UiState::default();
        s.settings.keymap.insert("panel.crop".into(), "Shift+R".into());
        s.settings.classic_seed = SEED;
        seed(&mut s, false);
        assert_eq!(s.settings.keymap.len(), 1);
        assert_eq!(s.settings.dark_theme, crate::state::DarkTheme::default(), "a settings file Classic has opened keeps its theme");
        let mut fresh = crate::state::UiState::default();
        seed(&mut fresh, true);
        assert_eq!(fresh.settings.keymap, keymap());
        assert_eq!(fresh.settings.dark_theme, crate::state::DarkTheme::Classic);
        assert!(fresh.settings.classic_layout);
        assert!(fresh.left_panel);
    }

    /// Brady, 13 Dec 2026: a fresh install of Classic didn't open in the Classic theme. Upstream LightCraft
    /// shares the settings folder, so its `ui.json` (Charcoal, no Classic layout, maybe light) was already there
    /// and the first run wasn't counted as one. Such a file, or one from a Classic build before the reset,
    /// starts again as a first run once (Classic look, Setup Assistant, only the library and language kept);
    /// a theme the user picks afterwards stays.
    #[test]
    fn a_settings_file_classic_never_opened_gets_the_classic_look() {
        let upstream: crate::state::UiState = serde_json::from_value(serde_json::json!({
            "seenVersion": "0.22.0",
            "settings": {"darkTheme": "charcoal", "appearanceMode": "light", "classicLayout": false,
                         "libraryPath": "/Volumes/Photos/My Library", "thumbSize": 300}
        }))
        .expect("an upstream settings file reads");
        assert!(needs_reset(&upstream), "upstream files have no Classic seed");
        // the app's path: a first run's settings with the library carried over
        let mut s = crate::state::UiState::default();
        let language = upstream.language;
        carry_over(upstream, &mut s);
        seed(&mut s, true);
        assert_eq!(s.settings.dark_theme, crate::state::DarkTheme::Classic);
        assert_eq!(s.settings.appearance_mode, crate::state::AppearanceMode::Dark);
        assert!(s.settings.classic_layout && s.left_panel && !needs_reset(&s));
        assert_eq!(s.seen_version, None, "the Setup Assistant is due");
        assert_eq!(s.settings.library_path, "/Volumes/Photos/My Library");
        assert_eq!(s.language, language);
        // seeding such a file in place does the same for the look and the Setup Assistant
        let mut in_place: crate::state::UiState =
            serde_json::from_value(serde_json::json!({"seenVersion": "0.22.0", "settings": {"darkTheme": "charcoal", "classicLayout": true}}))
                .unwrap();
        seed(&mut in_place, false);
        assert_eq!(in_place.settings.dark_theme, crate::state::DarkTheme::Classic);
        assert_eq!(in_place.seen_version, None);
        // the user picks another theme; the next launch keeps it
        s.settings.dark_theme = crate::state::DarkTheme::Midnight;
        let saved: crate::state::UiState = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
        let mut again = saved;
        seed(&mut again, false);
        assert_eq!(again.settings.dark_theme, crate::state::DarkTheme::Midnight);
    }
}

/// Lightroom's mark before a preset's name in the Presets panel: a small framed list. Drawn only under the Classic
/// shell.
pub fn preset_mark(ui: &egui::Ui, row: egui::Rect, selected: bool) {
    if !compact_sliders(ui.ctx()) || !ui.is_rect_visible(row) {
        return;
    }
    if lrc::paint(ui.painter(), "presettemplate", egui::pos2(row.left() + 22.0, row.center().y), 0.68) {
        return;
    }
    let ink = if selected { rgb(0x202020) } else { rgb(0xa8a8a8) };
    let r = egui::Rect::from_center_size(egui::pos2(row.left() + 22.0, row.center().y), egui::vec2(11.0, 9.0));
    let p = ui.painter();
    p.rect_stroke(r, egui::CornerRadius::ZERO, egui::Stroke::new(1.0, ink), egui::StrokeKind::Inside);
    p.line_segment([egui::pos2(r.left() + 3.5, r.top()), egui::pos2(r.left() + 3.5, r.bottom())], egui::Stroke::new(1.0, ink));
    for dy in [3.0, 5.5] {
        p.line_segment([egui::pos2(r.left(), r.top() + dy), egui::pos2(r.right(), r.top() + dy)], egui::Stroke::new(1.0, ink));
    }
}
