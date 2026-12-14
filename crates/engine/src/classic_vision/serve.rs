//! A warm `lcc-vision`: the helper started with `serve` takes one request after another on its stdin, so Vision's
//! models are loaded once instead of for every selection (a second Select People takes a quarter of the first's time
//! in the helper). The helpers waiting for work are kept for [`IDLE`] after their last request, at most [`KEPT`] of
//! them; one that fails, stalls or dies is ended, and the next request starts another. A helper that doesn't answer
//! `serve` (an older build, a stand-in) is run once per request as before ([`super::run_helper_with`]).

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long a helper with nothing to do is kept (its models hold a few hundred MB).
pub(crate) const IDLE: Duration = Duration::from_secs(90);
/// Helpers kept waiting for work at most (requests at once each have one of their own).
const KEPT: usize = 2;
/// How long a started helper has to say it serves.
const HELLO_WAIT: Duration = Duration::from_secs(10);
/// What a helper that serves says first.
const HELLO: &str = "lcc-vision serve 1";
/// How much of what the helper wrote on stderr is kept for an error message.
const SAID: usize = 4096;

/// One `lcc-vision serve`.
struct Server {
    helper: PathBuf,
    child: Child,
    stdin: ChildStdin,
    /// Its answers, a line each.
    lines: Receiver<String>,
    /// The last of what it wrote on stderr, and the thread reading it.
    said: Arc<Mutex<String>>,
    reading: Option<std::thread::JoinHandle<()>>,
    /// Requests sent that are still to be answered (a warm-up, [`warm`]), each with the picture file it read.
    pending: Vec<PathBuf>,
    /// Whether it was asked to load all of Vision's models ([`warm`]).
    warmed: bool,
    idle_since: Instant,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for f in self.pending.drain(..) {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// The helpers waiting for work, and whether a thread ends those kept too long.
struct Kept {
    servers: Vec<Server>,
    reaping: bool,
}

static KEPT_SERVERS: Mutex<Kept> = Mutex::new(Kept { servers: Vec::new(), reaping: false });
/// Helpers that don't serve: each request runs them once.
static ONE_SHOT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Starts `helper` serving: `Ok(None)` when it doesn't serve (it has been ended).
fn start(helper: &Path) -> Result<Option<Server>, String> {
    let mut child = Command::new(helper)
        .arg("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't run lcc-vision: {e}"))?;
    let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("couldn't run lcc-vision: no pipes".into());
    };
    let (tx, lines) = std::sync::mpsc::channel();
    let read = std::thread::Builder::new().name("lcc-vision-out".into()).spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let said = Arc::new(Mutex::new(String::new()));
    let keep = said.clone();
    let err = std::thread::Builder::new().name("lcc-vision-err".into()).spawn(move || {
        let mut stderr = stderr;
        let mut buf = [0u8; 1024];
        while let Ok(n) = stderr.read(&mut buf) {
            if n == 0 {
                break;
            }
            let mut s = keep.lock().unwrap_or_else(PoisonError::into_inner);
            s.push_str(&String::from_utf8_lossy(&buf[..n]));
            if s.len() > SAID {
                let cut = s.len() - SAID;
                let cut = (cut..s.len()).find(|i| s.is_char_boundary(*i)).unwrap_or(s.len());
                s.drain(..cut);
            }
        }
    });
    let (Ok(_), Ok(reading)) = (read, err) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("couldn't run lcc-vision: no thread to read it".into());
    };
    let mut server = Server { helper: helper.to_path_buf(), child, stdin, lines, said, reading: Some(reading), pending: Vec::new(), warmed: false, idle_since: Instant::now() };
    match server.lines.recv_timeout(HELLO_WAIT) {
        Ok(line) if line == HELLO => Ok(Some(server)),
        // a busy machine: this request runs the helper once; serving is tried again next time
        Err(RecvTimeoutError::Timeout) => Ok(None),
        // an older helper ("unknown mode") or a stand-in that isn't one
        _ => {
            let _ = server.child.kill();
            ONE_SHOT.lock().unwrap_or_else(PoisonError::into_inner).push(helper.to_path_buf());
            Ok(None)
        }
    }
}

/// A kept helper for `helper` (the one used last), still running.
fn take(helper: &Path) -> Option<Server> {
    let mut kept = KEPT_SERVERS.lock().unwrap_or_else(PoisonError::into_inner);
    while let Some(i) = kept.servers.iter().rposition(|s| s.helper == helper) {
        let mut s = kept.servers.remove(i);
        if matches!(s.child.try_wait(), Ok(None)) {
            return Some(s);
        }
    }
    None
}

/// Keeps `server` for the next request; a thread ends it once it has waited [`IDLE`].
fn keep(mut server: Server) {
    server.idle_since = Instant::now();
    let mut ended = Vec::new();
    let mut kept = KEPT_SERVERS.lock().unwrap_or_else(PoisonError::into_inner);
    kept.servers.push(server);
    while kept.servers.len() > KEPT {
        ended.push(kept.servers.remove(0));
    }
    if !kept.reaping {
        kept.reaping = std::thread::Builder::new().name("lcc-vision-idle".into()).spawn(reap).is_ok();
    }
    drop(kept);
    drop(ended);
}

/// Ends the helpers kept longer than [`IDLE`], until none is kept.
fn reap() {
    loop {
        std::thread::sleep(IDLE / 6);
        let mut kept = KEPT_SERVERS.lock().unwrap_or_else(PoisonError::into_inner);
        let (stale, fresh): (Vec<Server>, Vec<Server>) = std::mem::take(&mut kept.servers).into_iter().partition(|s| s.idle_since.elapsed() >= IDLE);
        kept.servers = fresh;
        let done = kept.servers.is_empty();
        if done {
            kept.reaping = false;
        }
        drop(kept);
        drop(stale);
        if done {
            return;
        }
    }
}

/// How many helpers for `helper` are kept waiting for work.
#[cfg(test)]
pub(crate) fn kept(helper: &Path) -> usize {
    KEPT_SERVERS.lock().unwrap_or_else(PoisonError::into_inner).servers.iter().filter(|s| s.helper == helper).count()
}

/// One request (`args`: the helper's six arguments, the depth model's path or none) to a warm `helper`: `Some(Ok(0))`
/// when it wrote its answer, `Some(Ok(2))` when it found nothing, `Some(Err(…))` when it failed or took longer than
/// `timeout`; `None` when the helper doesn't serve, for the caller to run it once instead.
pub(crate) fn request(helper: &Path, args: [&str; 6], depth: Option<&Path>, timeout: Duration) -> Option<Result<i32, String>> {
    if ONE_SHOT.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|p| p == helper) {
        return None;
    }
    let depth = depth.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    // (the request is one line of tab-separated fields)
    if args.iter().chain([&depth.as_str()]).any(|a| a.contains(['\t', '\n', '\r'])) {
        return None;
    }
    let line = format!("{}\t{depth}\n", args.join("\t"));
    // a kept helper may have been ended meanwhile (its pipe is broken): a new one is started then
    let mut server = None;
    for _ in 0..2 {
        let mut s = match take(helper) {
            Some(s) => s,
            None => match start(helper) {
                Ok(Some(s)) => s,
                Ok(None) => return None,
                Err(e) => return Some(Err(e)),
            },
        };
        if s.stdin.write_all(line.as_bytes()).and_then(|()| s.stdin.flush()).is_ok() {
            server = Some(s);
            break;
        }
    }
    let mut s = server?;
    // what it was asked before (a warm-up) is answered first
    while !s.pending.is_empty() {
        if let Err(e) = reply(&mut s, timeout) {
            return Some(Err(e));
        }
        let _ = std::fs::remove_file(s.pending.remove(0));
    }
    let answer = reply(&mut s, timeout);
    if answer.is_ok() {
        keep(s);
    }
    Some(answer)
}

/// The helper's next answer: 0 (written) or 2 (nothing found), else why it failed (it has ended, or is to be ended).
fn reply(s: &mut Server, timeout: Duration) -> Result<i32, String> {
    match s.lines.recv_timeout(timeout) {
        Ok(answer) => {
            let (code, message) = answer.split_once('\t').unwrap_or((answer.as_str(), ""));
            match code.trim().parse::<i32>() {
                Ok(code @ (0 | 2)) => Ok(code),
                // a failure ends the helper (it says why)
                code => {
                    let said = if message.trim().is_empty() { s.said.lock().unwrap_or_else(PoisonError::into_inner).trim().to_string() } else { message.trim().to_string() };
                    Err(if said.is_empty() { format!("lcc-vision stopped ({})", code.map_or_else(|_| answer.clone(), |c| format!("exit {c}"))) } else { said })
                }
            }
        }
        Err(RecvTimeoutError::Timeout) => Err("Select Subject took too long and was stopped".to_string()),
        // it ended without answering (a crash)
        Err(RecvTimeoutError::Disconnected) => {
            let status = s.child.wait().ok().and_then(|st| st.code());
            // (all it said: the pipe is closed now)
            if let Some(r) = s.reading.take() {
                let _ = r.join();
            }
            let said = s.said.lock().unwrap_or_else(PoisonError::into_inner).trim().to_string();
            Err(if said.is_empty() { format!("lcc-vision stopped ({})", status.map_or("by a signal".to_string(), |c| format!("exit {c}"))) } else { said })
        }
    }
}

/// Whether a helper for `helper` with Vision's models loaded ([`warm`]) is kept already, or `helper` doesn't serve:
/// nothing for [`warm`] to do.
pub(crate) fn warm_or_one_shot(helper: &Path) -> bool {
    KEPT_SERVERS.lock().unwrap_or_else(PoisonError::into_inner).servers.iter().any(|s| s.helper == helper && s.warmed)
        || ONE_SHOT.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|p| p == helper)
}

/// Has a helper for `helper` (the one kept, else one started now) load all of Vision's models now, on `picture` (a small
/// `side`-square picture file, which this takes over), unless one has them already: the next request finds them
/// loaded (or waits for them in that helper). Blocks while a helper starts: call it off the UI thread.
pub(crate) fn warm(helper: &Path, picture: PathBuf, side: usize) {
    let path = picture.to_str().filter(|p| !p.contains(['\t', '\n', '\r'])).map(str::to_string);
    let Some(path) = path.filter(|_| !warm_or_one_shot(helper)) else {
        let _ = std::fs::remove_file(&picture);
        return;
    };
    let mut s = match take(helper) {
        Some(s) => s,
        None => match start(helper) {
            Ok(Some(s)) => s,
            _ => {
                let _ = std::fs::remove_file(&picture);
                return;
            }
        },
    };
    // (it writes nothing: the out file is never made)
    s.pending.push(picture);
    s.warmed = true;
    if s.stdin.write_all(format!("warm\t{path}\t{side}\t{side}\t{path}.gray\t{side}\t\n").as_bytes()).and_then(|()| s.stdin.flush()).is_ok() {
        keep(s);
    }
}
