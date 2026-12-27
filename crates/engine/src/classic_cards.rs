//! LightCraft Classic: what a memory card or camera holds, said quietly. Lightroom opens its Import window over whatever
//! you are doing when a card goes in; Classic shows a line in the identity plate instead ("EOS_DIGITAL · 248 photos",
//! Import…, ✕), and remembers the cards you waved away.
//!
//! This module is the engine half: a card's summary (how many photos, the newest, a fingerprint) read on a worker
//! thread, the memory of dismissed and imported cards (`<config>/classic-cards.json`), and, for those who ask for it,
//! removable drives without a `DCIM` folder that hold photos. The frontend decides when to show what
//! (`ui-egui/src/classic/cards.rs`).
//!
//! A fingerprint is the volume's name, the names of the folders in `DCIM`, how many photos there are and the newest
//! one's name and time: the same card put back is the same fingerprint (and stays quiet once dismissed); the same card
//! with new photos on it is a new one (and is offered again).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The memory file in the settings folder.
pub const MEMORY_FILE: &str = "classic-cards.json";
/// Cards remembered (dismissed or imported), most recent kept.
pub const REMEMBERED: usize = 64;
/// Entries looked at on a card at most (a card with more is summarised from these).
pub const CAP: usize = 20_000;

/// What is on a card.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// The volume's name.
    pub volume: String,
    /// The folder the photos are under (`DCIM`, or the drive's root).
    pub path: String,
    pub photos: u64,
    pub bytes: u64,
    /// The newest photo's name and modification time (unix seconds).
    pub newest: Option<(String, i64)>,
    /// The folders directly in `DCIM` (`100CANON`, …).
    pub folders: Vec<String>,
    /// More entries than [`CAP`]: the counts are of the first ones.
    pub truncated: bool,
    pub fingerprint: String,
}

/// FNV-1a, 64 bits: stable across builds (a fingerprint is kept on disk).
fn fnv(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for b in part.iter().chain(std::iter::once(&0u8)) {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

fn mtime(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

/// The fingerprint of a card from what [`summary`] found.
pub fn fingerprint(volume: &str, folders: &[String], photos: u64, newest: Option<&(String, i64)>) -> String {
    let count = photos.to_string();
    let (name, time) = newest.map_or((String::new(), String::new()), |(n, t)| (n.clone(), t.to_string()));
    let mut parts: Vec<&[u8]> = vec![volume.as_bytes(), count.as_bytes(), name.as_bytes(), time.as_bytes()];
    parts.extend(folders.iter().map(|f| f.as_bytes()));
    format!("{:016x}", fnv(&parts))
}

/// Read what is under `photos` (a card's `DCIM`, or a drive's root) on the volume `volume`: photos and videos the import
/// takes, at most `depth` folders down and [`CAP`] entries in all. Never follows links; hidden files (`._` resource
/// forks) don't count.
pub fn summary(volume: &str, photos: &Path, depth: usize) -> Summary {
    let mut s = Summary { volume: volume.to_string(), path: photos.to_string_lossy().to_string(), ..Default::default() };
    let mut folders: Vec<String> = std::fs::read_dir(photos)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.'))
        .collect();
    folders.sort();
    let mut seen = 0usize;
    let mut stack = vec![(photos.to_path_buf(), 0usize)];
    'walk: while let Some((dir, d)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > CAP {
                s.truncated = true;
                break 'walk;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                if d + 1 < depth {
                    stack.push((e.path(), d + 1));
                }
            } else if t.is_file() && is_media(&e.path()) {
                let Ok(m) = e.metadata() else { continue };
                s.photos += 1;
                s.bytes += m.len();
                let at = mtime(&m);
                if s.newest.as_ref().is_none_or(|(n, t)| (at, &name) > (*t, n)) {
                    s.newest = Some((name, at));
                }
            }
        }
    }
    s.fingerprint = fingerprint(volume, &folders, s.photos, s.newest.as_ref());
    s.folders = folders;
    s
}

/// A photo the import takes, or a camera video (a card's videos are worth saying too).
fn is_media(p: &Path) -> bool {
    crate::import::is_supported(p) || p.extension().is_some_and(|e| ["mov", "mp4", "mts", "m4v", "avi"].iter().any(|v| e.eq_ignore_ascii_case(v)))
}

/// Why a card is remembered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Dismissed,
    Imported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Remembered {
    pub fingerprint: String,
    pub volume: String,
    pub kind: Kind,
    /// Unix seconds.
    pub at: i64,
}

/// The cards remembered, most recent last.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Memory {
    pub cards: Vec<Remembered>,
}

impl Memory {
    /// Whether this card (this fingerprint) was dismissed or imported.
    pub fn knows(&self, fingerprint: &str) -> bool {
        self.cards.iter().any(|c| c.fingerprint == fingerprint)
    }

    /// Remember a card; the oldest go past [`REMEMBERED`].
    pub fn remember(&mut self, s: &Summary, kind: Kind, at: i64) {
        self.cards.retain(|c| c.fingerprint != s.fingerprint);
        self.cards.push(Remembered { fingerprint: s.fingerprint.clone(), volume: s.volume.clone(), kind, at });
        let over = self.cards.len().saturating_sub(REMEMBERED);
        self.cards.drain(..over);
    }

    /// Forget the dismissed cards (Settings ▸ Import ▸ Forget Dismissed Cards); imported ones stay remembered.
    pub fn forget_dismissed(&mut self) -> usize {
        let before = self.cards.len();
        self.cards.retain(|c| c.kind != Kind::Dismissed);
        before - self.cards.len()
    }

    pub fn dismissed(&self) -> usize {
        self.cards.iter().filter(|c| c.kind == Kind::Dismissed).count()
    }

    pub fn load(path: &Path) -> Memory {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, path)
    }
}

/// Where the dismissed cards are remembered: `LIGHTCRAFT_CONFIG_DIR/classic-cards.json` when that is set (scripts,
/// tests), else LightCraft Classic's own folder in Application Support on macOS (upstream's settings folder is left
/// alone), else the settings folder; nowhere in unit tests.
pub fn memory_path() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("LIGHTCRAFT_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d).join(MEMORY_FILE));
    }
    if cfg!(test) {
        return None;
    }
    if cfg!(target_os = "macos") {
        return Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support/LightCraft Classic").join(MEMORY_FILE));
    }
    crate::config::config_dir().map(|d| d.join(MEMORY_FILE))
}

/// Whether the volume at `root` is removable or ejectable media (an SD card in a reader, a USB stick, a camera), and
/// not an internal or network disk. Asks `diskutil` (macOS), cached per volume for the run; `false` elsewhere.
pub fn removable(root: &Path) -> bool {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static SEEN: Mutex<Option<HashMap<PathBuf, bool>>> = Mutex::new(None);
    if let Some(&v) = SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(root) {
        return v;
    }
    let v = removable_now(root);
    SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(root.to_path_buf(), v);
    v
}

#[cfg(target_os = "macos")]
fn removable_now(root: &Path) -> bool {
    let Ok(out) = std::process::Command::new("/usr/sbin/diskutil").arg("info").arg("-plist").arg(root).output() else { return false };
    if !out.status.success() {
        return false;
    }
    plist_says_removable(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(not(target_os = "macos"))]
fn removable_now(_: &Path) -> bool {
    false
}

/// From `diskutil info -plist`: removable or ejectable media that is not internal and not a network share.
pub fn plist_says_removable(xml: &str) -> bool {
    let flag = |key: &str| -> Option<bool> {
        let at = xml.find(&format!("<key>{key}</key>"))?;
        let rest = xml[at + key.len() + 11..].trim_start();
        if rest.starts_with("<true/>") {
            Some(true)
        } else if rest.starts_with("<false/>") {
            Some(false)
        } else {
            None
        }
    };
    let removable = flag("RemovableMedia").or(flag("Removable")).unwrap_or(false) || flag("Ejectable").unwrap_or(false);
    let internal = flag("Internal").unwrap_or(false);
    let network = xml.contains("<key>FilesystemType</key>") && (xml.contains("<string>smbfs</string>") || xml.contains("<string>nfs</string>") || xml.contains("<string>afpfs</string>"));
    removable && !internal && !network
}

/// Removable drives under the mount folders that have no `DCIM` folder but hold photos within two folders of their
/// root (a card filled by a scanner or a phone, a USB stick of photos), as devices. Slow-ish (asks `diskutil` once per
/// volume and lists folders): on a worker thread only.
pub fn photo_drives(known: &[crate::devices::Device]) -> Vec<(crate::devices::Device, Summary)> {
    let mut out = Vec::new();
    for parent in crate::devices::mount_parents() {
        let Ok(rd) = std::fs::read_dir(&parent) else { continue };
        let mut roots: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| !p.is_symlink() && p.is_dir()).collect();
        roots.sort();
        for root in roots {
            let r = root.to_string_lossy().to_string();
            if known.iter().any(|d| d.root == r) || crate::devices::dcim_in(&root).is_some() || !removable(&root) {
                continue;
            }
            let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| r.clone());
            let s = summary(&name, &root, 3);
            if s.photos > 0 {
                out.push((crate::devices::Device { name, path: r.clone(), root: r, camera: None }, s));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lc-classic-cards-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn photo(p: &Path, secs: u64) {
        std::fs::write(p, b"raw").unwrap();
        let f = std::fs::File::options().write(true).open(p).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
    }

    #[test]
    fn a_cards_summary_counts_its_photos_and_its_fingerprint_follows_new_ones() {
        let root = scratch("summary");
        let dcim = root.join("EOS_DIGITAL/DCIM");
        std::fs::create_dir_all(dcim.join("100CANON")).unwrap();
        std::fs::create_dir_all(dcim.join("101CANON")).unwrap();
        photo(&dcim.join("100CANON/IMG_0001.CR3"), 1_700_000_000);
        photo(&dcim.join("100CANON/IMG_0002.CR3"), 1_700_000_100);
        photo(&dcim.join("101CANON/MVI_0003.MP4"), 1_700_000_050);
        photo(&dcim.join("100CANON/._IMG_0001.CR3"), 1_700_000_900);
        std::fs::write(dcim.join("100CANON/IMG_0001.THM"), b"x").unwrap();
        let s = summary("EOS_DIGITAL", &dcim, 4);
        assert_eq!((s.photos, s.bytes, s.truncated), (3, 9, false), "{s:?}");
        assert_eq!(s.newest, Some(("IMG_0002.CR3".to_string(), 1_700_000_100)));
        assert_eq!(s.folders, ["100CANON", "101CANON"]);
        // the same card again: the same fingerprint
        assert_eq!(summary("EOS_DIGITAL", &dcim, 4).fingerprint, s.fingerprint);
        // another card with the same photos: another fingerprint
        assert_ne!(summary("NIKON Z 8", &dcim, 4).fingerprint, s.fingerprint);
        // a new photo on it: a new fingerprint
        photo(&dcim.join("101CANON/IMG_0004.CR3"), 1_700_000_200);
        let t = summary("EOS_DIGITAL", &dcim, 4);
        assert_eq!(t.photos, 4);
        assert_ne!(t.fingerprint, s.fingerprint);
        // shallow: only the first level
        assert_eq!(summary("EOS_DIGITAL", &dcim, 1).photos, 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_memory_keeps_the_newest_cards_and_forgets_dismissed_ones_on_request() {
        let root = scratch("memory");
        let path = root.join("cfg").join(MEMORY_FILE);
        let card = |k: usize| Summary { volume: format!("CARD{k}"), fingerprint: format!("{k:016x}"), ..Default::default() };
        let mut m = Memory::load(&path);
        assert!(m.cards.is_empty());
        for k in 0..70 {
            m.remember(&card(k), if k % 2 == 0 { Kind::Dismissed } else { Kind::Imported }, k as i64);
        }
        assert_eq!(m.cards.len(), REMEMBERED);
        assert!(!m.knows(&card(0).fingerprint) && m.knows(&card(69).fingerprint), "the oldest went");
        // dismissing again moves it to the newest
        m.remember(&card(6), Kind::Dismissed, 100);
        assert_eq!(m.cards.last().unwrap().fingerprint, card(6).fingerprint);
        assert_eq!(m.cards.len(), REMEMBERED);
        m.save(&path).unwrap();
        let mut back = Memory::load(&path);
        assert_eq!(back, m);
        let n = back.dismissed();
        assert_eq!(back.forget_dismissed(), n);
        assert!(back.cards.iter().all(|c| c.kind == Kind::Imported) && back.cards.len() == REMEMBERED - n);
        std::fs::write(&path, b"{oops").unwrap();
        assert_eq!(Memory::load(&path), Memory::default(), "a bad file is an empty memory");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn diskutil_removable_media() {
        let card = "<dict><key>Ejectable</key><true/><key>FilesystemType</key><string>exfat</string><key>Internal</key><false/><key>RemovableMedia</key><true/></dict>";
        assert!(plist_says_removable(card));
        let internal = "<dict><key>Ejectable</key><false/><key>Internal</key><true/><key>RemovableMedia</key><false/></dict>";
        assert!(!plist_says_removable(internal));
        let usb_ssd = "<dict><key>Ejectable</key><true/><key>Internal</key><false/><key>RemovableMedia</key><false/></dict>";
        assert!(plist_says_removable(usb_ssd), "an external drive that can be ejected");
        let share = "<dict><key>Ejectable</key><true/><key>FilesystemType</key><string>smbfs</string><key>Internal</key><false/></dict>";
        assert!(!plist_says_removable(share));
    }
}
