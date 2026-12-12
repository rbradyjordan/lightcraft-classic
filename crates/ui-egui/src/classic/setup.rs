//! LightCraft Classic: the first-run setup. It fills the window over the shell with a slow colour field (the launch
//! window's blues and magentas) and walks four pages whose lines fade in one after another: a welcome, the pieces
//! that are fetched only when asked for (the lens database, the SAM 3 model), what to bring over from Lightroom
//! Classic, and a way in. Nothing is downloaded without its button. Help ▸ Setup Assistant… shows it again.

use egui::{Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_engine::lensfun_download;
use serde_json::json;

use crate::LightcraftApp;
use crate::theme::Tokens;

/// The pages, in order.
pub const PAGES: usize = 4;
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
}

impl Setup {
    pub fn at(page: usize) -> Self {
        Setup { page: page.min(PAGES - 1), ..Default::default() }
    }

    /// `page` with its lines already in (a picture of it).
    pub fn still(page: usize) -> Self {
        Setup { since: Some(-1.0e6), ..Self::at(page) }
    }
}

/// What a click on a page asks for (run once the page is drawn).
enum Act {
    Go(usize),
    Close,
    Lens,
    Sam,
    SamCancel,
    Licence,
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
                l.y = (r.center().y - 230.0).max(r.top() + 70.0);
                l.text("STEP 1 OF 2", t.semibold(11.0), 0.70, 12.0);
                l.text("Optional pieces", t.font(32.0), 1.0, 10.0);
                l.text("Everything works without these. Each is fetched only when you press its button, and Settings has them later.", t.font(14.0), 0.80, 24.0);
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
                // SAM 3
                use lightcraft_engine::segment::{LICENSE_NAME, MODEL_BYTES};
                let seg = &app.session.segmenter;
                let d = seg.download_status();
                let can = lightcraft_engine::segment::Segmenter::AVAILABLE && seg.dir.is_some() && !seg.mirrors().is_empty();
                let (state, button, progress) = if seg.installed() {
                    (Some("Installed  ✓"), None, None)
                } else if d.running {
                    (None, Some("Cancel"), Some(if d.total > 0 { d.done as f32 / d.total as f32 } else { 0.0 }))
                } else if !can {
                    (Some("Not in this build"), None, None)
                } else if d.cancelled || d.done > 0 {
                    (None, Some("Resume"), None)
                } else {
                    (None, Some("Download"), None)
                };
                let about = format!(
                    "Select Subject, Sky, Object and Describe masks use SAM 3, Meta's segmentation model. A one-time download of about {}. It comes under Meta's terms ({LICENSE_NAME}); downloading it means accepting them.",
                    megabytes(MODEL_BYTES)
                );
                let running = d.running;
                if l.card("sam", "AI masks", &about, state, button, progress) {
                    act = Some(if running { Act::SamCancel } else { Act::Sam });
                }
                if let Some(e) = st.error.as_deref().or(d.error.as_deref()).filter(|_| !running) {
                    l.text(e, t.font(12.0), 0.85, 6.0);
                }
                l.space(10.0);
                match l.pills(&[("licence", "Read the SAM License", false), ("back", "Back", false), ("next", "Continue", true)]) {
                    Some(0) => act = Some(Act::Licence),
                    Some(1) => act = Some(Act::Go(0)),
                    Some(2) => act = Some(Act::Go(2)),
                    _ => {}
                }
                l.space(14.0);
                l.text("Downloads carry on in the background while you continue.", t.font(12.0), 0.60, 0.0);
            }
            2 => {
                l.y = (r.center().y - 230.0).max(r.top() + 70.0);
                l.text("STEP 2 OF 2", t.semibold(11.0), 0.70, 12.0);
                l.text("Bring your work", t.font(32.0), 1.0, 10.0);
                l.text("Coming from Lightroom Classic? Your catalog is only read, never changed.", t.font(14.0), 0.80, 24.0);
                if l.card("catalog", "Lightroom catalog", "Photos, folders, collections, ratings, keywords and Develop settings from a .lrcat.", None, Some("Import…"), None) {
                    act = Some(Act::Run("file.importLightroom"));
                }
                if l.card("presets", "Presets and profiles", "Your .xmp and .lrtemplate presets, and camera or creative profiles (.dcp, .xmp, .cube).", None, Some("Import…"), None) {
                    act = Some(Act::Run("file.importPresets"));
                }
                if l.card("photos", "Photos", "Add a folder or a card of raw files, JPEGs or TIFFs where they are, or copy them in.", None, Some("Import…"), None) {
                    act = Some(Act::Run("file.addPhotos"));
                }
                l.space(10.0);
                match l.pills(&[("back", "Back", false), ("next", "Continue", true)]) {
                    Some(0) => act = Some(Act::Go(1)),
                    Some(1) => act = Some(Act::Go(3)),
                    _ => {}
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
        for i in 0..PAGES {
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
        Some(Act::Sam) => st.error = app.run("segment.model.download", json!({"acknowledged": true})).err(),
        Some(Act::SamCancel) => {
            app.session.segmenter.cancel_download();
        }
        Some(Act::Licence) => {
            let _ = crate::links::open(app, lightcraft_engine::segment::LICENSE_URL);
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
