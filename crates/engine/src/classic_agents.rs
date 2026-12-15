//! LightCraft Classic's own switch for assistants (the MCP connector): whether `lightcraft-cli mcp` may use the open
//! window. Upstream leaves that to the ArtCraft Launcher's switch; Classic is installed on its own, so it keeps the
//! owner's choice in `classic-agents.json` in the settings folder. Only the Setup Assistant writes it (a click by the
//! person at the window): no command does, so an assistant can't let itself in.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn file() -> Option<PathBuf> {
    crate::config::config_dir().map(|d| d.join("classic-agents.json"))
}

fn read() -> bool {
    file()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .is_some_and(|v| v["allow"].as_bool() == Some(true))
}

/// Whether the owner lets assistants use the open window (read from disk at most once a second).
pub fn allowed() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    match *last {
        Some((at, v)) if at.elapsed() < Duration::from_secs(1) => v,
        _ => {
            let v = !cfg!(test) && read();
            *last = Some((Instant::now(), v));
            v
        }
    }
}

/// The Setup Assistant's switch.
pub fn set(allow: bool) -> Result<(), String> {
    let path = file().ok_or("LightCraft has no settings folder")?;
    std::fs::write(&path, serde_json::json!({"allow": allow}).to_string()).map_err(|e| format!("couldn't save {}: {e}", path.display()))?;
    Ok(())
}

/// What the switch says now, read from disk (the Setup Assistant's own display).
pub fn saved() -> bool {
    read()
}

/// Whether this program is LightCraft Classic's: the app or the `lightcraft-cli` inside its bundle (the app's
/// program sits beside it), or `LIGHTCRAFT_CLASSIC=1`.
pub fn classic_program() -> bool {
    if std::env::var_os("LIGHTCRAFT_CLASSIC").is_some_and(|v| v == "1") {
        return true;
    }
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("LightCraft Classic").exists())).unwrap_or(false)
}

/// The library the Classic app opens: `$LIGHTCRAFT_LIBRARY`, else `~/Pictures/LightCraft Classic Library`, when it exists.
pub fn library() -> Option<PathBuf> {
    let dir = std::env::var_os("LIGHTCRAFT_LIBRARY")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Pictures").join(crate::library::DEFAULT_NAME)))?;
    dir.is_dir().then_some(dir)
}
