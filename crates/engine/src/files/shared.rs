//! One raw decode for every size of a photo.
//!
//! Opening a photo develops its raw at several sizes, often at once: the grid's thumbnail, the loupe's preview, the
//! neighbour prefetch, 1:1 and an export at full size. Each used to read and decode the whole file again (for a Canon
//! CR3 most of the time a decode takes), and the loupe's job and the prefetch of the same photo decoded it side by
//! side. The part of a decode that doesn't depend on the size ([`super::load::prepare`]: the decoded mosaic with its
//! outlier photosites replaced, and the colour fitted to it) is now made once per file and shared:
//!
//! - a decode of a file whose preparation is under way waits for it instead of making its own;
//! - a prepared raw is kept a short while ([`KEEP_FOR`]) in a small store (an eighth of the memory budget, the photo
//!   the user is looking at last to go), so the next size of the same photo starts from it.
//!
//! The pixels are the same bits a decode of its own gives: the shared part is only ever read
//! ([`super::load::develop_prepared`]). Only the filesystem loaders use it, for decodes without an imported camera
//! profile, keyed by the file's path, size and modification time and by the outlier setting and limit, so a kept one
//! never stands in for another file or setting; what else a decode reads (the Camera Raw exposure estimates, the
//! profiles installed) is at most [`KEEP_FOR`] old, as a decoded source in [`crate::media::MediaCache`] can be older.

use super::load::{Loaded, Prepared, PreparedRaw, develop_prepared, prepare};
use crate::media::{DenoiseSpec, RawDecode};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime};
use web_time::Instant;

/// How long a prepared raw is kept after it was last used.
pub(crate) const KEEP_FOR: Duration = Duration::from_secs(30);

/// What a load develops.
#[derive(Clone, Copy)]
pub(super) enum Want<'a> {
    /// The picture at its size.
    Plain,
    /// A thumbnail: a DNG that keeps smaller copies of its raw image develops one of those ([`crate::media::ReducedLoader`]).
    Reduced,
    /// The picture and the photo's denoised one beside it ([`crate::media::PairLoader`]).
    Pair(&'a DenoiseSpec),
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Key {
    path: String,
    len: u64,
    modified: Option<SystemTime>,
    outliers: bool,
    /// Decoded for a measured look (`RawDecode::for_look`: the starting colour's table left out).
    for_look: bool,
    /// [`super::hot_pixel_limit`] when `outliers`.
    limit: u64,
    /// [`data_generation`]: the data a preparation reads besides the file (Camera Raw's tables, the exposure estimates,
    /// the lens database).
    data: u64,
}

/// Changes whenever the data [`super::load::prepare`] reads besides the file and [`RawDecode`] may have: the Adobe
/// table and the JPEG exposure estimates (Camera Raw's base and exposure; `files::camera_raw_key` puts them in the
/// photo's decode keys) and the lens database (the starting colour is fitted through a database profile;
/// `media::quick::lens_key` and `cmd::lens_refresh`). A source decoded again because one of them changed must not be
/// developed from a preparation made before.
fn data_generation() -> u64 {
    crate::adobe_cameras::cache_key()
        ^ crate::exposure_estimate::cache_key().rotate_left(17)
        ^ crate::lens_profiles::generation().wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(41)
}

/// A preparation under way: `None` until it ends, then the prepared raw (`None`: there is none to share — not a raw,
/// a failure, a reduced copy — and each waiter decodes on its own).
struct Pending {
    done: Mutex<Option<Option<Arc<PreparedRaw>>>>,
    cv: Condvar,
    /// Made for interactive work.
    interactive: bool,
}

impl Pending {
    fn wait(&self) -> Option<Arc<PreparedRaw>> {
        let mut g = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        while g.is_none() {
            g = self.cv.wait(g).unwrap_or_else(PoisonError::into_inner);
        }
        g.clone().flatten()
    }

    fn finish(&self, raw: Option<Arc<PreparedRaw>>) {
        *self.done.lock().unwrap_or_else(PoisonError::into_inner) = Some(raw);
        self.cv.notify_all();
    }
}

enum Entry {
    Pending(Arc<Pending>),
    Ready {
        raw: Arc<PreparedRaw>,
        used: Instant,
        /// Used by interactive work (the loupe, an export), not only by background work (grid, prefetch): kept longest.
        interactive: bool,
    },
}

static STORE: Mutex<Vec<(Key, Entry)>> = Mutex::new(Vec::new());

fn store() -> std::sync::MutexGuard<'static, Vec<(Key, Entry)>> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Bytes the kept prepared raws may hold together: an eighth of the memory budget.
fn capacity() -> usize {
    crate::memory::budget() / 8
}

/// Drop what was last used [`KEEP_FOR`] ago, then the least wanted until the rest fits [`capacity`]: background-only
/// entries before interactive ones, older before newer.
fn trim(s: &mut Vec<(Key, Entry)>, now: Instant, cap: usize) {
    s.retain(|(_, e)| !matches!(e, Entry::Ready { used, .. } if now.duration_since(*used) > KEEP_FOR));
    loop {
        let held: usize = s.iter().map(|(_, e)| if let Entry::Ready { raw, .. } = e { raw.bytes() } else { 0 }).sum();
        if held <= cap {
            return;
        }
        let victim = s
            .iter()
            .enumerate()
            .filter_map(|(i, (_, e))| match e {
                Entry::Ready { used, interactive, .. } => Some((*interactive, *used, i)),
                Entry::Pending(_) => None,
            })
            .min();
        match victim {
            Some((_, _, i)) => {
                s.remove(i);
            }
            None => return,
        }
    }
}

/// What a load finds for its file.
enum Found {
    Ready(Arc<PreparedRaw>),
    /// Under way for a load this one waits for.
    Wait(Arc<Pending>),
    /// This load prepares it: registered (`Some`) when asked to register.
    Prepare(Option<Arc<Pending>>),
    /// Under way, and this load doesn't wait for it: it decodes on its own.
    Own,
}

/// Look `key` up, and with `register` take the preparation on when this load is to make it. Interactive work (the
/// loupe, an export) doesn't wait for background work's preparation (the prefetch of the photo just stepped to, slowed
/// by the other prefetches running with it): it makes its own, and later loads wait for that one.
fn find(key: &Key, interactive: bool, may_wait: bool, register: bool) -> Found {
    let now = Instant::now();
    let mut s = store();
    trim(&mut s, now, capacity());
    let at = s.iter().position(|(k, _)| k == key);
    match at.map(|i| &mut s[i].1) {
        Some(Entry::Ready { raw, used, interactive: i }) => {
            *used = now;
            *i |= interactive;
            return Found::Ready(raw.clone());
        }
        Some(Entry::Pending(p)) if may_wait && (p.interactive || !interactive) => return Found::Wait(p.clone()),
        Some(Entry::Pending(_)) if !may_wait => return Found::Own,
        _ if !register => return Found::Prepare(None),
        _ => {}
    }
    let p = Arc::new(Pending { done: Mutex::new(None), cv: Condvar::new(), interactive });
    match at {
        Some(i) => s[i].1 = Entry::Pending(p.clone()),
        None => s.push((key.clone(), Entry::Pending(p.clone()))),
    }
    Found::Prepare(Some(p))
}

/// Interactive work used the prepared raw of `key`: it is kept longest.
fn touch(key: &Key, interactive: bool) {
    if let Some((_, Entry::Ready { used, interactive: i, .. })) = store().iter_mut().find(|(k, _)| k == key) {
        *used = Instant::now();
        *i |= interactive;
    }
}

/// Ends a registered preparation: its waiters are told, and the prepared raw is kept (`keep`) or the entry removed. A
/// preparation that ends without [`Registration::publish`] (an error, a panic, nothing to share) removes its entry and
/// sends its waiters to decode on their own.
struct Registration {
    key: Key,
    pending: Arc<Pending>,
    interactive: bool,
    ended: bool,
}

impl Registration {
    fn publish(mut self, raw: &Arc<PreparedRaw>, keep: bool) {
        self.ended = true;
        let now = Instant::now();
        {
            let mut s = store();
            let at = s.iter().position(|(k, e)| *k == self.key && matches!(e, Entry::Pending(p) if Arc::ptr_eq(p, &self.pending)));
            if let Some(i) = at {
                if keep && raw.bytes() <= capacity() {
                    s[i].1 = Entry::Ready { raw: raw.clone(), used: now, interactive: self.interactive };
                } else {
                    s.remove(i);
                }
            }
            trim(&mut s, now, capacity());
        }
        self.pending.finish(Some(raw.clone()));
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        store().retain(|(k, e)| !(*k == self.key && matches!(e, Entry::Pending(p) if Arc::ptr_eq(p, &self.pending))));
        self.pending.finish(None);
    }
}

/// A prepared raw `want` may develop from: a thumbnail never takes a DNG's (the file may keep a smaller copy to develop).
fn usable(raw: Option<Arc<PreparedRaw>>, want: Want<'_>) -> Option<Arc<PreparedRaw>> {
    raw.filter(|r| !(matches!(want, Want::Reduced) && r.is_dng()))
}

fn profile_note(what: &str, path: &str, max_edge: usize, t: Instant) {
    if lightcraft_pipeline::profiling() {
        let name = std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
        let edge = if max_edge == usize::MAX { "full".to_string() } else { max_edge.to_string() };
        eprintln!("[profile] raw prepare {what} {name} (max {edge}) in {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    }
}

/// Load `path` at `max_edge` as `want` says through the shared preparation. It counts at the
/// [`crate::memory::work_gate`] as a decode of its own does: the file's size times `expands.0` for a thumbnail,
/// `expands.1` for anything larger.
pub(super) fn load(path: &str, max_edge: usize, with: RawDecode<'_>, want: Want<'_>, expands: (usize, usize)) -> Result<Loaded, String> {
    let t = Instant::now();
    let meta = std::fs::metadata(path).ok();
    let len = meta.as_ref().map_or(0, |m| usize::try_from(m.len()).unwrap_or(usize::MAX));
    let weight = len.saturating_mul(if max_edge <= crate::media::SourceLevel::Thumb.max_edge() { expands.0 } else { expands.1 });
    let interactive = !crate::memory::is_background();
    // a decode with an imported camera profile is not shared (its profile is not part of the key)
    let key = meta.as_ref().filter(|_| with.dcp.is_none()).map(|m| Key {
        path: path.to_string(),
        len: m.len(),
        modified: m.modified().ok(),
        outliers: with.outliers,
        for_look: with.for_look,
        limit: if with.outliers { super::hot_pixel_limit().to_bits() } else { 0 },
        data: data_generation(),
    });
    let Some(key) = key else { return own(path, max_edge, with, want, weight) };
    // a rayon worker never waits for another thread's preparation: that one may need this worker to finish
    let may_wait = rayon::current_thread_index().is_none();
    // kept or under way: no file read, no decode
    let shared = match find(&key, interactive, may_wait, false) {
        Found::Ready(r) => usable(Some(r), want),
        Found::Wait(p) => usable(p.wait(), want),
        Found::Own => return own(path, max_edge, with, want, weight),
        Found::Prepare(_) => None,
    };
    if let Some(raw) = shared {
        touch(&key, interactive);
        profile_note("shared", path, max_edge, t);
        return develop_gated(raw, max_edge, want, weight);
    }
    let gate = crate::memory::work_gate();
    let permit = if crate::memory::is_background() { gate.acquire(weight) } else { gate.acquire_urgent(weight) };
    // (looked for again: another decode of the file may have started while this one waited at the gate)
    let pending = match find(&key, interactive, may_wait, true) {
        Found::Ready(r) => {
            let Some(raw) = usable(Some(r), want) else {
                drop(permit);
                return own(path, max_edge, with, want, weight);
            };
            profile_note("shared", path, max_edge, t);
            let r = rayon::scope(|_| develop_with(raw, max_edge, want));
            drop(permit);
            crate::memory::release();
            return r;
        }
        Found::Wait(p) => {
            // waits without its permit: the decode it waits for holds its own
            drop(permit);
            if let Some(raw) = usable(p.wait(), want) {
                touch(&key, interactive);
                profile_note("shared", path, max_edge, t);
                return develop_gated(raw, max_edge, want, weight);
            }
            return own(path, max_edge, with, want, weight);
        }
        Found::Own | Found::Prepare(None) => {
            drop(permit);
            return own(path, max_edge, with, want, weight);
        }
        Found::Prepare(Some(p)) => p,
    };
    let registration = Registration { key, pending, interactive, ended: false };
    let bytes = crate::read_file::read_regular(path, crate::read_file::MAX_MEDIA_BYTES).map_err(|e| format!("{path}: {e}"))?;
    let r = rayon::scope(move |_| -> Result<Loaded, String> {
        match prepare(std::borrow::Cow::Owned(bytes), max_edge, matches!(want, Want::Reduced), with, None)? {
            Prepared::Done(loaded) => Ok(*loaded),
            // a reduced copy is only good for this thumbnail
            Prepared::Raw(raw) if raw.reduced => develop_with(Arc::new(*raw), max_edge, want),
            Prepared::Raw(raw) => {
                let raw = Arc::new(*raw);
                profile_note("made", path, max_edge, t);
                #[cfg(test)]
                tests::made(&registration.key);
                // a full-size decode (an export, 1:1) is not kept: it would copy its mosaic to develop it, and the
                // smaller sizes of the photo are usually made by then
                registration.publish(&raw, max_edge != usize::MAX);
                develop_with(raw, max_edge, want)
            }
        }
    });
    drop(permit);
    crate::memory::release();
    r
}

fn develop_with(raw: Arc<PreparedRaw>, max_edge: usize, want: Want<'_>) -> Result<Loaded, String> {
    develop_prepared(raw, max_edge, if let Want::Pair(spec) = want { Some(spec) } else { None })
}

fn develop_gated(raw: Arc<PreparedRaw>, max_edge: usize, want: Want<'_>, weight: usize) -> Result<Loaded, String> {
    let gate = crate::memory::work_gate();
    let _permit = if crate::memory::is_background() { gate.acquire(weight) } else { gate.acquire_urgent(weight) };
    let r = rayon::scope(|_| develop_with(raw, max_edge, want));
    crate::memory::release();
    r
}

/// A decode of its own, as before the shared preparation.
fn own(path: &str, max_edge: usize, with: RawDecode<'_>, want: Want<'_>, weight: usize) -> Result<Loaded, String> {
    let gate = crate::memory::work_gate();
    let _permit = if crate::memory::is_background() { gate.acquire(weight) } else { gate.acquire_urgent(weight) };
    let bytes = crate::read_file::read_regular(path, crate::read_file::MAX_MEDIA_BYTES).map_err(|e| format!("{path}: {e}"))?;
    let r = match want {
        Want::Plain => super::load::load_vec(bytes, max_edge, with).map(|(img, info)| (img, None, info, false)),
        Want::Reduced => super::load::load_vec_reduced(bytes, max_edge, with).map(|(img, info, reduced)| (img, None, info, reduced)),
        Want::Pair(spec) => super::load::load_vec_pair(bytes, max_edge, spec, with).map(|(img, twin, info)| (img, twin, info, false)),
    };
    crate::memory::release();
    r
}

#[cfg(test)]
mod tests {
    use super::super::load::load_vec;
    use super::*;
    use crate::media::{FileLoader, ReducedLoader};

    /// The keys of the preparations made and shared.
    static MADE: Mutex<Vec<Key>> = Mutex::new(Vec::new());

    /// A preparation of `key` was made and shared.
    pub(super) fn made(key: &Key) {
        MADE.lock().unwrap_or_else(PoisonError::into_inner).push(key.clone());
    }

    /// Every preparation of `path` made: its [`Key::data`].
    fn made_of(path: &str) -> Vec<u64> {
        MADE.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|k| k.path == path).map(|k| k.data).collect()
    }

    /// The preparations of `path`: one for each version of the file and setting, and one more for each preparation of
    /// a key made already. (One made again only because another test changed the data a decode reads while this one
    /// ran, [`data_generation`]: the lens database, which some tests select, is under another key and not counted.)
    fn preparations(path: &str) -> usize {
        let made: Vec<Key> = MADE.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|k| k.path == path).cloned().collect();
        let mut versions: Vec<_> = made.iter().map(|k| (k.len, k.modified, k.outliers, k.limit)).collect();
        versions.sort_unstable();
        versions.dedup();
        let again = made.iter().enumerate().filter(|(i, k)| made[..*i].contains(k)).count();
        versions.len() + again
    }

    /// A 512 × 384 RGGB DNG: a gradient with a few hot photosites (`seed` moves them), written to `dir/name`.
    fn raw_file(dir: &std::path::Path, name: &str, seed: usize) -> (String, Vec<u8>) {
        let (w, h) = (512usize, 384usize);
        let mut data: Vec<u16> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                (600.0 + 9000.0 * (x as f32 / w as f32) * (0.4 + 0.6 * y as f32 / h as f32)) as u16
            })
            .collect();
        let n = data.len();
        for k in 0..40 {
            data[((37 + 13 * k + seed) * w + (11 * k + 5 * seed) % w) % n] = 16000;
        }
        let bytes = crate::tests_xmp::synthetic_dng_of(w, h, "RGGB", data, None, Default::default());
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        (path.to_string_lossy().into_owned(), bytes)
    }

    fn bits(img: &lightcraft_raster::Rgb32f) -> (usize, usize, Vec<u32>) {
        (img.width, img.height, img.data.iter().flat_map(|p| p.map(f32::to_bits)).collect())
    }

    const SIZES: [usize; 4] = [64, 128, 300, usize::MAX];

    fn loader() -> FileLoader {
        super::super::fs::fs_hooks().0
    }

    #[test]
    fn every_size_develops_from_one_preparation_into_the_bits_of_a_decode_of_its_own() {
        let dir = crate::tests_xmp::temp_dir("shared-sizes");
        let (path, bytes) = raw_file(&dir, "a.dng", 0);
        for outliers in [true, false] {
            let with = RawDecode { dcp: None, outliers, ..RawDecode::default() };
            for edge in SIZES {
                let (own, own_info) = load_vec(bytes.clone(), edge, with).unwrap();
                let (shared, shared_info) = loader()(&path, edge, with).unwrap();
                assert_eq!(bits(&shared), bits(&own), "max edge {edge}, outliers {outliers}: the same bits");
                assert_eq!(shared_info, own_info, "max edge {edge}, outliers {outliers}: the same facts");
            }
        }
        // one preparation per outlier setting: the full size came after the kept one
        assert_eq!(preparations(&path), 2, "prepared once for each outlier setting");
        // a thumbnail of a DNG doesn't take the kept preparation (it could keep a smaller copy), and is the same picture
        let reduced: ReducedLoader = super::super::fs::fs_reduced_loader();
        let with = RawDecode { dcp: None, outliers: true, ..RawDecode::default() };
        let (thumb, _, was_reduced) = reduced(&path, 64, with).unwrap();
        assert!(!was_reduced);
        assert_eq!(bits(&thumb), bits(&load_vec(bytes, 64, with).unwrap().0));
    }

    #[test]
    fn loads_of_one_file_at_once_wait_for_one_preparation() {
        let dir = crate::tests_xmp::temp_dir("shared-at-once");
        let (path, bytes) = raw_file(&dir, "b.dng", 1);
        let with = RawDecode { dcp: None, outliers: true, ..RawDecode::default() };
        let edges = [64usize, 128, 300, 300, 128, 64];
        let start = std::sync::Barrier::new(edges.len());
        let got: Vec<_> = std::thread::scope(|s| {
            let handles: Vec<_> = edges
                .iter()
                .map(|&edge| {
                    let (path, start) = (&path, &start);
                    s.spawn(move || {
                        start.wait();
                        (edge, loader()(path, edge, with).unwrap().0)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for (edge, img) in got {
            assert_eq!(bits(&img), bits(&load_vec(bytes.clone(), edge, with).unwrap().0), "max edge {edge}");
        }
        assert_eq!(preparations(&path), 1, "six loads at once, one preparation");
    }

    #[test]
    fn a_changed_file_is_prepared_again() {
        let dir = crate::tests_xmp::temp_dir("shared-changed");
        let with = RawDecode { dcp: None, outliers: true, ..RawDecode::default() };
        let (path, _) = raw_file(&dir, "c.dng", 2);
        loader()(&path, 128, with).unwrap();
        // the same name, other photosites and another length
        let (w, h) = (256usize, 192usize);
        let data = vec![4000u16; w * h];
        let bytes = crate::tests_xmp::synthetic_dng_of(w, h, "RGGB", data, None, Default::default());
        std::fs::write(&path, &bytes).unwrap();
        let (img, _) = loader()(&path, 128, with).unwrap();
        assert_eq!(bits(&img), bits(&load_vec(bytes, 128, with).unwrap().0), "the new file's picture");
        assert_eq!(preparations(&path), 2);
    }

    fn key(name: &str) -> Key {
        Key { path: format!("/nowhere/{name}"), len: 1, modified: None, outliers: true, for_look: false, limit: 0, data: 0 }
    }

    /// A lens database change (or a change in Camera Raw's data) is a decode of its own: the preparation made before
    /// it is not used for the source decoded again because of it.
    #[test]
    fn a_change_in_the_data_a_decode_reads_prepares_it_again() {
        let dir = crate::tests_xmp::temp_dir("shared-data");
        let with = RawDecode { dcp: None, outliers: true, ..RawDecode::default() };
        let (path, _) = raw_file(&dir, "e.dng", 4);
        loader()(&path, 128, with).unwrap();
        loader()(&path, 64, with).unwrap();
        assert_eq!(preparations(&path), 1, "kept for the second size");
        let before = made_of(&path).len();
        crate::lens_profiles::reload();
        loader()(&path, 128, with).unwrap();
        let made = made_of(&path);
        assert!(made.len() > before, "made again after the lens database changed: {made:?}");
        assert_ne!(made.first(), made.last(), "under another key");
    }

    #[test]
    fn interactive_work_does_not_wait_for_a_prefetch_but_a_prefetch_waits_for_it() {
        let k = key("policy.raf");
        let Found::Prepare(Some(prefetch)) = find(&k, false, true, true) else { panic!("the prefetch prepares it") };
        assert!(matches!(find(&k, false, true, true), Found::Wait(p) if Arc::ptr_eq(&p, &prefetch)), "another prefetch waits for it");
        assert!(matches!(find(&k, true, true, false), Found::Prepare(None)), "the loupe doesn't wait for it");
        let Found::Prepare(Some(loupe)) = find(&k, true, true, true) else { panic!("the loupe prepares its own") };
        assert!(matches!(find(&k, false, true, true), Found::Wait(p) if Arc::ptr_eq(&p, &loupe)), "a prefetch waits for the loupe's");
        assert!(matches!(find(&k, true, true, true), Found::Wait(p) if Arc::ptr_eq(&p, &loupe)), "so does the loupe's thumbnail");
        assert!(matches!(find(&k, true, false, true), Found::Own), "a rayon worker never waits");
        // the prefetch ending first neither keeps its raw in the loupe's place nor removes the loupe's
        drop(Registration { key: k.clone(), pending: prefetch.clone(), interactive: false, ended: false });
        assert!(prefetch.wait().is_none());
        assert!(matches!(find(&k, false, true, false), Found::Wait(p) if Arc::ptr_eq(&p, &loupe)));
        drop(Registration { key: k, pending: loupe.clone(), interactive: true, ended: false });
        assert!(loupe.wait().is_none(), "its waiters decode on their own");
    }

    #[test]
    fn the_store_lets_background_work_go_before_interactive_work_and_old_before_new() {
        let dir = crate::tests_xmp::temp_dir("shared-trim");
        let (_, bytes) = raw_file(&dir, "d.dng", 3);
        let Ok(Prepared::Raw(raw)) = prepare(std::borrow::Cow::Owned(bytes), 128, false, RawDecode { dcp: None, outliers: false, ..RawDecode::default() }, None) else {
            panic!("a raw")
        };
        let raw = Arc::new(*raw);
        let now = Instant::now();
        let ready = |name: &str, ago: u64, interactive: bool| {
            (key(name), Entry::Ready { raw: raw.clone(), used: now - Duration::from_secs(ago), interactive })
        };
        let names = |s: &Vec<(Key, Entry)>| s.iter().map(|(k, _)| k.path.trim_start_matches("/nowhere/").to_string()).collect::<Vec<_>>();
        let mut s = vec![ready("loupe-old", 20, true), ready("prefetch-old", 10, false), ready("prefetch-new", 1, false), ready("stale", 31, true)];
        trim(&mut s, now, raw.bytes() * 3);
        assert_eq!(names(&s), ["loupe-old", "prefetch-old", "prefetch-new"], "only what was used longer ago than it is kept");
        trim(&mut s, now, raw.bytes() * 2);
        assert_eq!(names(&s), ["loupe-old", "prefetch-new"], "then the older prefetch");
        trim(&mut s, now, raw.bytes());
        assert_eq!(names(&s), ["loupe-old"], "then the other prefetch, though newer than the loupe's");
        trim(&mut s, now, raw.bytes() - 1);
        assert!(s.is_empty());
    }

    #[test]
    fn what_is_not_a_raw_or_cannot_be_read_is_not_kept_and_nobody_waits_for_it() {
        let dir = crate::tests_xmp::temp_dir("shared-other");
        let with = RawDecode { dcp: None, outliers: true, ..RawDecode::default() };
        let broken = dir.join("broken.dng");
        std::fs::write(&broken, b"II*\0 not a raw at all").unwrap();
        let broken = broken.to_string_lossy().into_owned();
        for _ in 0..2 {
            assert!(loader()(&broken, 128, with).is_err());
        }
        assert!(loader()(&dir.join("missing.dng").to_string_lossy(), 128, with).is_err());
        assert_eq!(preparations(&broken), 0);
        assert!(!store().iter().any(|(k, _)| k.path == broken), "nothing kept or pending for it");
    }
}
