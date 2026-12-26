//! LightCraft Classic: a card or camera put in, said quietly. Lightroom opens its Import window over whatever is being
//! done; here the identity plate says it instead ("EOS_DIGITAL · 248 photos" over Import… and ✕), until the card is
//! taken out, imported or waved away. Nothing takes the focus, nothing times out, and a card waved away stays quiet
//! when it is put back (until it has new photos on it). Settings ▸ Import ▸ Cameras and Cards chooses: Do nothing,
//! Show a notice (the default), or Open the import window, which it only does when nothing else is going on (no
//! dialog, no import, no slider held, no text being typed, the window in front); otherwise it is a notice too.
//!
//! The engine half (what is on a card, its fingerprint, the memory of dismissed cards) is
//! `lightcraft_engine::classic_cards`. Cards that were in when the app started are not announced.

use std::sync::{Arc, Mutex};

use egui::{Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_engine::classic_cards::{self as engine, Kind, Memory, Summary};
use lightcraft_engine::devices::Device;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::rgb;
use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::register;

/// What a card put in does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CardAction {
    Off,
    Notice,
    Open,
}

impl CardAction {
    pub const ALL: [(CardAction, &'static str); 3] =
        [(CardAction::Off, "Do nothing"), (CardAction::Notice, "Show a notice"), (CardAction::Open, "Open the import window")];
}

/// Settings ▸ Import ▸ Cameras and Cards under the Classic layout (saved with the app settings).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CardPrefs {
    /// `None` until chosen: then upstream's "Show the import review when a camera or card is connected" decides (on:
    /// Open, off: Notice).
    pub action: Option<CardAction>,
    /// Also removable drives with photos and no `DCIM` folder.
    pub drives: bool,
}

/// How often removable drives without `DCIM` are looked through (when asked for).
const DRIVES_EVERY: f64 = 30.0;

/// The card notices' state (on the app).
#[derive(Default)]
pub struct Cards {
    /// The volumes seen (`None` until the first device scan has landed: what is in then is not announced).
    known: Option<Vec<String>>,
    /// Volumes being read on a worker.
    reading: Vec<String>,
    /// What the workers found.
    found: Arc<Mutex<Vec<(Device, Summary)>>>,
    /// The notices, oldest first.
    pub shown: Vec<(Device, Summary)>,
    memory: Option<Memory>,
    /// The removable-drive look: when last started, and whether one is running.
    drives_at: Option<f64>,
    drives_busy: Arc<std::sync::atomic::AtomicBool>,
    /// The first drive look's drives are not announced either.
    drives_baseline: bool,
    /// Removable drives (no `DCIM`) already noted, while they are mounted.
    drives_seen: Vec<String>,
}

impl Cards {
    fn memory(&mut self) -> &mut Memory {
        self.memory.get_or_insert_with(|| engine::memory_path().map(|p| Memory::load(&p)).unwrap_or_default())
    }

    fn save_memory(&mut self) {
        if let (Some(m), Some(p)) = (self.memory.as_ref(), engine::memory_path())
            && let Err(e) = m.save(&p)
        {
            log::warn!("card memory: {e}");
        }
    }

    fn remember(&mut self, s: &Summary, kind: Kind) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        self.memory().remember(s, kind, now);
        self.save_memory();
    }
}

/// What a card put in does now (the Classic setting, else upstream's switch).
pub fn action(app: &LightcraftApp) -> CardAction {
    app.ui.settings.classic_cards.action.unwrap_or(if app.session.import_defaults.show_on_card { CardAction::Open } else { CardAction::Notice })
}

/// Whether the import window may open by itself now: nothing else is open or running, no slider is held, no text is
/// being typed, no button is down and the window is in front.
pub fn may_open(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    app.import.is_none()
        && app.scan.is_none()
        && app.sync_run.is_none()
        && app.lightroom.is_none()
        && app.ui.dialog.is_none()
        && app.review_pending.is_none()
        && app.ui.classic_setup.is_none()
        && app.ui.classic_copy.is_none()
        && app.quit_prompt.is_none()
        && app.session.interaction.is_none()
        && !ctx.egui_wants_keyboard_input()
        && !ctx.input(|i| i.pointer.any_down())
        && ctx.input(|i| i.focused)
}

/// Read a volume on a worker thread.
fn read(cards: &mut Cards, d: Device) {
    cards.reading.push(d.root.clone());
    let found = cards.found.clone();
    let job = move || {
        let s = engine::summary(&d.name, std::path::Path::new(&d.path), 4);
        found.lock().unwrap_or_else(|e| e.into_inner()).push((d, s));
    };
    if std::thread::Builder::new().name("classic-card".into()).spawn(job).is_err() {
        log::warn!("card: can't start a thread to read it");
    }
}

/// Each frame under the Classic layout: notice cards that come and go, read new ones, and show, open or skip them.
pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    if action(app) == CardAction::Off {
        // (nothing is looked for; cards in when it's turned back on are not announced)
        app.classic_cards.shown.clear();
        app.classic_cards.known = None;
        return;
    }
    lightcraft_engine::devices::set_cheap_polling(true);
    let Some(now) = lightcraft_engine::devices::devices_scanned() else {
        ctx.request_repaint_after(lightcraft_engine::devices::MAX_AGE);
        return;
    };
    ctx.request_repaint_after(lightcraft_engine::devices::MAX_AGE);
    let act = action(app);
    let time = ctx.input(|i| i.time);
    let mut cards = std::mem::take(&mut app.classic_cards);
    // removable drives without DCIM, when asked for: looked through now and then on a worker
    if app.ui.settings.classic_cards.drives {
        let due = cards.drives_at.is_none_or(|t| time - t >= DRIVES_EVERY);
        if due && !cards.drives_busy.swap(true, std::sync::atomic::Ordering::SeqCst) {
            cards.drives_at = Some(time);
            cards.drives_seen.retain(|r| std::path::Path::new(r).is_dir());
            let (found, busy, list) = (cards.found.clone(), cards.drives_busy.clone(), now.clone());
            let baseline = !cards.drives_baseline;
            cards.drives_baseline = true;
            let job = move || {
                let drives = engine::photo_drives(&list);
                let mut f = found.lock().unwrap_or_else(|e| e.into_inner());
                // the first look only notes what is in (marked by an empty fingerprint)
                f.extend(drives.into_iter().map(|(d, mut s)| {
                    if baseline {
                        s.fingerprint.clear();
                    }
                    (d, s)
                }));
                busy.store(false, std::sync::atomic::Ordering::SeqCst);
            };
            if std::thread::Builder::new().name("classic-drives".into()).spawn(job).is_err() {
                cards.drives_busy.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
    } else {
        cards.drives_seen.clear();
        cards.drives_baseline = false;
    }
    let roots: Vec<String> = now.iter().map(|d| d.root.clone()).collect();
    let known = cards.known.get_or_insert_with(|| roots.clone());
    // taken out: forgotten, its notice gone (a drive's notice goes when the drive look no longer sees it)
    known.retain(|r| roots.contains(r));
    let seen = &cards.drives_seen;
    cards.shown.retain(|(d, _)| roots.contains(&d.root) || (is_drive(d) && seen.contains(&d.root)));
    cards.reading.retain(|r| roots.contains(r));
    // put in: read it
    let new: Vec<Device> = now.into_iter().filter(|d| !cards.known.as_ref().is_some_and(|k| k.contains(&d.root)) && !cards.reading.contains(&d.root)).collect();
    for d in new {
        read(&mut cards, d);
    }
    // read: decide
    let done: Vec<(Device, Summary)> = std::mem::take(&mut *cards.found.lock().unwrap_or_else(|e| e.into_inner()));
    for (d, s) in done {
        cards.reading.retain(|r| *r != d.root);
        if is_drive(&d) {
            // a drive without DCIM: noted once while it is mounted (the first look's only noted)
            if cards.drives_seen.contains(&d.root) {
                continue;
            }
            cards.drives_seen.push(d.root.clone());
        } else {
            let known = cards.known.get_or_insert_with(Vec::new);
            if !known.contains(&d.root) {
                known.push(d.root.clone());
            }
        }
        if s.fingerprint.is_empty() || s.photos == 0 || cards.memory().knows(&s.fingerprint) {
            continue;
        }
        if cards.shown.iter().any(|(x, _)| x.root == d.root) {
            continue;
        }
        if act == CardAction::Open && may_open(app, ctx) {
            cards.remember(&s, Kind::Imported);
            app.classic_cards = cards;
            open_import(app, &d);
            cards = std::mem::take(&mut app.classic_cards);
            continue;
        }
        cards.shown.push((d, s));
    }
    // imported from the menu or the toolbar meanwhile: the notice has said what it had to
    if let Some(crate::state::Dialog::Import { opts }) = &app.ui.dialog {
        let gone: Vec<Summary> = cards.shown.iter().filter(|(d, _)| opts.sources.iter().any(|s| s.starts_with(&d.root))).map(|(_, s)| s.clone()).collect();
        for s in gone {
            cards.shown.retain(|(_, x)| x.fingerprint != s.fingerprint);
            cards.remember(&s, Kind::Imported);
        }
    }
    app.classic_cards = cards;
}

/// A removable drive without `DCIM` (its photos are under its root).
fn is_drive(d: &Device) -> bool {
    d.path == d.root
}

fn open_import(app: &mut LightcraftApp, d: &Device) {
    if let Err(e) = app.run("file.addFromDevice", json!({"path": d.path})) {
        log::warn!("import from {}: {e}", d.name);
    }
}

/// Import… on the notice `k`: the import window for that card.
pub fn import(app: &mut LightcraftApp, k: usize) -> Result<Value, String> {
    if k >= app.classic_cards.shown.len() {
        return Err(format!("no card notice {k}"));
    }
    let (d, s) = app.classic_cards.shown.remove(k);
    app.classic_cards.remember(&s, Kind::Imported);
    open_import(app, &d);
    Ok(json!({"volume": d.name, "path": d.path}))
}

/// ✕ on the notice `k`: gone, and this card stays quiet until it has new photos.
pub fn dismiss(app: &mut LightcraftApp, k: usize) -> Result<Value, String> {
    if k >= app.classic_cards.shown.len() {
        return Err(format!("no card notice {k}"));
    }
    let (d, s) = app.classic_cards.shown.remove(k);
    app.classic_cards.remember(&s, Kind::Dismissed);
    Ok(json!({"volume": d.name}))
}

/// Settings ▸ Import ▸ Forget Dismissed Cards.
pub fn forget(app: &mut LightcraftApp) -> usize {
    let n = app.classic_cards.memory().forget_dismissed();
    app.classic_cards.save_memory();
    n
}

pub fn dismissed(app: &mut LightcraftApp) -> usize {
    app.classic_cards.memory().dismissed()
}

fn state_json(app: &LightcraftApp) -> Value {
    json!({
        "action": action(app),
        "drives": app.ui.settings.classic_cards.drives,
        "notices": app.classic_cards.shown.iter().map(|(d, s)| json!({"volume": d.name, "path": d.path, "photos": s.photos, "bytes": s.bytes, "newest": s.newest, "fingerprint": s.fingerprint})).collect::<Vec<_>>(),
        "known": app.classic_cards.known,
        "reading": app.classic_cards.reading,
    })
}

/// `classic.cards.check {fresh?, announce?}`: the notices; `fresh` looks through the volumes now (and reads new cards on
/// this thread), `announce` treats the cards that are in as just put in (tests, scripts).
pub fn check(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    if p.get("announce").and_then(Value::as_bool) == Some(true) {
        app.classic_cards.known = Some(Vec::new());
        app.classic_cards.shown.clear();
    }
    if p.get("fresh").and_then(Value::as_bool) == Some(true) {
        let now = lightcraft_engine::devices::devices_now();
        let cards = &mut app.classic_cards;
        let known = cards.known.get_or_insert_with(Vec::new).clone();
        for d in now.into_iter().filter(|d| !known.contains(&d.root) && !cards.reading.contains(&d.root)) {
            let s = engine::summary(&d.name, std::path::Path::new(&d.path), 4);
            cards.found.lock().unwrap_or_else(|e| e.into_inner()).push((d, s));
        }
        if let Some(ctx) = app.tasks.repaint.clone() {
            ctx.request_repaint();
        }
    }
    Ok(state_json(app))
}

/// A small memory card: a rectangle with the top-right corner cut, three contacts.
fn card_glyph(p: &egui::Painter, c: egui::Pos2, ink: egui::Color32) {
    let (w, h) = (8.0, 10.5);
    let l = c.x - w / 2.0;
    let t = c.y - h / 2.0;
    let pts = vec![pos2(l, t), pos2(l + w - 2.6, t), pos2(l + w, t + 2.6), pos2(l + w, t + h), pos2(l, t + h), pos2(l, t)];
    p.add(egui::Shape::line(pts, Stroke::new(1.0, ink)));
    for k in 0..3 {
        let x = l + 1.8 + k as f32 * 1.6;
        p.line_segment([pos2(x, t + 1.6), pos2(x, t + 3.6)], Stroke::new(0.9, ink));
    }
}

/// A small dim pill button in the plate; whether it was clicked.
fn pill(ui: &mut egui::Ui, t: &Tokens, id: &str, label: &str, r: Rect) -> bool {
    let resp = ui.interact(r, egui::Id::unique(("classic-card-pill", id)), Sense::click());
    register(ui, id, r);
    let hot = resp.hovered();
    let p = ui.painter();
    p.rect(r, CornerRadius::same(4), if hot { rgb(0x4a4a4a) } else { rgb(0x2c2c2c) }, Stroke::new(1.0, rgb(0x555555)), StrokeKind::Inside);
    p.text(r.center(), Align2::CENTER_CENTER, label, t.font(10.0), if hot { rgb(0xf0f0f0) } else { rgb(0xc8c8c8) });
    resp.clicked()
}

/// The ✕ that waves a card away: a dim disc with a cross, lit under the pointer.
fn dismiss_button(ui: &mut egui::Ui, id: &str, c: egui::Pos2) -> bool {
    let r = Rect::from_center_size(c, vec2(14.0, 14.0));
    let resp = ui.interact(r, egui::Id::unique(("classic-card-dismiss", id)), Sense::click()).on_hover_text(crate::i18n::tr("Not now"));
    register(ui, id, r);
    let hot = resp.hovered();
    let p = ui.painter();
    p.circle_filled(c, 5.5, if hot { rgb(0x9a9a9a) } else { rgb(0x4e4e4e) });
    let k = Stroke::new(1.2, if hot { rgb(0x101010) } else { rgb(0x1c1c1c) });
    p.line_segment([c + vec2(-2.2, -2.2), c + vec2(2.2, 2.2)], k);
    p.line_segment([c + vec2(-2.2, 2.2), c + vec2(2.2, -2.2)], k);
    resp.clicked()
}

fn line_of(d: &Device, s: &Summary) -> String {
    let n = s.photos;
    let photos = if n == 1 { crate::i18n::tr("1 photo").to_string() } else { crate::i18n::tr_format!("{n} photos", n = n) };
    format!("{} · {}{}", d.name, photos, if s.truncated { "+" } else { "" })
}

/// The plate's two lines while a card is waiting: its name and photo count over Import… and ✕ (several: "+1", a click
/// lists them all). Returns whether it drew (no card waiting: the plate draws its usual lines).
pub(crate) fn plate(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, x: f32, full: Rect) -> bool {
    if app.classic_cards.shown.is_empty() {
        return false;
    }
    let p = ui.painter().clone();
    let top_y = full.center().y - 9.0;
    let n = app.classic_cards.shown.len();
    let (d, s) = app.classic_cards.shown[n - 1].clone();
    let ink = rgb(0xb4b4b4);
    card_glyph(&p, pos2(x + 4.0, top_y), ink);
    let name_w = 190.0;
    let text = line_of(&d, &s);
    let g = p.layout_no_wrap(text.clone(), t.font(9.5), ink);
    let room = name_w - 14.0 - if n > 1 { 24.0 } else { 0.0 };
    p.with_clip_rect(Rect::from_min_max(pos2(x + 12.0, top_y - 8.0), pos2(x + 12.0 + room, top_y + 8.0))).galley(pos2(x + 12.0, top_y - g.size().y / 2.0), g, ink);
    register(ui, "label:classicCard", Rect::from_min_size(pos2(x, top_y - 7.0), vec2(name_w, 14.0)));
    let mut act: Option<(bool, usize)> = None;
    if n > 1 {
        let more = Rect::from_min_size(pos2(x + name_w - 22.0, top_y - 7.0), vec2(22.0, 14.0));
        let resp = ui.interact(more, egui::Id::unique("classic-card-more"), Sense::click()).on_hover_text(crate::i18n::tr("Every card"));
        register(ui, "classicCardMore", more);
        p.text(more.center(), Align2::CENTER_CENTER, format!("+{}", n - 1), t.font(9.0), if resp.hovered() { rgb(0xe0e0e0) } else { rgb(0x8a8a8a) });
        egui::Popup::menu(&resp).show(|ui| {
            ui.set_min_width(260.0);
            for (k, (d, s)) in app.classic_cards.shown.iter().enumerate().rev() {
                let (r, _) = ui.allocate_exact_size(vec2(260.0, 24.0), Sense::hover());
                let pp = ui.painter().clone();
                card_glyph(&pp, pos2(r.left() + 10.0, r.center().y), ink);
                pp.text(pos2(r.left() + 20.0, r.center().y), Align2::LEFT_CENTER, line_of(d, s), t.font(10.5), rgb(0xd0d0d0));
                if pill(ui, t, &format!("classicCardImport:{k}"), crate::i18n::tr("Import…"), Rect::from_min_size(pos2(r.right() - 76.0, r.center().y - 8.0), vec2(52.0, 16.0))) {
                    act = Some((true, k));
                }
                if dismiss_button(ui, &format!("classicCardDismiss:{k}"), pos2(r.right() - 11.0, r.center().y)) {
                    act = Some((false, k));
                }
            }
        });
    }
    // Import… where the library's name was, the ✕ after it
    let y = full.center().y + 7.0;
    let b = Rect::from_min_size(pos2(x, y - 8.0), vec2(58.0, 16.0));
    if pill(ui, t, "classicCardImport", crate::i18n::tr("Import…"), b) {
        act = Some((true, n - 1));
    }
    if dismiss_button(ui, "classicCardDismiss", pos2(b.right() + 12.0, y)) {
        act = Some((false, n - 1));
    }
    let bytes = s.bytes as f64;
    let size = if s.bytes == 0 {
        String::new()
    } else if bytes >= 1e9 {
        format!("{:.1} GB", bytes / 1e9)
    } else {
        format!("{:.0} MB", (bytes / 1e6).max(1.0))
    };
    p.text(pos2(b.right() + 24.0, y), Align2::LEFT_CENTER, size, t.font(9.0), rgb(0x7a7a7a));
    match act {
        Some((true, k)) => drop(import(app, k)),
        Some((false, k)) => drop(dismiss(app, k)),
        None => {}
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_follows_upstreams_switch_until_one_is_made() {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), crate::Services { png: None, ..Default::default() });
        app.session.import_defaults.show_on_card = false;
        assert_eq!(action(&app), CardAction::Notice, "the default: a notice");
        app.session.import_defaults.show_on_card = true;
        assert_eq!(action(&app), CardAction::Open, "the review was set to open by itself: so does the import window");
        app.ui.settings.classic_cards.action = Some(CardAction::Off);
        assert_eq!(action(&app), CardAction::Off);
    }

    #[test]
    fn the_import_window_opens_by_itself_only_when_nothing_else_is_going_on() {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), crate::Services { png: None, ..Default::default() });
        let ctx = egui::Context::default();
        let run = |ctx: &egui::Context, focused: bool| {
            let input = egui::RawInput { focused, ..Default::default() };
            ctx.run_ui(input, |_| {}).textures_delta.clear();
        };
        run(&ctx, true);
        assert!(may_open(&app, &ctx));
        run(&ctx, false);
        assert!(!may_open(&app, &ctx), "the window is behind another app's");
        run(&ctx, true);
        app.ui.dialog = Some(crate::state::Dialog::About);
        assert!(!may_open(&app, &ctx), "a dialog is open");
        app.ui.dialog = None;
        // a text field with the focus
        let field = egui::Id::unique("typing");
        ctx.run_ui(egui::RawInput { focused: true, ..Default::default() }, |ui| {
            let mut s = String::new();
            let r = ui.add(egui::TextEdit::singleline(&mut s).id(field));
            r.request_focus();
        }).textures_delta.clear();
        ctx.run_ui(egui::RawInput { focused: true, ..Default::default() }, |ui| {
            let mut s = String::new();
            ui.add(egui::TextEdit::singleline(&mut s).id(field));
        }).textures_delta.clear();
        assert!(!may_open(&app, &ctx), "text is being typed");
    }
}
