//! LightCraft Classic: the library backs itself up. Lightroom asks at quit ("Back Up Catalog") once a week; here the
//! default is a quiet daily backup made in the background while nothing else is going on (a minute without input,
//! no dialog, no import, no task running), shown in the identity plate as any task is ("Backing up library" over its
//! bar, with ✕) and then for a few seconds as "Library backed up · 14:02". Settings ▸ Catalog chooses how often, where,
//! how many to keep, whether each is tested, and whether to be asked at quit instead (Lightroom's sheet:
//! Skip Until Tomorrow, Skip This Time, Back Up). A backup that fails says so once, in a toast, and is tried again later.
//!
//! The engine half (the zip, its test, rotation, the settings file in the library) is
//! `lightcraft_engine::classic_backup`; this is when it runs and what is shown.

use std::path::PathBuf;

use egui::{Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_engine::classic_backup::{self as engine, AtQuit, Interval, Mode, Settings};
use serde_json::{Value, json};

use super::rgb;
use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::register;

/// Seconds without input (and with nothing else going on) before a due backup starts by itself.
const IDLE: f64 = 60.0;
/// How long "Library backed up · 14:02" stays in the plate.
const FLASH: f64 = 6.0;
/// How often the settings file is read again while nothing has changed it here.
const RELOAD: f64 = 30.0;

/// The quit sheet.
#[derive(Clone, Debug, Default)]
pub struct Sheet {
    /// A background backup long overdue: only a line of progress with Skip (no questions).
    pub quick: bool,
    /// The backup it started is running.
    pub running: bool,
    /// What went wrong, shown in the sheet (Quit Anyway or Cancel then).
    pub error: Option<String>,
    /// The interval as chosen in the sheet (saved when Back Up or a Skip is pressed).
    pub interval: Option<Interval>,
    /// Esc or Return, taken for the sheet by [`take_keys`] and answered when it is next drawn.
    pub key: Option<egui::Key>,
}

/// The sheet's keys, from the keyboard shortcuts (which do nothing else while it is up): an Escape no component
/// took reaches the app as the window's Cancel (the runtime keeps it from egui's input), and Return. An open menu
/// (the interval's) keeps its own Esc.
pub fn take_keys(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(sheet) = app.classic_backup.sheet.as_mut() else { return };
    if sheet.key.is_some() || egui::Popup::is_any_open(ctx) || craft::ui::runtime::overlay::any_open(ctx, craft::ui::runtime::overlay::OpenFilter::Keys) {
        return;
    }
    use craft::ui::runtime::keys::{Intent, with_window_intents};
    if with_window_intents(ctx, false, |w| w.take(Intent::Cancel)) {
        sheet.key = Some(egui::Key::Escape);
        return;
    }
    for k in [egui::Key::Escape, egui::Key::Enter] {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k)) {
            sheet.key = Some(k);
            return;
        }
    }
}

/// The backups' state on the app.
#[derive(Default)]
pub struct Backup {
    /// A backup of this library finished this session (quitting doesn't ask again).
    pub ran: bool,
    /// The running backup was started in the background (quitting stops it without asking).
    pub background: bool,
    /// The plate's passing line, and until when.
    pub flash: Option<(String, f64)>,
    /// When there was last input (or something going on).
    busy_at: f64,
    /// The open library's settings, as last read (library, settings, when read).
    settings: Option<(PathBuf, Settings, f64)>,
    pub sheet: Option<Sheet>,
    /// The sheet was answered: the next close goes through.
    decided: bool,
}

/// The open library's folder, when it is one on disk.
pub fn library(app: &LightcraftApp) -> Option<PathBuf> {
    app.session.library.as_ref().filter(|l| l.on_disk).map(|l| l.dir.clone())
}

/// The idle time before a due backup starts (`LIGHTCRAFT_CLASSIC_BACKUP_IDLE` seconds: tests and scripts).
fn idle_needed() -> f64 {
    std::env::var("LIGHTCRAFT_CLASSIC_BACKUP_IDLE").ok().and_then(|v| v.parse().ok()).unwrap_or(IDLE)
}

fn settings(app: &mut LightcraftApp, now: f64) -> Option<Settings> {
    let lib = library(app)?;
    let fresh = app.classic_backup.settings.as_ref().is_some_and(|(l, _, at)| *l == lib && now - at < RELOAD);
    if !fresh {
        let s = engine::load(&lib);
        app.classic_backup.settings = Some((lib, s, now));
    }
    app.classic_backup.settings.as_ref().map(|(_, s, _)| s.clone())
}

/// Read the settings file again at the next look (it was changed here).
pub fn reload(app: &mut LightcraftApp) {
    app.classic_backup.settings = None;
}

/// Something is going on that a backup should wait for.
fn busy(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    app.import.is_some()
        || app.scan.is_some()
        || app.sync_run.is_some()
        || app.lightroom.is_some()
        || app.ui.dialog.is_some()
        || app.review_pending.is_some()
        || app.session.interaction.is_some()
        || !app.session.activity.list().is_empty()
        || ctx.input(|i| i.pointer.any_down() || !i.events.is_empty())
}

/// Each frame under the Classic layout: collect a finished backup, and start a due one when the app has been idle.
pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    let time = ctx.input(|i| i.time);
    if let Some((lib, r)) = engine::take_finished() {
        finished(app, ctx, lib, r, time);
    }
    if engine::running().is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    if app.classic_backup.flash.as_ref().is_some_and(|(_, until)| time >= *until) {
        app.classic_backup.flash = None;
    }
    if busy(app, ctx) {
        app.classic_backup.busy_at = time;
    }
    if engine::running().is_some() || app.classic_backup.sheet.is_some() {
        return;
    }
    let Some(set) = settings(app, time) else { return };
    if set.mode != Mode::Background || !set.due_in_background(engine::now_secs()) {
        return;
    }
    let wait = idle_needed() - (time - app.classic_backup.busy_at);
    if wait > 0.0 {
        // (no input comes while the app sits idle: look again then)
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait.max(0.5)));
        return;
    }
    match engine::start(&mut app.session, None) {
        Ok(()) => {
            app.classic_backup.background = true;
            ctx.request_repaint();
        }
        Err(e) => {
            log::info!("background backup not started: {e}");
            // (looked at again after another idle minute)
            app.classic_backup.busy_at = time;
        }
    }
}

fn finished(app: &mut LightcraftApp, ctx: &egui::Context, lib: PathBuf, r: Result<engine::Outcome, String>, time: f64) {
    let background = std::mem::take(&mut app.classic_backup.background);
    reload(app);
    let ours = library(app).is_some_and(|l| l == lib);
    match &r {
        Ok(o) => {
            if ours {
                app.classic_backup.ran = true;
            }
            let at = engine::local_time(engine::now_secs(), "%H:%M");
            app.classic_backup.flash = Some((crate::i18n::tr_format!("Library backed up · {at}", at = at), time + FLASH));
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(FLASH));
            if ours && engine::load(&lib).optimize {
                app.session.compact_soon();
            }
            log::info!("library backed up: {} ({} photos, {} bytes, tested {})", o.zip.display(), o.photos, o.bytes, o.verified);
        }
        Err(e) if e == "cancelled" => {}
        Err(e) => {
            log::warn!("library backup failed: {e}");
            if app.classic_backup.sheet.is_none() {
                let text = if background {
                    crate::i18n::tr_format!("The library's automatic backup failed: {e}. It is tried again later.", e = e)
                } else {
                    crate::i18n::tr_format!("The library's backup failed: {e}", e = e)
                };
                app.toast(ctx, text);
            }
        }
    }
    // the quit sheet waited for it
    if let Some(sheet) = app.classic_backup.sheet.as_mut()
        && sheet.running
    {
        sheet.running = false;
        match r {
            Ok(_) => quit_now(app),
            Err(e) if e == "cancelled" => app.classic_backup.sheet = None,
            Err(e) => sheet.error = Some(e),
        }
    }
}

/// The sheet is done with: the window closes.
fn quit_now(app: &mut LightcraftApp) {
    app.classic_backup.sheet = None;
    app.classic_backup.decided = true;
    app.ui.quit = true;
}

/// The quit hook (from `panels::notices::may_close`, under the Classic layout): `true` lets the window close. A
/// background backup running is stopped (nothing half-made is left); a backup due at quit opens the sheet.
pub fn may_close(app: &mut LightcraftApp) -> bool {
    if app.classic_backup.decided {
        return true;
    }
    if app.classic_backup.sheet.is_some() {
        return false;
    }
    if let Some((lib, _, _)) = engine::running()
        && app.classic_backup.background
    {
        engine::cancel();
        let _ = engine::wait();
        let _ = engine::take_finished();
        app.classic_backup.background = false;
        log::info!("background backup of {} stopped for quitting", lib.display());
        // (and none is started in its place: it is tried again next time)
        return true;
    }
    if engine::running().is_some() || library(app).is_none() {
        // (a backup asked for runs as any task: the tasks prompt asks about it)
        return true;
    }
    let Some(lib) = library(app) else { return true };
    let set = engine::load(&lib);
    match set.at_quit(engine::now_secs(), app.classic_backup.ran) {
        AtQuit::Nothing => true,
        AtQuit::Ask => {
            app.classic_backup.sheet = Some(Sheet { interval: Some(set.interval), ..Default::default() });
            false
        }
        AtQuit::Quick => {
            let mut sheet = Sheet { quick: true, ..Default::default() };
            match engine::start(&mut app.session, None) {
                Ok(()) => sheet.running = true,
                Err(e) => {
                    log::info!("backup at quit not started: {e}");
                    return true;
                }
            }
            app.classic_backup.sheet = Some(sheet);
            false
        }
    }
}

/// The settings change the sheet makes before it backs up or skips.
fn save_interval(app: &mut LightcraftApp, interval: Option<Interval>, skip: Option<&str>) {
    let mut p = json!({});
    if let Some(i) = interval {
        p["interval"] = json!(i.id());
    }
    if let Some(s) = skip {
        p["skip"] = json!(s);
    }
    if let Err(e) = app.run("classic.catalog.backupSettings", p) {
        log::warn!("backup settings: {e}");
    }
    reload(app);
}

/// The sheet's buttons and choices, by name (the UI command `classic.catalog.sheet` and the clicks).
pub fn answer(app: &mut LightcraftApp, what: &str) -> Result<Value, String> {
    let Some(sheet) = app.classic_backup.sheet.clone() else { return Err("the Back Up Library sheet isn't open".into()) };
    match what {
        "backUp" if !sheet.running => {
            save_interval(app, sheet.interval, None);
            match engine::start(&mut app.session, None) {
                Ok(()) => {
                    if let Some(s) = app.classic_backup.sheet.as_mut() {
                        s.running = true;
                        s.error = None;
                    }
                }
                Err(e) => {
                    if let Some(s) = app.classic_backup.sheet.as_mut() {
                        s.error = Some(e);
                    }
                }
            }
        }
        "skipTomorrow" if !sheet.running => {
            save_interval(app, sheet.interval, Some("tomorrow"));
            quit_now(app);
        }
        "skip" | "quitAnyway" => {
            if sheet.running {
                engine::cancel();
                let _ = engine::wait();
                let _ = engine::take_finished();
            } else {
                save_interval(app, sheet.interval, None);
            }
            quit_now(app);
        }
        "cancel" => {
            if sheet.running {
                engine::cancel();
                let _ = engine::wait();
                let _ = engine::take_finished();
            }
            app.classic_backup.sheet = None;
        }
        w => return Err(format!("no sheet answer `{w}` (backUp, skipTomorrow, skip, quitAnyway, cancel)")),
    }
    Ok(state(app))
}

/// Back up now (File ▸ Back Up Library…, Settings ▸ Catalog ▸ Back Up Now): progress in the identity plate.
pub fn back_up_now(app: &mut LightcraftApp) -> Result<Value, String> {
    if engine::running().is_some() {
        return Err("the library is being backed up already".into());
    }
    engine::start(&mut app.session, None)?;
    app.classic_backup.background = false;
    Ok(json!({"started": true}))
}

/// What the backups are doing (the `classic.catalog.status` UI command).
pub fn state(app: &LightcraftApp) -> Value {
    let lib = library(app);
    let set = lib.as_ref().map(|l| engine::load(l));
    json!({
        "library": lib.as_ref().map(|l| l.to_string_lossy().to_string()),
        "settings": match (&set, &lib) { (Some(s), Some(l)) => s.to_json(l), _ => Value::Null },
        "dueInBackground": set.as_ref().is_some_and(|s| s.due_in_background(engine::now_secs())),
        "running": engine::running().map(|(l, d, secs)| json!({"library": l.to_string_lossy(), "done": d as f64 / 1000.0, "secs": secs})),
        "background": app.classic_backup.background,
        "ranThisSession": app.classic_backup.ran,
        "flash": app.classic_backup.flash.as_ref().map(|(s, _)| s.clone()),
        "sheet": app.classic_backup.sheet.as_ref().map(|s| json!({"quick": s.quick, "running": s.running, "error": s.error, "interval": s.interval.map(|i| i.id())})),
    })
}

/// `classic.catalog.atQuit`: what quitting would do now (the sheet opens when it is due), without quitting.
pub fn at_quit(app: &mut LightcraftApp) -> Value {
    let closes = may_close(app);
    // (the sheet's answer quits; asked this way, it does not)
    app.classic_backup.decided = false;
    json!({"closes": closes, "state": state(app)})
}

// ------------------------------------------------------------------------------------ the sheet

fn button(ui: &mut egui::Ui, t: &Tokens, id: &str, label: &str, r: Rect, primary: bool, enabled: bool) -> bool {
    let resp = ui.interact(r, egui::Id::unique(("classic-backup-button", id)), if enabled { Sense::click() } else { Sense::hover() });
    register(ui, format!("button:backup.{id}"), r);
    let hot = enabled && resp.hovered();
    let fill = if !enabled {
        rgb(0x4a4a4a)
    } else if primary {
        egui::Color32::from_rgb(if hot { 0x3d } else { 0x2f }, if hot { 0x8b } else { 0x7d }, if hot { 0xf2 } else { 0xe6 })
    } else {
        egui::Color32::from_gray(if hot { 0x70 } else { 0x62 })
    };
    ui.painter().rect(r, CornerRadius::same(6), fill, Stroke::new(1.0, rgb(0x242424)), StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, crate::i18n::tr(label), t.font(12.5), if enabled { rgb(0xf4f4f4) } else { rgb(0x8a8a8a) });
    enabled && resp.clicked()
}

fn check(ui: &mut egui::Ui, t: &Tokens, id: &str, label: &str, on: bool, at: egui::Pos2) -> bool {
    let text = ui.painter().layout_no_wrap(crate::i18n::tr(label).to_string(), t.font(12.0), rgb(0xd8d8d8));
    let r = Rect::from_min_size(pos2(at.x, at.y - 9.0), vec2(22.0 + text.size().x, 18.0));
    let resp = ui.interact(r, egui::Id::unique(("classic-backup-check", id)), Sense::click());
    register(ui, format!("check:backup.{id}"), r);
    let b = Rect::from_center_size(pos2(r.left() + 7.0, r.center().y), vec2(14.0, 14.0));
    let p = ui.painter();
    if on {
        p.rect_filled(b, CornerRadius::same(3), egui::Color32::from_rgb(0x2f, 0x7d, 0xe6));
        p.add(egui::Shape::line(vec![b.left_center() + vec2(3.0, 0.0), b.center_bottom() + vec2(-1.0, -3.5), b.right_top() + vec2(-3.0, 3.5)], Stroke::new(1.8, egui::Color32::WHITE)));
    } else {
        p.rect(b, CornerRadius::same(3), rgb(0x2a2a2a), Stroke::new(1.0, rgb(0x7a7a7a)), StrokeKind::Inside);
    }
    p.galley(pos2(r.left() + 22.0, r.center().y - text.size().y / 2.0), text, rgb(0xd8d8d8));
    resp.clicked()
}

/// The Back Up Library sheet over the window (when quitting found a backup due), Lightroom's "Back Up Catalog".
pub fn show(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(mut sheet) = app.classic_backup.sheet.clone() else { return };
    let Some(lib) = library(app) else {
        app.classic_backup.sheet = None;
        return;
    };
    let t = Tokens::get(ctx);
    let screen = ctx.content_rect();
    let set = engine::load(&lib);
    let name = lib.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let folder = set.folder_for(&lib);
    let h = if sheet.quick { 128.0 } else { 262.0 };
    let w = 560.0_f32.min(screen.width() - 40.0);
    // (a sheet drops from the window's top edge)
    let win = Rect::from_min_size(pos2(screen.center().x - w / 2.0, screen.top() + 60.0), vec2(w, h));
    let mut answer_with: Option<&str> = None;
    let mut settings_after: Option<Value> = None;
    let done = engine::running().map(|(_, d, _)| d);
    egui::Area::new(egui::Id::unique("classic-backup-sheet")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        let (all, _) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
        let p = ui.painter().clone();
        p.rect_filled(all, 0.0, egui::Color32::from_black_alpha(90));
        p.rect(win, CornerRadius::same(12), rgb(0x333333), Stroke::new(1.0, rgb(0x121212)), StrokeKind::Outside);
        register(ui, "dialog:classicBackup", win);
        let x = win.left() + 22.0;
        let mut y = win.top() + 26.0;
        let title = if sheet.quick { crate::i18n::tr_format!("Backing up “{name}”", name = name) } else { crate::i18n::tr_format!("Back up “{name}”", name = name) };
        p.text(pos2(x, y), Align2::LEFT_CENTER, title, t.semibold(13.5), rgb(0xececec));
        y += 24.0;
        if sheet.quick {
            p.text(pos2(x, y), Align2::LEFT_CENTER, crate::i18n::tr("The library hasn't been backed up for a while. This takes a moment."), t.font(11.5), rgb(0xb0b0b0));
        } else {
            let last = match &set.last {
                Some(l) => crate::i18n::tr_format!("Last backed up {when}.", when = engine::local_time(l.at, "%Y-%m-%d %H:%M")),
                None => crate::i18n::tr("This library has not been backed up yet.").to_string(),
            };
            p.text(pos2(x, y), Align2::LEFT_CENTER, last, t.font(11.5), rgb(0xb0b0b0));
            y += 30.0;
            // Back up library: [interval ▾]
            p.text(pos2(x, y), Align2::LEFT_CENTER, crate::i18n::tr("Back up library:"), t.font(12.0), rgb(0xd0d0d0));
            let field = Rect::from_min_size(pos2(x + 128.0, y - 11.0), vec2(260.0, 22.0));
            let resp = ui.interact(field, egui::Id::unique("classic-backup-interval"), Sense::click());
            register(ui, "combo:backup.interval", field);
            let current = sheet.interval.unwrap_or(set.interval);
            p.rect(field, CornerRadius::same(5), if resp.hovered() { rgb(0x4a4a4a) } else { rgb(0x3e3e3e) }, Stroke::new(1.0, rgb(0x5a5a5a)), StrokeKind::Inside);
            p.text(pos2(field.left() + 9.0, field.center().y), Align2::LEFT_CENTER, crate::i18n::tr(interval_label(current)), t.font(12.0), rgb(0xe4e4e4));
            let c = pos2(field.right() - 12.0, field.center().y);
            p.add(egui::Shape::convex_polygon(vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)], rgb(0xb0b0b0), Stroke::NONE));
            egui::Popup::menu(&resp).show(|ui| {
                ui.set_min_width(250.0);
                for (k, (i, label)) in Interval::ALL.iter().enumerate() {
                    let r = crate::widgets::text_button(ui, &format!("backup.interval-{k}"), label, *i == current);
                    if r.clicked() {
                        sheet.interval = Some(*i);
                    }
                }
            });
            y += 32.0;
            // Backup folder: path [Choose…]
            p.text(pos2(x, y), Align2::LEFT_CENTER, crate::i18n::tr("Backup folder:"), t.font(12.0), rgb(0xd0d0d0));
            let shown = folder.to_string_lossy().to_string();
            let g = p.layout_no_wrap(shown, t.font(11.5), rgb(0xc8c8c8));
            p.with_clip_rect(Rect::from_min_max(pos2(x + 128.0, y - 10.0), pos2(win.right() - 120.0, y + 10.0))).galley(pos2(x + 128.0, y - g.size().y / 2.0), g, rgb(0xc8c8c8));
            let can_pick = app.services.pick_folder.is_some();
            if button(ui, &t, "choose", "Choose…", Rect::from_min_size(pos2(win.right() - 112.0, y - 12.0), vec2(90.0, 24.0)), false, can_pick)
                && let Some(f) = app.services.pick_folder.as_mut().and_then(|f| f())
            {
                settings_after = Some(json!({"folder": f}));
            }
            y += 32.0;
            // Also: Test integrity / Optimize
            p.text(pos2(x, y), Align2::LEFT_CENTER, crate::i18n::tr("Also:"), t.font(12.0), rgb(0xd0d0d0));
            if check(ui, &t, "verify", "Test integrity of the backup", set.verify, pos2(x + 128.0, y)) {
                settings_after = Some(json!({"verify": !set.verify}));
            }
            if check(ui, &t, "optimize", "Optimize the library after backing up", set.optimize, pos2(x + 128.0, y + 22.0)) {
                settings_after = Some(json!({"optimize": !set.optimize}));
            }
        }
        // progress, or what went wrong
        let fy = win.bottom() - 30.0;
        if sheet.running {
            let d = done.unwrap_or(0) as f32 / 1000.0;
            let bar = Rect::from_min_size(pos2(x, fy - 34.0), vec2(win.width() - 44.0, 5.0));
            p.rect(bar, CornerRadius::ZERO, rgb(0x1a1a1a), Stroke::new(1.0, rgb(0x3a3a3a)), StrokeKind::Outside);
            p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * d.clamp(0.0, 1.0), bar.height())), 0.0, rgb(0xa8a8a8));
        } else if let Some(e) = &sheet.error {
            let g = p.layout(crate::i18n::tr_format!("The backup failed: {e}", e = e), t.font(11.5), egui::Color32::from_rgb(0xe8, 0x8a, 0x80), win.width() - 44.0);
            p.galley(pos2(x, fy - 44.0), g, egui::Color32::from_rgb(0xe8, 0x8a, 0x80));
        }
        let b = |right: f32, w: f32| Rect::from_min_size(pos2(right - w, fy - 13.0), vec2(w, 26.0));
        if sheet.quick || sheet.running {
            if button(ui, &t, "skip", "Skip", b(win.right() - 20.0, 96.0), false, true) {
                answer_with = Some("skip");
            }
        } else if sheet.error.is_some() {
            if button(ui, &t, "quitAnyway", "Quit Anyway", b(win.right() - 20.0, 112.0), true, true) {
                answer_with = Some("quitAnyway");
            }
            if button(ui, &t, "backUp", "Try Again", b(win.right() - 140.0, 100.0), false, true) {
                answer_with = Some("backUp");
            }
            if button(ui, &t, "cancel", "Cancel", b(win.right() - 248.0, 90.0), false, true) {
                answer_with = Some("cancel");
            }
        } else {
            if button(ui, &t, "backUp", "Back Up", b(win.right() - 20.0, 96.0), true, true) {
                answer_with = Some("backUp");
            }
            if button(ui, &t, "skip", "Skip This Time", b(win.right() - 124.0, 124.0), false, true) {
                answer_with = Some("skip");
            }
            if button(ui, &t, "skipTomorrow", "Skip Until Tomorrow", Rect::from_min_size(pos2(win.left() + 20.0, fy - 13.0), vec2(160.0, 26.0)), false, true) {
                answer_with = Some("skipTomorrow");
            }
        }
    });
    let key = |k: egui::Key| sheet.key == Some(k) || ctx.input(|i| i.key_pressed(k));
    if key(egui::Key::Escape) && answer_with.is_none() {
        answer_with = Some("cancel");
    }
    if key(egui::Key::Enter) && answer_with.is_none() && !sheet.running && !sheet.quick && sheet.error.is_none() {
        answer_with = Some("backUp");
    }
    if let Some(sheet_now) = app.classic_backup.sheet.as_mut() {
        sheet_now.interval = sheet.interval;
        sheet_now.key = None;
    }
    if let Some(p) = settings_after
        && let Err(e) = app.run("classic.catalog.backupSettings", p)
    {
        log::warn!("backup settings: {e}");
    }
    if let Some(a) = answer_with {
        let _ = answer(app, a);
    }
    if sheet.running {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// An interval's words.
pub fn interval_label(i: Interval) -> &'static str {
    Interval::ALL.iter().find(|(x, _)| *x == i).map_or("", |(_, l)| *l)
}

/// The plate's top line while "Library backed up · 14:02" is passing (`None`: the usual line).
pub fn plate_line(app: &LightcraftApp) -> Option<String> {
    app.classic_backup.flash.as_ref().map(|(s, _)| s.clone())
}

// ------------------------------------------------------------------------------- Settings ▸ Catalog

/// "2.4 MB"
fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).max(1.0))
    }
}

/// The Catalog page of Settings (LightCraft Classic): when and where the library backs itself up.
pub fn settings_page(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    use crate::panels::settings::{check, choices, heading, hint, row};
    let Some(lib) = library(app) else {
        heading(ui, t, "Backups");
        hint(ui, t, crate::i18n::tr("This library isn't a folder on disk, so it can't be backed up here."));
        return;
    };
    let set = engine::load(&lib);
    let mut changed: Option<Value> = None;
    heading(ui, t, "Backups");
    row(ui, t, crate::i18n::tr("Back up library"), |ui| {
        use craft::ui::contract::Entry;
        let entries: Vec<Entry<Interval>> = Interval::ALL.iter().map(|(i, l)| Entry::new(*i, crate::i18n::tr(l).to_owned())).collect();
        if let Some(i) = crate::widgets::select(ui, "combo:settingsBackupInterval", crate::i18n::tr("Back up library"), set.interval, &entries, None, Some(300.0)) {
            changed = Some(json!({"interval": i.id()}));
        }
    });
    row(ui, t, crate::i18n::tr("When it's due"), |ui| {
        let mut m = set.mode;
        if choices(ui, "settingsBackupMode", &[(Mode::Background, "Back up in the background"), (Mode::AskOnQuit, "Ask when quitting")], &mut m) {
            changed = Some(json!({"mode": if m == Mode::AskOnQuit { "askOnQuit" } else { "background" }}));
        }
    });
    hint(
        ui,
        t,
        crate::i18n::tr("In the background, a backup starts after a minute without input and shows in the identity plate; quitting never waits for it."),
    );
    let folder = set.folder_for(&lib);
    row(ui, t, crate::i18n::tr("Backup folder"), |ui| {
        let shown = folder.to_string_lossy().to_string();
        ui.label(egui::RichText::new(shown).color(t.text).size(11.5));
        let can = app.services.pick_folder.is_some();
        if crate::widgets::text_button(ui, "settingsBackupChoose", "Choose…", false).clicked()
            && can
            && let Some(f) = app.services.pick_folder.as_mut().and_then(|f| f())
        {
            changed = Some(json!({"folder": f}));
        }
        if set.folder.is_some() && crate::widgets::text_button(ui, "settingsBackupDefault", "Use Default", false).clicked() {
            changed = Some(json!({"folder": null}));
        }
    });
    if engine::same_disk(&lib, &folder) {
        hint(ui, t, crate::i18n::tr("The backups are on the same disk as the library: they help when the library is damaged, not when the disk fails. Choose a folder on another drive to be safe from both."));
    }
    row(ui, t, crate::i18n::tr("Keep"), |ui| {
        let mut k = set.keep;
        if choices(ui, "settingsBackupKeep", &[(5, "5"), (10, "10"), (20, "20"), (50, "50"), (0, "All")], &mut k) {
            changed = Some(json!({"keep": k}));
        }
    });
    let mut verify = set.verify;
    if check(ui, "settings.backupVerify", &mut verify, "Test integrity of each backup") {
        changed = Some(json!({"verify": verify}));
    }
    let mut optimize = set.optimize;
    if check(ui, "settings.backupOptimize", &mut optimize, "Optimize the library after backing up") {
        changed = Some(json!({"optimize": optimize}));
    }
    heading(ui, t, "Last Backup");
    let running = engine::running();
    let line = if let Some((_, d, _)) = running {
        crate::i18n::tr_format!("Backing up… {pct}%", pct = d / 10)
    } else {
        match (&set.last, &set.last_error) {
            (_, Some(f)) if set.last.as_ref().is_none_or(|l| l.at < f.at) => {
                crate::i18n::tr_format!("The last backup failed {when}: {e}", when = engine::local_time(f.at, "%Y-%m-%d %H:%M"), e = f.message)
            }
            (Some(l), _) => crate::i18n::tr_format!(
                "{when} · {photos} photos · {size}{tested}",
                when = engine::local_time(l.at, "%Y-%m-%d %H:%M"),
                photos = l.photos,
                size = size(l.bytes),
                tested = if l.verified { crate::i18n::tr(" · tested") } else { "" }
            ),
            _ => crate::i18n::tr("Not backed up yet").to_string(),
        }
    };
    let r = ui.label(egui::RichText::new(line).color(t.text));
    register(ui, "label:settingsBackupLast", r.rect);
    ui.horizontal(|ui| {
        if crate::widgets::text_button(ui, "settingsBackupNow", "Back Up Now", false).clicked()
            && running.is_none()
            && let Err(e) = back_up_now(app)
        {
            app.toast(ui.ctx(), crate::i18n::tr_format!("The library can't be backed up now: {e}", e = e));
        }
        if running.is_some() && crate::widgets::text_button(ui, "settingsBackupStop", "Stop", false).clicked() {
            engine::cancel();
        }
        if let Some(l) = &set.last
            && crate::widgets::text_button(ui, "settingsBackupShow", "Show in Finder", false).clicked()
            && let Some(f) = app.services.reveal.as_mut()
        {
            let _ = f(&l.path);
        }
    });
    if running.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    }
    let list = engine::list(&folder, &lib);
    if !list.is_empty() {
        hint(
            ui,
            t,
            &crate::i18n::tr_format!(
                "{n} backups of this library in the folder (newest {newest}). Each is a zip of the catalog and the library's settings; the classic.catalog.restore command unpacks one into a new library folder, leaving this one as it is.",
                n = list.len(),
                newest = list.first().map(|e| e.created_local.clone()).unwrap_or_default()
            ),
        );
    }
    if let Some(p) = changed {
        if let Err(e) = app.run("classic.catalog.backupSettings", p) {
            app.toast(ui.ctx(), e);
        }
        reload(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The running backup is one per process: these tests take turns.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn app_with_library(tag: &str) -> (LightcraftApp, PathBuf) {
        let dir = std::env::temp_dir().join(format!("lc-ui-backup-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut session = lightcraft_engine::Session::new();
        session.open_library(&dir, true).expect("a library");
        let app = LightcraftApp::new(session, crate::Services { png: None, ..Default::default() });
        (app, dir)
    }

    #[test]
    fn quitting_asks_when_set_to_and_the_answers_do_what_they_say() {
        let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (mut app, dir) = app_with_library("sheet");
        // Given a library set to ask at quit, never backed up
        app.run("classic.catalog.backupSettings", json!({"mode": "askOnQuit", "interval": "daily"})).unwrap();
        // When the window is closed
        assert!(!may_close(&mut app), "the sheet asks first");
        assert!(app.classic_backup.sheet.as_ref().is_some_and(|s| !s.quick && !s.running));
        // Then Skip Until Tomorrow closes, and quitting again today doesn't ask
        answer(&mut app, "skipTomorrow").unwrap();
        assert!(app.ui.quit && app.classic_backup.sheet.is_none());
        assert!(engine::load(&dir).skipped_until.is_some_and(|t| t > engine::now_secs()));
        app.classic_backup.decided = false;
        assert!(may_close(&mut app), "skipped until tomorrow");
        // And Back Up makes a tested backup, then closes
        app.run("classic.catalog.backupSettings", json!({"skip": "none"})).unwrap();
        app.ui.quit = false;
        assert!(!may_close(&mut app));
        answer(&mut app, "backUp").unwrap();
        assert!(app.classic_backup.sheet.as_ref().is_some_and(|s| s.running));
        let r = engine::wait().expect("a backup ran");
        let o = r.expect("it worked");
        assert!(o.verified, "tested");
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |ui| tick(&mut app, ui.ctx())).textures_delta.clear();
        assert!(app.ui.quit, "the sheet closed the window once the backup was made");
        assert!(app.classic_backup.ran);
        assert!(plate_line(&app).is_some_and(|l| l.starts_with("Library backed up")));
        assert!(may_close(&mut app));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_background_backup_waits_for_an_idle_minute_and_quitting_stops_it_quietly() {
        let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (mut app, dir) = app_with_library("idle");
        let ctx = egui::Context::default();
        let frame = |app: &mut LightcraftApp, t: f64, typing: bool| {
            let mut input = egui::RawInput { time: Some(t), ..Default::default() };
            if typing {
                input.events.push(egui::Event::Text("a".into()));
            }
            ctx.run_ui(input, |ui| tick(app, ui.ctx())).textures_delta.clear();
        };
        // Given a never-backed-up library (due: daily in the background, the default)
        frame(&mut app, 0.0, true);
        frame(&mut app, 30.0, false);
        assert!(engine::running().is_none() && engine::take_finished().is_none(), "half a minute idle: not yet");
        frame(&mut app, 59.0, true);
        frame(&mut app, 100.0, false);
        assert!(engine::running().is_none(), "the minute counts from the last input");
        frame(&mut app, 121.0, false);
        // a backup started, or has already finished on its worker
        assert!(app.classic_backup.background, "a background backup started after an idle minute");
        // When the window is closed meanwhile, it's stopped without a question (or was done)
        assert!(may_close(&mut app));
        assert!(engine::running().is_none());
        assert!(app.quit_prompt.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
