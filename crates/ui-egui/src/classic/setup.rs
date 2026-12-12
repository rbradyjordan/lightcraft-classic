//! LightCraft Classic: the first-run setup. It fills the window over the shell with a slow colour field (the launch
//! window's blues and magentas) and walks four pages whose lines fade in one after another: a welcome, the
//! intelligent features (the models behind the AI masks and Lens Blur, fetched only when asked for, with what they
//! take on disk and why), an import assistant that finds what Lightroom Classic and Camera Raw left on this
//! computer (catalogs, presets, profiles, curves) and offers the lens database, and a way in. Nothing is downloaded
//! or imported without its button. Help ▸ Setup Assistant… shows it again.

use egui::{Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_engine::lensfun_download;
use serde_json::json;

use crate::LightcraftApp;
use crate::theme::Tokens;

/// The pages, in order.
pub const PAGES: usize = 4;
/// The Connector Home: a page of its own, outside the walk (Help ▸ Connector Home…).
pub const HOME: usize = 4;
/// Seconds a page takes to fade away before the next one starts.
const LEAVE: f64 = 0.28;

/// Where the walk is.
#[derive(Clone, Debug, Default)]
pub struct Setup {
    pub page: usize,
    /// When this page began (`None`: on the first frame it is drawn).
    since: Option<f64>,
    /// The page being faded to, and when that began.
    leaving: Option<(usize, f64)>,
    /// Why a download couldn't start.
    error: Option<String>,
    /// What the import assistant found on this computer (looked for once, off the UI thread).
    found: Option<std::sync::Arc<std::sync::Mutex<Option<Found>>>>,
    /// What the last import said.
    said: Option<String>,
    /// The app's and the models' bytes on disk, and when they were measured.
    sizes: Option<(u64, u64, f64)>,
}

impl Setup {
    pub fn at(page: usize) -> Self {
        Setup { page: page.min(HOME), ..Default::default() }
    }

    /// `page` with its lines already in (a picture of it).
    pub fn still(page: usize) -> Self {
        Setup { since: Some(-1.0e6), ..Self::at(page) }
    }
}

use lightcraft_engine::classic_import::{Found, look};

/// What a click on a page asks for (run once the page is drawn).
enum Act {
    Go(usize),
    Close,
    Lens,
    Pack(&'static str),
    PackCancel(&'static str),
    AllPacks,
    Catalog(std::path::PathBuf),
    Presets,
    Connector(bool),
    Connect(lightcraft_engine::classic_connect::Client),
    CopySetup,
    Run(&'static str),
}

fn white(a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, (a.clamp(0.0, 1.0) * 255.0) as u8)
}

fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// The colour field: a dark blue ground with five soft lights drifting over it.
pub(super) fn field(p: &egui::Painter, r: Rect, time: f64) {
    let t = time as f32;
    let lights: [([f32; 3], f32, f32, f32, f32); 5] = [
        ([0.10, 0.22, 0.95], 0.18, 0.30, 0.55, 0.11),
        ([0.86, 0.10, 0.62], 0.80, 0.24, 0.50, 0.07),
        ([0.42, 0.16, 0.92], 0.55, 0.78, 0.60, 0.09),
        ([1.00, 0.42, 0.30], 0.92, 0.88, 0.38, 0.05),
        ([0.05, 0.62, 0.90], 0.08, 0.92, 0.42, 0.06),
    ];
    let (nx, ny) = (36usize, 24usize);
    let mut mesh = egui::Mesh::default();
    let aspect = r.width() / r.height().max(1.0);
    for j in 0..=ny {
        for i in 0..=nx {
            let (u, v) = (i as f32 / nx as f32, j as f32 / ny as f32);
            let mut c = [0.035, 0.035, 0.11];
            for (k, (rgb, x, y, size, speed)) in lights.iter().enumerate() {
                let ph = k as f32 * 1.7;
                let cx = x + 0.10 * (t * speed + ph).sin();
                let cy = y + 0.10 * (t * speed * 0.8 + ph * 1.3).cos();
                let d2 = ((u - cx) * aspect).powi(2) + (v - cy).powi(2);
                let w = (-d2 / (size * size)).exp() * 0.50;
                for n in 0..3 {
                    c[n] += rgb[n] * w;
                }
            }
            // the edges fall away, so the lines in the middle carry
            let edge = 0.92 - 0.42 * ((u - 0.5).powi(2) + (v - 0.5).powi(2)) * 2.0;
            let to8 = |x: f32| ((x * edge).clamp(0.0, 1.0).powf(0.9) * 255.0) as u8;
            mesh.colored_vertex(pos2(r.left() + u * r.width(), r.top() + v * r.height()), Color32::from_rgb(to8(c[0]), to8(c[1]), to8(c[2])));
        }
    }
    let row = (nx + 1) as u32;
    for j in 0..ny as u32 {
        for i in 0..nx as u32 {
            let a = j * row + i;
            mesh.add_triangle(a, a + 1, a + row);
            mesh.add_triangle(a + 1, a + row + 1, a + row);
        }
    }
    p.add(egui::Shape::mesh(mesh));
}

/// One page's lines, laid out down the middle: each call takes the next slot of the fade.
struct Lines<'a> {
    ui: &'a mut egui::Ui,
    t: &'a Tokens,
    /// Seconds since the page began, and how far it has faded away (0 none … 1 gone).
    age: f32,
    gone: f32,
    slot: usize,
    x: f32,
    y: f32,
    w: f32,
    live: bool,
}

impl Lines<'_> {
    /// The next slot's opacity and how far it still has to rise.
    fn next(&mut self) -> (f32, f32) {
        let a = ease((self.age - 0.16 * self.slot as f32 - 0.10) / 0.70);
        self.slot += 1;
        (a * (1.0 - self.gone), (1.0 - a) * 10.0 - self.gone * 6.0)
    }

    fn text(&mut self, s: &str, font: egui::FontId, strength: f32, after: f32) {
        let (a, rise) = self.next();
        let mut job = egui::text::LayoutJob::simple(s.to_string(), font, white(a * strength), self.w);
        job.halign = egui::Align::Center;
        let g = self.ui.painter().layout_job(job);
        self.ui.painter().galley(pos2(self.x + self.w / 2.0, self.y + rise), g.clone(), Color32::WHITE);
        self.y += g.size().y + after;
    }

    fn space(&mut self, h: f32) {
        self.y += h;
    }

    /// A pill button centred at `cx`; `solid`: the white one a page leads with. Returns its width.
    fn pill(&mut self, id: &str, label: &str, left: f32, y: f32, solid: bool, a: f32, clicked: &mut bool) -> f32 {
        let font = self.t.semibold(13.0);
        let g = self.ui.painter().layout_no_wrap(label.to_string(), font, Color32::WHITE);
        let r = Rect::from_min_size(pos2(left, y), vec2(g.size().x + 34.0, 32.0));
        let resp = self.ui.interact(r, egui::Id::unique("classic-setup").with(id), if self.live { Sense::click() } else { Sense::hover() });
        crate::widgets::register(self.ui, &format!("button:setup.{id}"), r);
        let hot = resp.hovered() && self.live;
        let round = CornerRadius::same(16);
        let (fill, ink) = if solid {
            (white(a * if hot { 1.0 } else { 0.92 }), Color32::from_rgba_unmultiplied(16, 16, 40, (a * 255.0) as u8))
        } else {
            (white(a * if hot { 0.24 } else { 0.13 }), white(a))
        };
        self.ui.painter().rect(r, round, fill, Stroke::new(1.0, white(a * if solid { 0.0 } else { 0.38 })), StrokeKind::Inside);
        let g = self.ui.painter().layout_no_wrap(label.to_string(), self.t.semibold(13.0), ink);
        self.ui.painter().galley(pos2(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0), g, ink);
        if resp.clicked() {
            *clicked = true;
        }
        r.width()
    }

    /// A row of pills, centred, each `(id, label, solid)`: the index of the one clicked.
    fn pills(&mut self, items: &[(&str, &str, bool)]) -> Option<usize> {
        let (a, rise) = self.next();
        let font = self.t.semibold(13.0);
        let widths: Vec<f32> = items.iter().map(|(_, l, _)| self.ui.painter().layout_no_wrap(l.to_string(), font.clone(), Color32::WHITE).size().x + 34.0).collect();
        let total: f32 = widths.iter().sum::<f32>() + 10.0 * (items.len().saturating_sub(1)) as f32;
        let mut left = self.x + (self.w - total) / 2.0;
        let mut hit = None;
        for (i, (id, label, solid)) in items.iter().enumerate() {
            let mut c = false;
            left += self.pill(id, label, left, self.y + rise, *solid, a, &mut c) + 10.0;
            if c {
                hit = Some(i);
            }
        }
        self.y += 32.0;
        hit
    }

    /// A glass card across the column: a title, what it is, and on the right `state` (a line) or a button.
    /// Returns whether the button was clicked.
    fn card(&mut self, id: &str, title: &str, about: &str, state: Option<&str>, button: Option<&str>, progress: Option<f32>) -> bool {
        let (a, rise) = self.next();
        let about_w = self.w - 36.0 - 150.0;
        let about_g = self.ui.painter().layout(about.to_string(), self.t.font(12.5), white(a * 0.74), about_w);
        let h = 16.0 + 20.0 + about_g.size().y + 16.0 + if progress.is_some() { 12.0 } else { 0.0 };
        let r = Rect::from_min_size(pos2(self.x, self.y + rise), vec2(self.w, h));
        let p = self.ui.painter().clone();
        p.rect(r, CornerRadius::same(12), white(a * 0.10), Stroke::new(1.0, white(a * 0.22)), StrokeKind::Inside);
        p.text(pos2(r.left() + 18.0, r.top() + 15.0), egui::Align2::LEFT_TOP, title, self.t.semibold(14.0), white(a));
        p.galley(pos2(r.left() + 18.0, r.top() + 37.0), about_g, Color32::WHITE);
        if let Some(f) = progress {
            let bar = Rect::from_min_size(pos2(r.left() + 18.0, r.bottom() - 16.0), vec2(self.w - 36.0, 4.0));
            p.rect_filled(bar, CornerRadius::same(2), white(a * 0.18));
            p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * f.clamp(0.0, 1.0), 4.0)), CornerRadius::same(2), white(a * 0.95));
        }
        let mut clicked = false;
        if let Some(label) = button {
            let g = p.layout_no_wrap(label.to_string(), self.t.semibold(13.0), Color32::WHITE);
            self.pill(id, label, r.right() - 18.0 - (g.size().x + 34.0), r.top() + 14.0, false, a, &mut clicked);
        } else if let Some(s) = state {
            p.text(pos2(r.right() - 18.0, r.top() + 22.0), egui::Align2::RIGHT_CENTER, s, self.t.font(12.5), white(a * 0.85));
        }
        self.y += h + 10.0;
        clicked
    }
}

fn megabytes(b: u64) -> String {
    if b >= 1_000_000_000 { format!("{:.1} GB", b as f64 / 1e9) } else { format!("{} MB", (b + 500_000) / 1_000_000) }
}

/// Draw the setup over the window when it is open.
pub fn show(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(mut st) = app.ui.classic_setup.take() else {
        return;
    };
    let t = Tokens::get(ctx);
    let screen = ctx.content_rect();
    let now = ctx.input(|i| i.time);
    let since = *st.since.get_or_insert(now);
    let mut gone = 0.0;
    if let Some((to, at)) = st.leaving {
        gone = ((now - at) / LEAVE) as f32;
        if gone >= 1.0 {
            st = Setup { page: to, since: Some(now), ..Default::default() };
            gone = 0.0;
        }
    }
    let age = (now - st.since.unwrap_or(since)) as f32;
    // a dialog a page opened (a file chooser's answer, the import window) is used above this; the page waits
    let live = st.leaving.is_none() && app.ui.dialog.is_none();
    if !app.session.segmenter.installed() && lightcraft_engine::classic_models::pack("objects").is_some_and(|p| p.installed()) {
        app.session.segmenter.dir = lightcraft_engine::config::default_sam3_dir();
    }
    let mut act = None;
    egui::Area::new(egui::Id::unique("classic-setup")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
        let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
        field(ui.painter(), r, now);
        // the whole thing arrives out of black the first time
        let w = 560.0_f32.min(r.width() - 80.0);
        let mut l = Lines { ui, t: &t, age, gone: ease(gone), slot: 0, x: r.center().x - w / 2.0, y: 0.0, w, live };
        match st.page {
            0 => {
                l.y = r.center().y - 120.0;
                l.text("WELCOME TO", t.semibold(11.0), 0.70, 14.0);
                l.text("LightCraft Classic", t.font(46.0), 1.0, 14.0);
                l.text("A darkroom for your photographs, laid out the way you already know.\nA minute of setup and it's yours.", t.font(15.0), 0.80, 34.0);
                if l.pills(&[("begin", "Get Started", true)]).is_some() {
                    act = Some(Act::Go(1));
                }
            }
            1 => {
                use lightcraft_engine::classic_models::{self as models, PACKS, State};
                l.y = (r.center().y - 318.0).max(r.top() + 46.0);
                l.text("STEP 1 OF 2", t.semibold(11.0), 0.70, 10.0);
                l.text("Intelligent features", t.font(30.0), 1.0, 8.0);
                l.text(
                    "The models behind one-click masks and Lens Blur live on this Mac and run on this Mac. No photo, mask or edit is ever uploaded, and they work with no internet. Select Subject, People and Background already use what macOS has; these three add the rest.",
                    t.font(13.0),
                    0.80,
                    16.0,
                );
                let mut missing = 0u64;
                let mut any_running = false;
                for pack in &PACKS {
                    let st = models::state(pack.id);
                    let installed = pack.installed() || (pack.id == "objects" && app.session.segmenter.installed());
                    let running = matches!(st, State::Running { .. });
                    any_running |= running;
                    if !installed {
                        missing += pack.bytes();
                    }
                    let (state, button, progress) = match &st {
                        State::Running { done, total } => (None, Some("Cancel"), Some(if *total > 0 { *done as f32 / *total as f32 } else { 0.0 })),
                        _ if installed => (Some("Installed  ✓"), None, None),
                        State::Failed(_) => (None, Some("Try Again"), None),
                        State::Idle => (None, Some("Download"), None),
                    };
                    let about = format!("{} {}, {}.", pack.gives, megabytes(pack.bytes()), pack.terms);
                    if l.card(pack.id, pack.title, &about, state, button, progress) {
                        act = Some(if running { Act::PackCancel(pack.id) } else { Act::Pack(pack.id) });
                    }
                    if let State::Failed(e) = &st {
                        l.text(e, t.font(11.5), 0.85, 6.0);
                    }
                }
                if let Some(e) = st.error.as_deref() {
                    l.text(e, t.font(12.0), 0.85, 6.0);
                }
                // what it costs on disk, and why it may be worth it
                let (app_b, models_b) = match st.sizes {
                    Some((a, m, at)) if now - at < 2.0 => (a, m),
                    _ => {
                        let a = st.sizes.map_or_else(models::app_bytes, |s| s.0);
                        let m = lightcraft_engine::config::config_dir().map_or(0, |d| models::folder_bytes(&d.join("models")));
                        st.sizes = Some((a, m, now));
                        (a, m)
                    }
                };
                let all: u64 = PACKS.iter().map(|p| p.bytes()).sum();
                l.space(2.0);
                l.text(
                    &format!(
                        "On disk now: the app {}, models {}. All three models come to {}, about what {} raw photos take.",
                        megabytes(app_b),
                        megabytes(models_b),
                        megabytes(all),
                        (all / 30_000_000).max(1)
                    ),
                    t.semibold(12.5),
                    0.92,
                    6.0,
                );
                l.text(
                    "Why it may be worth it: a sky, a person or a building is selected in one click instead of minutes of brushing, Lens Blur falls off with real distance like a fast lens, and there is no subscription, no upload and no waiting on a server.",
                    t.font(12.5),
                    0.74,
                    14.0,
                );
                let mut pills: Vec<(&str, &str, bool)> = vec![("back", "Back", false)];
                let get_all = format!("Download All  ·  {}", megabytes(missing));
                if missing > 0 && !any_running {
                    pills.push(("all", &get_all, false));
                }
                pills.push(("next", "Continue", true));
                match l.pills(&pills).map(|i| pills[i].0) {
                    Some("back") => act = Some(Act::Go(0)),
                    Some("all") => act = Some(Act::AllPacks),
                    Some("next") => act = Some(Act::Go(2)),
                    _ => {}
                }
                l.space(10.0);
                l.text("Downloads carry on in the background while you continue, and Settings has them later.", t.font(12.0), 0.60, 0.0);
            }
            2 => {
                l.y = (r.center().y - 370.0).max(r.top() + 30.0);
                l.text("STEP 2 OF 2", t.semibold(11.0), 0.70, 10.0);
                l.text("Bring your work", t.font(30.0), 1.0, 8.0);
                l.text("This Mac was searched for what Lightroom Classic and Camera Raw keep. Everything is only read: your catalogs and Adobe's folders are never changed.", t.font(13.0), 0.80, 16.0);
                let slot = st.found.get_or_insert_with(|| {
                    let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
                    let to = slot.clone();
                    let _ = std::thread::Builder::new().name("classic-setup-look".into()).spawn(move || {
                        let f = look();
                        *to.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(f);
                    });
                    slot
                });
                let found = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                match &found {
                    None => {
                        l.card("looking", "Looking…", "Searching Pictures, Documents, the Desktop and Adobe's folders.", Some(""), None, None);
                    }
                    Some(f) => {
                        // catalogs: the three most recently found, each opens the import window
                        if f.catalogs.is_empty() {
                            if l.card("catalog", "Lightroom catalog", "None was found in Pictures, Documents or on the Desktop. Choose one wherever it is.", None, Some("Choose…"), None) {
                                act = Some(Act::Run("file.importLightroom"));
                            }
                        }
                        for (i, c) in f.catalogs.iter().take(2).enumerate() {
                            let name = c.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                            let about = format!("{}\nPhotos, folders, collections, ratings, keywords and Develop settings.", c.parent().map(|p| p.display().to_string()).unwrap_or_default());
                            if l.card(&format!("catalog{i}"), &name, &about, None, Some("Import…"), None) {
                                act = Some(Act::Catalog(c.clone()));
                            }
                        }
                        let about = if f.preset_files == 0 {
                            "No Lightroom or Camera Raw presets were found. Choose .xmp, .lrtemplate, .dcp or .cube files or a folder of them.".to_string()
                        } else {
                            format!(
                                "{} preset and profile files in {} of Adobe's folders: your Develop presets, imported packs, and camera and creative profiles{}.",
                                f.preset_files,
                                f.preset_dirs.len(),
                                if f.lens_profiles > 0 { " (Adobe's own .lcp lens profiles aren't read; the lens database below covers lenses)" } else { "" }
                            )
                        };
                        let label = if f.preset_files == 0 { "Choose…" } else { "Import All" };
                        if l.card("presets", "Presets and profiles", &about, st.said.as_deref().filter(|_| f.preset_files > 0), st.said.is_none().then_some(label).or(Some(label).filter(|_| f.preset_files == 0)), None) {
                            act = Some(if f.preset_files == 0 { Act::Run("file.importPresets") } else { Act::Presets });
                        }
                    }
                }
                // the lens database
                let lens_dir = lensfun_download::default_dir();
                let lens_in = lens_dir.as_ref().is_some_and(|d| lensfun_download::installed(d));
                let (state, button, progress) = match app.session.lensfun.state() {
                    lensfun_download::State::Running { bytes, total } => (Some("Downloading…"), None, Some(if total > 0 { bytes as f32 / total as f32 } else { 0.0 })),
                    lensfun_download::State::Done { .. } => (Some("Installed  ✓"), None, None),
                    _ if lens_in => (Some("Installed  ✓"), None, None),
                    lensfun_download::State::Failed(_) => (None, Some("Try Again"), None),
                    _ if lens_dir.is_none() => (Some("Not available here"), None, None),
                    _ => (None, Some("Download"), None),
                };
                let about = format!("Corrects distortion, vignetting and fringing for the lens a photo was taken with. lensfun's open database, about {} MB.", lensfun_download::download_megabytes());
                if l.card("lens", "Lens profiles", &about, state, button, progress) {
                    act = Some(Act::Lens);
                }
                if l.card("photos", "Photos", "Add a folder or a card of raw files, JPEGs or TIFFs where they are, or copy them in.", None, Some("Import…"), None) {
                    act = Some(Act::Run("file.addPhotos"));
                }
                let on = lightcraft_engine::classic_agents::saved();
                let about = if on {
                    "Claude can see and edit this library through the LightCraft Classic connector, in this window while it is open. It learns your editing style from a summary kept on this Mac."
                } else {
                    "Let Claude (the LightCraft Classic connector) work in this window: make masks, edit, export, and learn your editing style from a summary kept on this Mac. Off until you turn it on."
                };
                let _ = on;
                if l.card("connector", "Claude connector", about, None, Some("Open…"), None) {
                    act = Some(Act::Go(HOME));
                }
                if let Some(e) = st.error.as_deref() {
                    l.text(e, t.font(12.0), 0.85, 6.0);
                }
                l.space(8.0);
                match l.pills(&[("back", "Back", false), ("next", "Continue", true)]) {
                    Some(0) => act = Some(Act::Go(1)),
                    Some(1) => act = Some(Act::Go(3)),
                    _ => {}
                }
            }
            HOME => {
                use lightcraft_engine::classic_connect::Client;
                l.y = (r.center().y - 350.0).max(r.top() + 34.0);
                l.text("CONNECTOR", t.semibold(11.0), 0.70, 10.0);
                l.text("Connector Home", t.font(30.0), 1.0, 8.0);
                l.text(
                    "Let an assistant work in LightCraft Classic with you: make masks, edit in your style, cull, import and export. The connector runs on this Mac; an assistant sees a photo only when it asks this app for one.",
                    t.font(13.0),
                    0.80,
                    16.0,
                );
                let on = lightcraft_engine::classic_agents::saved();
                let about = if on {
                    "On. A connected assistant works in this window while it is open, and on this library when it is closed."
                } else {
                    "Off. A connected assistant can't use this window. Connecting one below turns this on."
                };
                if l.card("switch", "Assistant access", about, None, Some(if on { "Turn Off" } else { "Turn On" }), None) {
                    act = Some(Act::Connector(!on));
                }
                for client in Client::ALL {
                    let id = if client == Client::ClaudeDesktop { "claude" } else { "claudeCode" };
                    let (state, button) = match (client.present(), client.connected()) {
                        (_, true) => (Some("Connected  ✓"), None),
                        (true, false) => (None, Some("Connect")),
                        (false, false) => (Some("Not installed"), None),
                    };
                    if l.card(id, client.title(), client.about(), state, button, None) {
                        act = Some(Act::Connect(client));
                    }
                }
                if l.card("other", "Another assistant", "Any app that speaks MCP (ChatGPT, Cursor, LM Studio, Gemini CLI and others): copy the setup and paste it into that app's MCP servers.", None, Some("Copy Setup"), None) {
                    act = Some(Act::CopySetup);
                }
                // what an assistant is told about the owner's editing
                let style = lightcraft_engine::classic_style::stored();
                let knows = match &style {
                    Some(v) if v["edited"].as_u64().unwrap_or(0) > 0 => {
                        let top: Vec<String> = v["controls"].as_array().into_iter().flatten().take(4).filter_map(|c| c["control"].as_str().map(|s| s.rsplit('.').next().unwrap_or(s).replace('_', " "))).collect();
                        format!(
                            "Your editing style, as of {}: {} edited photos; you most often move {}. It is a summary of numbers kept on this Mac, refreshed daily while access is on.",
                            v["date"].as_str().unwrap_or("today"),
                            v["edited"],
                            if top.is_empty() { "a few controls".to_string() } else { top.join(", ") }
                        )
                    }
                    _ => "Your editing style is summed up once access is on and you have edited a few photos: which controls you move and by how much, kept as numbers on this Mac.".to_string(),
                };
                l.space(2.0);
                l.text(&knows, t.font(12.5), 0.78, 8.0);
                if let Some(e) = st.error.as_deref() {
                    l.text(e, t.font(12.0), 0.90, 6.0);
                }
                l.space(6.0);
                if l.pills(&[("done", "Done", true)]) == Some(0) {
                    act = Some(Act::Close);
                }
            }
            _ => {
                l.y = r.center().y - 110.0;
                l.text("ALL SET", t.semibold(11.0), 0.70, 14.0);
                l.text("Your darkroom is ready", t.font(40.0), 1.0, 14.0);
                l.text("Library to sort, Develop to edit. G is the grid, D is Develop, and \\ shows the photo as it was.\nSetup Assistant in the Help menu plays this again.", t.font(15.0), 0.80, 34.0);
                match l.pills(&[("replay", "Play Again", false), ("start", "Open LightCraft Classic", true)]) {
                    Some(0) => act = Some(Act::Go(0)),
                    Some(1) => act = Some(Act::Close),
                    _ => {}
                }
            }
        }
        // where the walk is, and the way out
        let a = ease(age / 0.8);
        let dots_y = r.bottom() - 44.0;
        for i in 0..if st.page < PAGES { PAGES } else { 0 } {
            let c = pos2(r.center().x + (i as f32 - (PAGES as f32 - 1.0) / 2.0) * 14.0, dots_y);
            ui.painter().circle_filled(c, if i == st.page { 3.0 } else { 2.0 }, white(a * if i == st.page { 0.95 } else { 0.40 }));
        }
        if st.page < PAGES - 1 {
            let g = ui.painter().layout_no_wrap("Skip setup".into(), t.font(12.5), white(a * 0.70));
            let sr = Rect::from_min_size(pos2(r.right() - 34.0 - g.size().x, r.top() + 44.0), g.size()).expand(6.0);
            let resp = ui.interact(sr, egui::Id::unique("classic-setup").with("skip"), if live { Sense::click() } else { Sense::hover() });
            crate::widgets::register(ui, "button:setup.skip", sr);
            let g = ui.painter().layout_no_wrap("Skip setup".into(), t.font(12.5), white(a * if resp.hovered() { 1.0 } else { 0.70 }));
            ui.painter().galley(sr.min + vec2(6.0, 6.0), g, Color32::WHITE);
            if resp.clicked() {
                act = Some(Act::Close);
            }
        }
        // out of black on the way in, and back to the window on the way out
        if st.page == 0 && age < 0.9 {
            ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(((1.0 - ease(age / 0.9)) * 255.0) as u8));
        }
    });
    ctx.request_repaint();
    let mut keep = true;
    match act {
        Some(Act::Go(to)) => st.leaving = Some((to, now)),
        Some(Act::Close) => keep = false,
        Some(Act::Lens) => st.error = crate::lens_db::download_default(app).err(),
        Some(Act::Pack(id)) => st.error = lightcraft_engine::classic_models::start(id).err(),
        Some(Act::PackCancel(id)) => lightcraft_engine::classic_models::cancel(id),
        Some(Act::AllPacks) => {
            st.error = None;
            for pack in &lightcraft_engine::classic_models::PACKS {
                let have = pack.installed() || (pack.id == "objects" && app.session.segmenter.installed());
                if !have && let Err(e) = lightcraft_engine::classic_models::start(pack.id) {
                    st.error = Some(e);
                }
            }
        }
        Some(Act::Catalog(path)) => st.error = app.run("file.importLightroom", json!({"paths": [path.display().to_string()]})).err(),
        Some(Act::Presets) => match app.run("classic.lightroom.importPresets", json!({})) {
            Ok(v) => {
                let n = |k: &str| v[k].as_u64().unwrap_or(0);
                st.said = Some(match (n("profiles"), n("failedCount")) {
                    (0, 0) => format!("{} imported  ✓", n("presets")),
                    (p, 0) => format!("{} presets, {p} profiles  ✓", n("presets")),
                    (_, f) => format!("{} imported, {f} not read", n("presets")),
                });
            }
            Err(e) => st.error = Some(e),
        },
        Some(Act::Connector(on)) => st.error = lightcraft_engine::classic_agents::set(on).err(),
        Some(Act::Connect(client)) => {
            st.error = client.connect().err();
            // connecting an assistant is asking for it to work: the window lets it in too
            if st.error.is_none() && !lightcraft_engine::classic_agents::saved() {
                st.error = lightcraft_engine::classic_agents::set(true).err();
            }
        }
        Some(Act::CopySetup) => {
            ctx.copy_text(lightcraft_engine::classic_connect::snippet());
            app.toast(ctx, "Connector setup copied");
        }
        Some(Act::Run(id)) => {
            // the chooser or import window it opens is used over this page
            st.error = app.run(id, json!({})).err();
        }
        None => {}
    }
    if keep {
        app.ui.classic_setup = Some(st);
    }
}
