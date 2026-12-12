//! LightCraft Classic's import assistant: what Lightroom Classic and Camera Raw left on this computer.
//!
//! Catalogs in the usual places, and Adobe's own folders of Develop presets, imported preset packs, camera and
//! creative profiles and saved curves. Everything is only read. The Setup Assistant shows what was found and the
//! `classic.lightroom.*` commands (and the MCP server's `lightroom_import` tool) bring it in through the importers
//! the app already has (`library.importLightroom`, `preset.import`, `profile.import`).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// What was found.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub catalogs: Vec<PathBuf>,
    /// Adobe's folders that hold presets or profiles, and how many such files they hold in all.
    pub preset_dirs: Vec<PathBuf>,
    pub preset_files: usize,
    /// Of those, the `.dcp` and `.cube` profiles (they go through `profile.import`).
    pub profile_files: usize,
    /// Adobe lens profiles (`.lcp`): counted so the assistant can say they aren't read; lensfun's database is used.
    pub lens_profiles: usize,
}

const PRESET_EXTS: [&str; 4] = ["xmp", "lrtemplate", "dcp", "cube"];

/// Files under `dir` (at most `depth` folders down) whose extension is one of `exts`.
fn files_in(dir: &Path, exts: &[&str], depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        match e.file_type() {
            Ok(t) if t.is_dir() => {
                // a catalog's own data and its backups aren't catalogs to offer
                if depth > 0 && !name.starts_with('.') && !name.ends_with(".lrdata") && !name.eq_ignore_ascii_case("Backups") {
                    files_in(&p, exts, depth - 1, out);
                }
            }
            Ok(t) if t.is_file() => {
                if p.extension().and_then(|x| x.to_str()).is_some_and(|x| exts.iter().any(|e| e.eq_ignore_ascii_case(x))) {
                    out.push(p);
                }
            }
            _ => {}
        }
    }
}

/// Look in `home` (the user's home folder).
pub fn look_in(home: &Path) -> Found {
    let mut f = Found::default();
    for dir in ["Pictures", "Documents", "Desktop"] {
        files_in(&home.join(dir), &["lrcat"], 3, &mut f.catalogs);
    }
    f.catalogs.sort();
    let adobe = home.join("Library/Application Support/Adobe");
    for dir in ["CameraRaw/Settings", "CameraRaw/ImportedSettings", "CameraRaw/CameraProfiles", "CameraRaw/Curves", "Lightroom/Develop Presets"] {
        let d = adobe.join(dir);
        let mut files = Vec::new();
        files_in(&d, &PRESET_EXTS, 6, &mut files);
        if !files.is_empty() {
            f.preset_files += files.len();
            f.profile_files += files.iter().filter(|p| p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("dcp") || x.eq_ignore_ascii_case("cube"))).count();
            f.preset_dirs.push(d);
        }
    }
    let mut lcp = Vec::new();
    files_in(&adobe.join("CameraRaw/LensProfiles"), &["lcp"], 6, &mut lcp);
    f.lens_profiles = lcp.len();
    f
}

pub fn look() -> Found {
    std::env::var_os("HOME").map(PathBuf::from).map(|h| look_in(&h)).unwrap_or_default()
}

impl Found {
    pub fn to_json(&self) -> Value {
        let s = |v: &[PathBuf]| v.iter().map(|p| p.display().to_string()).collect::<Vec<_>>();
        json!({
            "catalogs": s(&self.catalogs),
            "presetFolders": s(&self.preset_dirs),
            "presetFiles": self.preset_files,
            "profileFiles": self.profile_files,
            "adobeLensProfiles": self.lens_profiles,
            "note": "Catalogs import with library.importLightroom {path}; presets and profiles with classic.lightroom.importPresets. Adobe .lcp lens profiles are not read: lens corrections use the lensfun database.",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_catalogs_and_presets_and_skips_backups() {
        let home = std::env::temp_dir().join(format!("lc-classic-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let h = home.as_path();
        let mk = |p: &str| {
            let f = h.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b"x").unwrap();
        };
        mk("Pictures/Trip/Trip.lrcat");
        mk("Pictures/Trip/Backups/2026/Trip.lrcat");
        mk("Pictures/Trip/Trip Previews.lrdata/x.lrcat");
        mk("Library/Application Support/Adobe/CameraRaw/Settings/Mine.xmp");
        mk("Library/Application Support/Adobe/CameraRaw/CameraProfiles/Cam.dcp");
        mk("Library/Application Support/Adobe/CameraRaw/LensProfiles/1.0/Canon/a.lcp");
        let f = look_in(h);
        assert_eq!(f.catalogs, vec![h.join("Pictures/Trip/Trip.lrcat")]);
        assert_eq!((f.preset_files, f.profile_files, f.preset_dirs.len(), f.lens_profiles), (2, 1, 2, 1));
        let _ = std::fs::remove_dir_all(&home);
    }
}
