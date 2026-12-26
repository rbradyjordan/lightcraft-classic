use super::{LibraryProblem, LightcraftApp, UiState};
use lightcraft_ui_egui::panels::library_problem::{Launch, remember_default_library};

/// Where the system keeps monitor profiles, for the Choose Profile dialog to start in: the user's
/// own profiles first (Linux: colord / DisplayCAL; macOS: ColorSync), then the system's.
pub(crate) fn display_profile_dir() -> Option<std::path::PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|h| !h.is_empty()).map(std::path::PathBuf::from);
    let user = |rel: &str| home.as_ref().map(|h| h.join(rel));
    let candidates: Vec<Option<std::path::PathBuf>> = if cfg!(target_os = "macos") {
        vec![user("Library/ColorSync/Profiles"), Some("/Library/ColorSync/Profiles".into())]
    } else if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        vec![Some(root.join("System32").join("spool").join("drivers").join("color"))]
    } else {
        let data = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()).map(std::path::PathBuf::from).or_else(|| user(".local/share"));
        vec![data.map(|d| d.join("icc")), user(".color/icc"), Some("/usr/share/color/icc".into())]
    };
    candidates.into_iter().flatten().find(|d| d.is_dir())
}

pub(crate) fn config_dir() -> Option<std::path::PathBuf> {
    lightcraft_engine::config::config_dir()
}

/// The window at the size it was last used at, zoomed if it was (`window`), or at the usual size
/// when nothing is remembered. A zoomed window is given the size it goes back to. Where it
/// opens is the system's to say.
///
/// Windows: a window built maximized could open covering half the screen while
/// the system took it for maximized, so there (`maximize_later`) it is built at its size and
/// maximized once it shows ([`lightcraft_ui_egui::window_place::StartPlace`]).
pub(crate) fn as_remembered(
    builder: egui::ViewportBuilder,
    window: Option<lightcraft_ui_egui::window_place::WindowPlace>,
    maximize_later: bool,
) -> egui::ViewportBuilder {
    let builder = builder.with_inner_size(window.map_or(lightcraft_ui_egui::window_place::DEFAULT_SIZE, |w| w.size));
    // (only ever asked to zoom: asked not to, macOS un-zooms a window whose size fills the screen
    // to a size of its own choosing)
    if window.is_some_and(|w| w.zoomed) && !maximize_later { builder.with_maximized(true) } else { builder }
}

/// Windows maximizes a remembered maximized window once it shows (see [`as_remembered`]).
pub(crate) const MAXIMIZE_LATER: bool = cfg!(target_os = "windows");

/// LightCraft Classic's settings file. Upstream LightCraft keeps its own in `ui.json` in the same folder; Classic
/// has a file of its own so neither app rewrites the other's (upstream drops Classic's fields and can't read
/// Classic's theme, and a Classic first run must not count upstream's file as its own).
pub(crate) const CLASSIC_PREFS: &str = "ui-classic.json";

/// `<config>/ui-classic.json`, the saved UI state and app settings — `None` when nothing is read or
/// written: `LIGHTCRAFT_NO_PREFS` (tests, scripts) or no home folder.
pub(crate) fn prefs_path() -> Option<std::path::PathBuf> {
    if std::env::var_os("LIGHTCRAFT_NO_PREFS").is_some() {
        return None;
    }
    config_dir().map(|d| d.join(CLASSIC_PREFS))
}

/// Upstream LightCraft's `ui.json`, in its own folder (`config::upstream_config_dir`), which LightCraft Classic
/// up to 0.22.0 also wrote. Classic only reads it, for a first run's library (`shared_prefs`).
fn shared_prefs_path() -> Option<std::path::PathBuf> {
    prefs_path()?;
    lightcraft_engine::config::upstream_config_dir().map(|d| d.join("ui.json"))
}

/// The settings a first run of LightCraft Classic starts from when it has no file of its own yet: Classic 0.22.0's,
/// which it kept in upstream LightCraft's `ui.json` (with the Classic theme), read and never set aside here, so only
/// what `classic::carry_over` takes from it (the library, language, GPU and display choices) is used. Upstream's own
/// settings are never taken: Classic doesn't open upstream's library.
pub(crate) fn shared_prefs() -> Option<UiState> {
    shared_prefs_at(&shared_prefs_path()?, lightcraft_engine::library::default_dir().as_deref())
}

/// [`shared_prefs`] from `path`. Upstream can't read a `ui.json` Classic 0.22.0 wrote with its theme, so it may
/// have set that file aside as `ui.json.corrupt-<time>` and started a new one on its default library: when
/// `path` names no library of the user's own (none, or `default`), the newest such Classic file that names one
/// is used instead, so the library location isn't lost.
pub(crate) fn shared_prefs_at(path: &std::path::Path, default: Option<&std::path::Path>) -> Option<UiState> {
    let read = |p: &std::path::Path| std::fs::read(p).ok().and_then(|b| lightcraft_ui_egui::docking::decode_prefs(&b).ok()).map(|(ui, _)| ui.sanitized());
    let own_library = |ui: &UiState| !ui.settings.library_path.is_empty() && default != Some(std::path::Path::new(&ui.settings.library_path));
    let by_classic = |ui: &UiState| ui.settings.dark_theme == lightcraft_ui_egui::state::DarkTheme::Classic;
    // only a file Classic 0.22.0 wrote: upstream's own settings name upstream's library
    let current = read(path).filter(by_classic);
    if current.as_ref().is_some_and(own_library) {
        return current;
    }
    let dir = path.parent()?;
    let mut set_aside: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("ui.json.corrupt-"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    set_aside.sort();
    let classic = set_aside
        .into_iter()
        .rev()
        .filter_map(|(_, p)| read(&p))
        .find(|ui| by_classic(ui) && own_library(ui));
    if let Some(ui) = &classic {
        log::info!("first run: the library ({}) comes from Classic 0.22.0's settings that LightCraft set aside", ui.settings.library_path);
    }
    classic.or(current)
}

/// LightCraft Classic up to 0.22.0 saved its settings in upstream's `ui.json`. Undo what upstream can't live
/// with, nothing else: a dark theme of "classic" (upstream can't read it and would set the whole file aside,
/// losing the library location) goes back to Charcoal, and the Lightroom Classic keys 0.22.0 seeded into an
/// empty keymap (they would stay upstream's shortcuts: Cmd+C opening Copy Settings…) are taken out again. The
/// keys come out only when nearly all of them are there exactly as seeded, so a key the user set stays. Not in a
/// `--memory` session.
///
/// Since 0.22.8 Classic writes nothing in upstream's folder, so this runs only in tests.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn repair_shared_prefs_at(path: &std::path::Path) {
    // only a plain file: a link to a file elsewhere is not replaced by a copy
    if std::fs::symlink_metadata(path).map_or(true, |m| !m.is_file()) {
        return;
    }
    let Ok(bytes) = std::fs::read(path) else { return };
    let Ok(mut saved) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return };
    let mut changed = Vec::new();
    if let Some(theme) = saved.pointer_mut("/settings/darkTheme")
        && theme.as_str() == Some("classic")
    {
        *theme = serde_json::Value::String("charcoal".into());
        changed.push("the Classic theme");
    }
    if let Some(keys) = saved.pointer_mut("/settings/keymap").and_then(serde_json::Value::as_object_mut) {
        let seeded = lightcraft_ui_egui::classic::keymap();
        let same: Vec<String> = seeded.iter().filter(|(id, key)| keys.get(id.as_str()).and_then(|v| v.as_str()) == Some(key.as_str())).map(|(id, _)| id.clone()).collect();
        if !seeded.is_empty() && same.len() * 10 >= seeded.len() * 9 {
            for id in &same {
                keys.remove(id);
            }
            changed.push("Lightroom Classic's keys");
        }
    }
    if changed.is_empty() {
        return;
    }
    let Ok(text) = serde_json::to_vec_pretty(&saved) else { return };
    match write_atomic(path, &text) {
        Ok(()) => log::info!("LightCraft's own settings ({}) had {} from LightCraft Classic 0.22.0: taken out", path.display(), changed.join(" and ")),
        Err(e) => log::warn!("LightCraft's own settings ({}) couldn't be repaired: {e}", path.display()),
    }
}

/// LightCraft Classic's settings reset (`classic::needs_reset`, raised `classic::SEED`) is about to replace
/// them: keep a copy beside the file (`ui-classic.json.before-reset`, or with the time when that is taken).
pub(crate) fn keep_before_classic_reset() {
    let Some(path) = prefs_path() else { return };
    let mut keep = path.with_file_name(format!("{CLASSIC_PREFS}.before-reset"));
    if keep.exists() {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        keep = path.with_file_name(format!("{CLASSIC_PREFS}.before-reset-{secs}"));
    }
    match std::fs::copy(&path, &keep) {
        Ok(_) => log::info!("classic reset: the earlier settings are kept as {}", keep.display()),
        Err(e) => log::warn!("classic reset: the earlier settings couldn't be kept ({e})"),
    }
}

/// Loaded state, warning, write protection and any pending rollback-compatible rewrite.
type LoadedPrefs = (Option<UiState>, Option<String>, bool, bool);

/// The saved UI state and app settings (`<config>/ui-classic.json`), if any, and a warning for the user
/// when the file exists but can't be used (issue #103): a damaged file is kept as
/// `ui-classic.json.corrupt-<unix time>` first, so the next save can't lose the library location in it;
/// one that can't be read at all is not written this session (`keep_file`).
///
/// A `--memory` session reads the settings (so it looks like the user's app) but writes nothing
/// (issue #164), so a damaged file is left as it is there, not set aside.
pub(crate) fn load_prefs(in_memory: bool) -> LoadedPrefs {
    let Some(path) = prefs_path() else { return (None, None, false, false) };
    load_prefs_at(&path, !in_memory)
}

pub(crate) fn load_prefs_at(path: &std::path::Path, set_aside_damaged: bool) -> LoadedPrefs {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (None, None, false, false),
        Err(e) => {
            let msg = format!("The app settings ({}) couldn't be read: {e}. Defaults are used, and the file isn't overwritten.", path.display());
            return (None, Some(msg), true, false);
        }
    };
    match lightcraft_ui_egui::docking::decode_prefs_migrating(&bytes) {
        Ok((ui, false, migration)) => (Some(ui.sanitized()), None, false, migration.is_some()),
        Ok((ui, true, migration)) => {
            let msg = format!(
                "The saved panel layout in {} couldn't be restored. Other settings were loaded; the original file is preserved and settings won't be saved this session.",
                path.display()
            );
            (Some(ui.sanitized()), Some(msg), true, migration.is_some())
        }
        Err(e) if !set_aside_damaged => {
            let msg = format!("The app settings ({}) are damaged ({e}). Defaults are used; nothing is saved in this session.", path.display());
            (None, Some(msg), true, false)
        }
        Err(e) => {
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let name = path.file_name().map_or_else(|| "ui.json".into(), |n| n.to_string_lossy().into_owned());
            let keep = path.with_file_name(format!("{name}.corrupt-{secs}"));
            let kept = std::fs::rename(path, &keep);
            let what = match &kept {
                Ok(()) => format!("it was kept as {}", keep.display()),
                Err(r) => format!("it couldn't be set aside ({r})"),
            };
            let msg = format!(
                "The app settings ({}) are damaged ({e}); {what}. Defaults are used — reopen your library with Settings → Open Library… if it isn't shown.",
                path.display()
            );
            (None, Some(msg), kept.is_err(), false)
        }
    }
}

/// Write `bytes` to `path` atomically: a temp file, fsynced, renamed over it (a crash or a full
/// disk leaves the old file or the new one, never a truncated one).
pub(crate) fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("json.tmp");
    let written = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent()
        && let Ok(d) = std::fs::File::open(dir)
    {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Saves `ui.json` (app settings, incl. the library to open at launch): as soon as the library
/// changes, every few seconds when anything else changed, and at exit.
///
/// Nothing is written while the session is one that promises to save nothing: `--memory`
/// (`path` is `None`; issue #164), or the one running because the library couldn't be opened — the
/// question window and Continue Without Saving (issue #100; `app.openLibrary` ends it, and the
/// library it opened is saved then).
#[derive(Default)]
pub(crate) struct PrefsWriter {
    /// Where to write; `None` writes nothing (`--memory`, `LIGHTCRAFT_NO_PREFS`, no home folder).
    pub(crate) path: Option<std::path::PathBuf>,
    pub(crate) written: Vec<u8>,
    /// A legacy file still needs rewriting even if the UI matches the startup snapshot.
    pub(crate) migration: bool,
    pub(crate) library: String,
    pub(crate) checked: f64,
    /// The last write failed (reported once until a write works).
    pub(crate) failing: bool,
    /// `ui.json` couldn't be read at launch: never overwrite it this session.
    pub(crate) keep_file: bool,
    /// Follows the window, to remember the size it rests at (`UiState::window`).
    pub(crate) window: lightcraft_ui_egui::window_place::WindowWatch,
    /// When the window was first looked at: its watch goes by the clock from then on, not by
    /// the interface's time, which stands still while the window is hidden.
    pub(crate) window_since: Option<std::time::Instant>,
    /// The window as it first shows: maximized then on Windows, fitted to a smaller screen.
    /// `None` once done, and in tests.
    pub(crate) start: Option<lightcraft_ui_egui::window_place::StartPlace>,
    /// The launch and the library folder it opened, until that library is remembered as the one
    /// last opened ([`PrefsWriter::remember_default`]).
    pub(crate) default_library: Option<(Launch, std::path::PathBuf)>,
}

impl PrefsWriter {
    pub(crate) fn save(&mut self, app: &mut LightcraftApp) -> Result<(), String> {
        self.remember_default(app);
        let pending = self.migration;
        self.save_ui(&app.ui, app.library_problem.as_ref().is_some_and(LibraryProblem::saves_nothing))?;
        if pending && !self.migration {
            app.notices.push(lightcraft_ui_egui::panels::notices::Notice::new(
                "Settings saved",
                lightcraft_ui_egui::i18n::tr("The zoom settings update is complete. Older versions can read your library location again."),
            ));
        }
        Ok(())
    }

    /// Do not silently allow rollback while an early Last Used file is still on disk.
    pub(crate) fn finish_migration(&mut self, app: &mut LightcraftApp, temporary: bool) {
        use lightcraft_ui_egui::panels::notices::{Notice, SETTINGS_NOT_SAVED};
        if !self.migration {
            return;
        }
        if self.path.is_none() || self.keep_file || temporary {
            app.notices.push(Notice::new(SETTINGS_NOT_SAVED, lightcraft_ui_egui::i18n::tr(
                "Saving is disabled. Reopen with saving enabled before switching to an older version, or open the library explicitly with --library.",
            )));
            return;
        }
        if let Err(e) = self.save_ui(&app.ui, false) {
            self.report_failure(app, e);
        }
    }

    fn report_failure(&mut self, app: &mut LightcraftApp, error: String) {
        use lightcraft_ui_egui::panels::notices::{Notice, SETTINGS_NOT_SAVED};
        if !self.failing {
            log::warn!("{error}");
            let guidance = if self.migration {
                lightcraft_ui_egui::i18n::tr(
                    "LightCraft keeps trying. Wait for the settings update to finish before switching to an older version, or open the library explicitly with --library.",
                )
            } else {
                lightcraft_ui_egui::i18n::tr("LightCraft keeps trying.")
            };
            app.notices.push(Notice::new(SETTINGS_NOT_SAVED, format!("{error}. {guidance}")));
        }
        self.failing = true;
        self.library = app.ui.settings.library_path.clone();
    }

    /// A library opened from the default location becomes the one last opened (issue #6044) once
    /// its catalog is on disk: a first snapshot that couldn't be written leaves none until a later
    /// change is saved, and remembering it before that would report a library that never was
    /// there. Another library opened meanwhile is the one to remember instead.
    pub(crate) fn remember_default(&mut self, app: &mut LightcraftApp) {
        let Some((launch, dir)) = &self.default_library else { return };
        let still_open = app.session.library.as_ref().is_some_and(|l| l.on_disk && l.dir == *dir);
        if still_open && !lightcraft_engine::library::is_library(dir) {
            return;
        }
        // (not a path the settings file can't hold as it is: not UTF-8)
        if still_open && let Some(dir) = dir.to_str() {
            remember_default_library(&mut app.ui.settings, launch, dir);
        }
        self.default_library = None;
    }

    /// Write `ui` if it changed since the last write; `temporary` (the library couldn't be
    /// opened) saves nothing.
    pub(crate) fn save_ui(&mut self, ui: &UiState, temporary: bool) -> Result<(), String> {
        if self.keep_file || temporary {
            return Ok(());
        }
        let Some(path) = self.path.clone() else { return Ok(()) };
        if let Some(workspace) = &ui.docking {
            lightcraft_ui_egui::docking::validate(workspace)?;
        }
        let bytes = lightcraft_ui_egui::docking::encode_prefs(ui).map_err(|e| e.to_string())?;
        let migration = if bytes == self.written {
            if !self.migration {
                return Ok(());
            }
            // Another instance may have changed the library or finished the migration since launch.
            let current = std::fs::read(&path).map_err(|e| format!("reading the app settings failed: {e}"))?;
            let (_, recovered, migration) = lightcraft_ui_egui::docking::decode_prefs_migrating(&current)?;
            if recovered {
                return Err("The saved panel layout couldn't be restored. The settings file was left untouched.".into());
            }
            if migration.is_none() {
                self.migration = false;
                return Ok(());
            }
            migration
        } else {
            None
        };
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| write_atomic(&path, migration.as_deref().unwrap_or(&bytes)))
            .map_err(|e| format!("saving the app settings failed: {e}"))?;
        self.migration = false;
        self.written = bytes;
        self.library = ui.settings.library_path.clone();
        Ok(())
    }

    /// What to remember of the window as the app quits ([`WindowWatch::at_exit`]).
    ///
    /// [`WindowWatch::at_exit`]: lightcraft_ui_egui::window_place::WindowWatch::at_exit
    pub(crate) fn window_at_exit(
        &mut self,
        remembered: Option<lightcraft_ui_egui::window_place::WindowPlace>,
    ) -> Option<lightcraft_ui_egui::window_place::WindowPlace> {
        match self.window_since {
            Some(since) => self.window.at_exit(remembered, since.elapsed().as_secs_f64()),
            None => remembered,
        }
    }

    /// Per-frame host tick: records the window's placement while visible, asks for a repaint when
    /// a remembered size is due, and saves settings/library at most every three seconds or
    /// immediately after the library path changes; a failed save is reported once and retried.
    pub(crate) fn tick(&mut self, app: &mut LightcraftApp, ctx: &egui::Context) {
        // (asked for before the input is read: the context is not asked from inside its own lock)
        let zoom = ctx.zoom_factor();
        // The monotonic app clock: `i.time` stands still while the window is hidden.
        let now = app.tick_now();
        let (hidden, seen) = ctx.input(|i| {
            let hidden = i.viewport().visible() == Some(false);
            (hidden, lightcraft_ui_egui::window_place::Seen::of(i.viewport(), i.content_rect(), zoom))
        });
        // how the window is, to open like that next time (written with the settings below). What
        // the settings hold is checked first: a script may have set it (`ui.set`). A hidden
        // `run_logic` pass has no fresh content rect: keep the last known placement.
        let remembered = app.ui.window.and_then(lightcraft_ui_egui::window_place::WindowPlace::checked);
        let at = self.window_since.get_or_insert_with(std::time::Instant::now).elapsed().as_secs_f64();
        // (while the window is being placed it is not remembered: it may not be as it will be; a
        // hidden pass's stale size places nothing)
        let placing = self.start.is_some();
        if let Some(start) = &mut self.start {
            if !hidden {
                for command in start.step(&seen, at, zoom) {
                    ctx.send_viewport_cmd(command);
                }
            } else {
                // (hidden: nothing to place by, but the time limit still runs)
                start.idle(at);
            }
            match start.waits() {
                Some(wait) => ctx.request_repaint_after(wait),
                None => self.start = None,
            }
        }
        if !hidden && !placing {
            app.ui.window = self.window.note(remembered, &seen, at);
        }
        if let Some(wait) = self.window.waits(at) {
            // (a size is only remembered once the window has rested at it: look again then, though
            // nothing else asks for a frame)
            ctx.request_repaint_after(wait);
        }
        let moved = app.ui.settings.library_path != self.library;
        if !moved && now - self.checked < 3.0 {
            return;
        }
        self.checked = now;
        match self.save(app) {
            Ok(()) => self.failing = false,
            Err(e) => self.report_failure(app, e),
        }
    }
}
