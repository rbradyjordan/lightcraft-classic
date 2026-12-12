//! LightCraft Classic: the launch window (macOS). `lcc-splash` (packaging/macos/splash), next to the executable in
//! the app bundle, shows it while the window and the library come up; without the helper nothing is shown.

use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// How long the launch window stays at least, so a fast start doesn't flash it.
const SHOWN_AT_LEAST: Duration = Duration::from_millis(1400);

pub struct Splash {
    child: Child,
    since: Instant,
}

impl Splash {
    /// Show the launch window (`None` off macOS, in a build without the helper, or with `LIGHTCRAFT_NO_SPLASH`).
    pub fn show() -> Option<Splash> {
        if !cfg!(target_os = "macos") || std::env::var_os("LIGHTCRAFT_NO_SPLASH").is_some() {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        let helper = dir.join("lcc-splash");
        let resources = dir.parent()?.join("Resources");
        // a folder of photographs: the helper shows one at random
        let (photo, icon) = (resources.join("splash"), resources.join("LightCraft.icns"));
        if !helper.is_file() || !photo.is_dir() {
            return None;
        }
        let version = env!("CARGO_PKG_VERSION");
        let child = Command::new(helper)
            .arg(photo)
            .arg(icon)
            .arg(version)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut splash = Splash { child, since: Instant::now() };
        splash.status("Reading preferences…");
        Some(splash)
    }

    /// Replace the status line.
    pub fn status(&mut self, text: &str) {
        if let Some(stdin) = self.child.stdin.as_mut() {
            let _ = writeln!(stdin, "{text}");
            let _ = stdin.flush();
        }
    }

    /// Close the window once it has been up for [`SHOWN_AT_LEAST`] and the app's own window had `settle` to draw.
    pub fn finish(mut self, settle: Duration) {
        std::thread::spawn(move || {
            std::thread::sleep(SHOWN_AT_LEAST.saturating_sub(self.since.elapsed()).max(settle));
            // closing the pipe is the signal: the helper fades out and exits
            drop(self.child.stdin.take());
            let _ = self.child.wait();
        });
    }
}
