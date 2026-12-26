//! LightCraft Classic: the first-run Setup Assistant. It fills the window over the shell with a slow colour field (the
//! launch window's blues and magentas) and walks nine pages whose lines fade in one after another, each under a glyph
//! drawn in code ([`super::setup_icons`]):
//!
//! 0. Welcome.
//! 1. B.Y.O.M., Bring Your Own Model: everything runs on this Mac, you pick which models come down (each one's job, size
//!    and licence in a table), and you bring the assistant, if any.
//! 2. Intelligent features: the model packs behind the one-click masks and Lens Blur, fetched only when asked for.
//! 3. Bring your work: what Lightroom Classic and Camera Raw left on this computer (catalogs, presets, profiles), and
//!    photos.
//! 4. Lens profiles: lensfun's database.
//! 5. Camera data: Camera Raw's per-camera exposure read from the owner's Adobe DNG Converter
//!    ([`lightcraft_engine::adobe_cameras`]), with Read Now.
//! 6. Cards and backups: what a card put in does ([`super::cards`]) and how often the library backs itself up
//!    ([`super::backup`]).
//! 7. Connector: assistant access and the Claude connections (Connector Home has the rest).
//! 8. Done: the keys worth knowing, read from the live keymap.
//!
//! Connector Home ([`HOME`], Help ▸ Connector Home…) is a page of its own outside the walk. Back, Next, the page dots,
//! Return, ← / → and Esc move through it; nothing is downloaded, imported or changed without its button. Help ▸ Setup
//! Assistant… shows it again, and `app.setup {page, still}` opens any page by number or name ([`page_of`]).

use egui::{Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_engine::lensfun_download;
use serde_json::{Value, json};

use super::setup_icons::{Glyph, glyph};
use crate::LightcraftApp;
use crate::theme::Tokens;

/// The pages of the walk, in order.
pub const PAGES: usize = 9;
/// The Connector Home: a page of its own, outside the walk (Help ▸ Connector Home…).
pub const HOME: usize = 9;
/// Each page's name, for `app.setup {page: "<name>"}` (the walk, then Connector Home).
pub const NAMES: [&str; PAGES + 1] = ["welcome", "byom", "features", "work", "lens", "cameras", "cards", "connector", "done", "home"];
/// Seconds a page takes to fade away before the next one starts.
const LEAVE: f64 = 0.28;

/// The pages by name.
pub mod page {
    pub const WELCOME: usize = 0;
    pub const BYOM: usize = 1;
    pub const FEATURES: usize = 2;
    pub const WORK: usize = 3;
    pub const LENS: usize = 4;
    pub const CAMERAS: usize = 5;
    pub const CARDS: usize = 6;
    pub const CONNECTOR: usize = 7;
    pub const DONE: usize = 8;
}

/// Where the walk is.
#[derive(Clone, Debug, Default)]
pub struct Setup {
    pub page: usize,
    /// When this page began (`None`: on the first frame it is drawn).
    since: Option<f64>,
    /// The page being faded to, and when that began.
    leaving: Option<(usize, f64)>,
    /// The page of the walk Connector Home was opened from (its Back returns there).
    back_to: Option<usize>,
    /// Why a download couldn't start.
    error: Option<String>,
    /// What the import assistant found on this computer (looked for once, off the UI thread).
    found: Option<std::sync::Arc<std::sync::Mutex<Option<Found>>>>,
    /// What the last import said.
    said: Option<String>,
    /// The app's and the models' bytes on disk, and when they were measured.
    sizes: Option<(u64, u64, f64)>,
    /// The denoise models a build knows (name, licence, bytes, installed), read once.
    denoisers: Option<Vec<(String, String, u64, bool)>>,
    /// The library's backup interval, and when it was read.
    backup: Option<(Option<&'static str>, f64)>,
    /// The page's height as drawn last frame, and how far it is scrolled when taller than the window.
    content_h: f32,
    scroll: f32,
    /// A key the setup took before anything else could ([`take_keys`]).
    key: Option<egui::Key>,
}

impl Setup {
    pub fn at(page: usize) -> Self {
        Setup { page: page.min(HOME), ..Default::default() }
    }

    /// `page` with its lines already in (a picture of it).
    pub fn still(page: usize) -> Self {
        Setup { since: Some(-1.0e6), ..Self::at(page) }
    }

    /// The page's height as last drawn (taller than the room between the skip link and the footer: it scrolls).
    pub fn content_height(&self) -> f32 {
        self.content_h
    }

    /// The step a page shows over its title ("STEP 3 OF 7"); none on the welcome, the end and Connector Home.
    pub fn step(page: usize) -> Option<(usize, usize)> {
        (page::BYOM..=page::CONNECTOR).contains(&page).then_some((page, page::CONNECTOR))
    }
}

/// The setup's keys (Return, ← / →, Esc), taken before anything else reads them: the shortcuts call this, and stop,
/// while the setup is open. [`show`] acts on them.
pub fn take_keys(app: &mut LightcraftApp, ctx: &egui::Context) {
    if app.ui.dialog.is_some() {
        return;
    }
    let Some(st) = app.ui.classic_setup.as_mut() else { return };
    if st.leaving.is_some() || st.key.is_some() {
        return;
    }
    // an Escape no component took reaches the app as the window's Cancel (the runtime keeps it from egui's input)
    use craft::ui::runtime::keys::{Intent, with_window_intents};
    if with_window_intents(ctx, false, |w| w.take(Intent::Cancel)) {
        st.key = Some(egui::Key::Escape);
        return;
    }
    for k in [egui::Key::Escape, egui::Key::Enter, egui::Key::ArrowLeft, egui::Key::ArrowRight] {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k)) {
            st.key = Some(k);
            return;
        }
    }
}

/// The page `app.setup`'s `page` names: a number, or one of [`NAMES`] (no page: the first).
pub fn page_of(v: Option<&Value>) -> Result<usize, String> {
    match v {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(n)) => n.as_u64().map(|n| (n as usize).min(HOME)).ok_or_else(|| format!("no setup page {n}")),
        Some(Value::String(s)) => NAMES.iter().position(|n| n.eq_ignore_ascii_case(s)).ok_or_else(|| format!("no setup page `{s}` ({})", NAMES.join(", "))),
        Some(other) => Err(format!("a setup page is a number or a name, not {other}")),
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
    CameraRead,
    Link(&'static str),
    CardAction(crate::classic::cards::CardAction),
    Backup(&'static str),
}

/// Where Adobe DNG Converter is offered (a free download from Adobe).
const DNG_CONVERTER_URL: &str = "https://helpx.adobe.com/camera-raw/using/adobe-dng-converter.html";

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

/// A pill button with its top left at `(left, y)`, `h` tall; `solid`: the white one a page leads with. Returns its
/// rect and whether it was clicked.
#[allow(clippy::too_many_arguments)]
fn pill_at(ui: &mut egui::Ui, t: &Tokens, live: bool, id: &str, label: &str, left: f32, y: f32, h: f32, solid: bool, a: f32) -> (Rect, bool) {
    let font = if h < 30.0 { t.semibold(12.0) } else { t.semibold(13.0) };
    let g = ui.painter().layout_no_wrap(label.to_string(), font.clone(), Color32::WHITE);
    let r = Rect::from_min_size(pos2(left, y), vec2(g.size().x + if h < 30.0 { 26.0 } else { 34.0 }, h));
    let resp = ui.interact(r, egui::Id::unique("classic-setup").with(id), if live { Sense::click() } else { Sense::hover() });
    crate::widgets::register(ui, format!("button:setup.{id}"), r);
    let hot = resp.hovered() && live;
    let round = CornerRadius::same((h / 2.0) as u8);
    let (fill, ink) = if solid {
        (white(a * if hot { 1.0 } else { 0.92 }), Color32::from_rgba_unmultiplied(16, 16, 40, (a * 255.0) as u8))
    } else {
        (white(a * if hot { 0.24 } else { 0.13 }), white(a))
    };
    ui.painter().rect(r, round, fill, Stroke::new(1.0, white(a * if solid { 0.0 } else { 0.38 })), StrokeKind::Inside);
    let g = ui.painter().layout_no_wrap(label.to_string(), font, ink);
    ui.painter().galley(pos2(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0), g, ink);
    (r, resp.clicked())
}

/// One page's lines, laid out down the middle: each call takes the next slot of the fade.
struct Lines<'a> {
    ui: &'a mut egui::Ui,
    t: &'a Tokens,
    /// Seconds since the page began, and how far it has faded away (0 none … 1 gone).
    age: f32,
    gone: f32,
    /// The glyphs' clock (held still when motion is reduced).
    gt: f32,
    slot: usize,
    x: f32,
    y: f32,
    w: f32,
    live: bool,
    /// The room under a card.
    gap: f32,
    /// A short window (the compact layout): tables set their rows closer.
    compact: bool,
}

impl Lines<'_> {
    /// The next slot's opacity and how far it still has to rise.
    fn next(&mut self) -> (f32, f32) {
        let a = ease((self.age - 0.12 * self.slot as f32 - 0.10) / 0.70);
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

    /// The page's glyph, `size` square, over its title.
    fn hero(&mut self, g: Glyph, size: f32) {
        let (a, rise) = self.next();
        let r = Rect::from_center_size(pos2(self.x + self.w / 2.0, self.y + rise + size / 2.0), vec2(size, size));
        glyph(self.ui.painter(), g, r, white(a * 0.94), self.gt);
        self.y += size + 16.0;
    }

    /// "STEP 3 OF 7" (when the page has one) and the title.
    fn title(&mut self, page: usize, title: &str) {
        if let Some((n, of)) = Setup::step(page) {
            self.text(&format!("STEP {n} OF {of}"), self.t.semibold(11.0), 0.70, 10.0);
        }
        self.text(title, self.t.font(30.0), 1.0, 8.0);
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
            let (r, c) = pill_at(self.ui, self.t, self.live, id, label, left, self.y + rise, 32.0, *solid, a);
            left += r.width() + 10.0;
            if c {
                hit = Some(i);
            }
        }
        self.y += 32.0;
        hit
    }

    /// A glass card across the column: a glyph at the left, a title, what it is, and on the right `state` (a line) or
    /// a button. Returns whether the button was clicked.
    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, id: &str, g: Option<Glyph>, title: &str, about: &str, state: Option<&str>, button: Option<&str>, progress: Option<f32>) -> bool {
        let (a, rise) = self.next();
        let inset = if g.is_some() { 70.0 } else { 18.0 };
        let right = if button.is_some() || state.is_some_and(|s| !s.is_empty()) { 150.0 } else { 18.0 };
        let about_w = self.w - inset - right;
        let about_g = self.ui.painter().layout(about.to_string(), self.t.font(12.5), white(a * 0.74), about_w);
        let h = (16.0 + 20.0 + about_g.size().y + 16.0).max(if g.is_some() { 68.0 } else { 0.0 }) + if progress.is_some() { 12.0 } else { 0.0 };
        let r = Rect::from_min_size(pos2(self.x, self.y + rise), vec2(self.w, h));
        let p = self.ui.painter().clone();
        p.rect(r, CornerRadius::same(12), white(a * 0.10), Stroke::new(1.0, white(a * 0.22)), StrokeKind::Inside);
        if let Some(g) = g {
            glyph(&p, g, Rect::from_min_size(pos2(r.left() + 18.0, r.top() + 16.0), vec2(36.0, 36.0)), white(a * 0.92), self.gt);
        }
        p.text(pos2(r.left() + inset, r.top() + 15.0), egui::Align2::LEFT_TOP, title, self.t.semibold(14.0), white(a));
        p.galley(pos2(r.left() + inset, r.top() + 37.0), about_g, Color32::WHITE);
        if let Some(f) = progress {
            let bar = Rect::from_min_size(pos2(r.left() + inset, r.bottom() - 16.0), vec2(self.w - inset - 18.0, 4.0));
            p.rect_filled(bar, CornerRadius::same(2), white(a * 0.18));
            p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * f.clamp(0.0, 1.0), 4.0)), CornerRadius::same(2), white(a * 0.95));
        }
        let mut clicked = false;
        if let Some(label) = button {
            let g = p.layout_no_wrap(label.to_string(), self.t.semibold(13.0), Color32::WHITE);
            clicked = pill_at(self.ui, self.t, self.live, id, label, r.right() - 18.0 - (g.size().x + 34.0), r.top() + 14.0, 32.0, false, a).1;
        } else if let Some(s) = state {
            p.text(pos2(r.right() - 18.0, r.top() + 22.0), egui::Align2::RIGHT_CENTER, s, self.t.font(12.5), white(a * 0.85));
        }
        self.y += h + self.gap;
        clicked
    }

    /// A card with a row of choices under its words, `chosen` lit: the index of the one clicked. Each choice's button
    /// is `button:setup.<id>:<choice id>`.
    fn choices(&mut self, id: &str, g: Glyph, title: &str, about: &str, options: &[(&str, &str)], chosen: Option<usize>) -> Option<usize> {
        let (a, rise) = self.next();
        let inset = 70.0;
        let about_g = self.ui.painter().layout(about.to_string(), self.t.font(12.5), white(a * 0.74), self.w - inset - 18.0);
        let h = 16.0 + 20.0 + about_g.size().y + 12.0 + 26.0 + 16.0;
        let r = Rect::from_min_size(pos2(self.x, self.y + rise), vec2(self.w, h));
        let p = self.ui.painter().clone();
        p.rect(r, CornerRadius::same(12), white(a * 0.10), Stroke::new(1.0, white(a * 0.22)), StrokeKind::Inside);
        glyph(&p, g, Rect::from_min_size(pos2(r.left() + 18.0, r.top() + 16.0), vec2(36.0, 36.0)), white(a * 0.92), self.gt);
        p.text(pos2(r.left() + inset, r.top() + 15.0), egui::Align2::LEFT_TOP, title, self.t.semibold(14.0), white(a));
        let below = r.top() + 37.0 + about_g.size().y + 12.0;
        p.galley(pos2(r.left() + inset, r.top() + 37.0), about_g, Color32::WHITE);
        let mut left = r.left() + inset;
        let mut hit = None;
        for (i, (oid, label)) in options.iter().enumerate() {
            let (pr, c) = pill_at(self.ui, self.t, self.live, &format!("{id}:{oid}"), label, left, below, 26.0, chosen == Some(i), a);
            left += pr.width() + 8.0;
            if c {
                hit = Some(i);
            }
        }
        self.y += h + self.gap;
        hit
    }

    /// Side-by-side columns, each a glyph, a title and a few lines.
    fn columns(&mut self, cols: &[(Glyph, &str, &str)], after: f32) {
        let (a, rise) = self.next();
        let gap = 26.0;
        let n = cols.len().max(1) as f32;
        let cw = (self.w - gap * (n - 1.0)) / n;
        let mut tallest = 0.0_f32;
        for (i, (g, title, about)) in cols.iter().enumerate() {
            let cx = self.x + i as f32 * (cw + gap) + cw / 2.0;
            let top = self.y + rise;
            glyph(self.ui.painter(), *g, Rect::from_center_size(pos2(cx, top + 16.0), vec2(32.0, 32.0)), white(a * 0.94), self.gt);
            self.ui.painter().text(pos2(cx, top + 42.0), egui::Align2::CENTER_TOP, *title, self.t.semibold(14.0), white(a));
            let mut job = egui::text::LayoutJob::simple(about.to_string(), self.t.font(12.5), white(a * 0.76), cw);
            job.halign = egui::Align::Center;
            let gal = self.ui.painter().layout_job(job);
            let h = 64.0 + gal.size().y;
            self.ui.painter().galley(pos2(cx, top + 64.0), gal, Color32::WHITE);
            tallest = tallest.max(h);
        }
        self.y += tallest + after;
    }

    /// A glass table: a header and rows of cells, the columns `frac` of the width; the first cell of a row is bold.
    fn table(&mut self, head: &[&str], rows: &[Vec<String>], frac: &[f32]) {
        let (a, rise) = self.next();
        let pad = 16.0;
        let inner = self.w - 2.0 * pad;
        let xs: Vec<f32> = frac.iter().scan(self.x + pad, |x, f| {
            let at = *x;
            *x += f * inner;
            Some(at)
        }).collect();
        let p = self.ui.painter().clone();
        // (in a short window every row keeps its text, set a little closer: the Setup Assistant's model table grew
        // with the denoise models and has to fit a 1280 × 800 screen with its buttons)
        let (size, cell_pad) = if self.compact { (12.0, 4.0) } else { (12.5, 7.0) };
        let laid: Vec<(Vec<std::sync::Arc<egui::Galley>>, f32)> = rows
            .iter()
            .map(|row| {
                let cells: Vec<_> = row
                    .iter()
                    .enumerate()
                    .map(|(i, c)| p.layout(c.clone(), if i == 0 { self.t.semibold(size) } else { self.t.font(size) }, white(a * if i == 0 { 0.98 } else { 0.78 }), frac[i] * inner - 12.0))
                    .collect();
                let h = cells.iter().map(|g| g.size().y).fold(0.0, f32::max) + 2.0 * cell_pad;
                (cells, h)
            })
            .collect();
        let head_h = if self.compact { 24.0 } else { 30.0 };
        let h = head_h + laid.iter().map(|(_, h)| h).sum::<f32>() + 4.0;
        let r = Rect::from_min_size(pos2(self.x, self.y + rise), vec2(self.w, h));
        p.rect(r, CornerRadius::same(12), white(a * 0.08), Stroke::new(1.0, white(a * 0.20)), StrokeKind::Inside);
        for (i, hd) in head.iter().enumerate() {
            p.text(pos2(xs[i], r.top() + head_h / 2.0 + 1.0), egui::Align2::LEFT_CENTER, *hd, self.t.semibold(10.5), white(a * 0.58));
        }
        let mut y = r.top() + head_h;
        for (cells, rh) in laid {
            p.line_segment([pos2(r.left() + pad, y), pos2(r.right() - pad, y)], Stroke::new(1.0, white(a * 0.13)));
            for (i, g) in cells.into_iter().enumerate() {
                p.galley(pos2(xs[i], y + cell_pad), g, Color32::WHITE);
            }
            y += rh;
        }
        self.y += h + 12.0;
    }

    /// Keycaps with what each key does, in `cols` columns filled top to bottom.
    fn keys(&mut self, items: &[(String, &str)], cols: usize) {
        let (a, rise) = self.next();
        let cols = cols.max(1);
        let rows = items.len().div_ceil(cols);
        let cw = self.w / cols as f32;
        let p = self.ui.painter().clone();
        for (i, (key, label)) in items.iter().enumerate() {
            let (c, row) = (i / rows.max(1), i % rows.max(1));
            let x = self.x + c as f32 * cw;
            let y = self.y + rise + row as f32 * 33.0;
            let g = p.layout_no_wrap(key.clone(), self.t.semibold(12.5), white(a));
            let kw = (g.size().x + 16.0).max(26.0);
            let kr = Rect::from_min_size(pos2(x + 74.0 - kw, y), vec2(kw, 25.0));
            p.rect(kr, CornerRadius::same(6), white(a * 0.14), Stroke::new(1.0, white(a * 0.36)), StrokeKind::Inside);
            p.line_segment([kr.left_bottom() + vec2(5.0, -2.5), kr.right_bottom() + vec2(-5.0, -2.5)], Stroke::new(1.0, white(a * 0.16)));
            p.galley(pos2(kr.center().x - g.size().x / 2.0, kr.center().y - g.size().y / 2.0 - 0.5), g, Color32::WHITE);
            p.text(pos2(x + 84.0, kr.center().y), egui::Align2::LEFT_CENTER, *label, self.t.font(13.0), white(a * 0.86));
        }
        self.y += rows as f32 * 33.0;
    }
}

/// The packs the Intelligent features page offers: every one but LaMa, which the generative pack (RORem) stands in
/// for there; LaMa stays in the model table and in the Remove panel, and `classic.models.download` fetches it.
fn setup_packs() -> impl Iterator<Item = &'static lightcraft_engine::classic_models::Pack> {
    lightcraft_engine::classic_models::PACKS.iter().filter(|p| p.id != "remove")
}

fn megabytes(b: u64) -> String {
    if b >= 1_000_000_000 { format!("{:.1} GB", b as f64 / 1e9) } else { format!("{} MB", (b + 500_000) / 1_000_000) }
}

/// The keys the last page lists: command (or a fixed key, `#` first) and what it does.
const CHEAT: [(&str, &str); 20] = [
    ("view.gridToggle", "Grid"),
    ("view.detail", "Loupe"),
    ("panel.edit", "Develop"),
    ("view.compare", "Compare"),
    ("photo.pick", "Pick"),
    ("photo.reject", "Reject"),
    ("album.toggleTarget", "Quick Collection"),
    ("panel.crop", "Crop"),
    ("panel.remove", "Healing"),
    ("panel.masking", "Masks"),
    ("tool.brush", "Brush"),
    ("tool.linear", "Linear Gradient"),
    ("view.showOriginal", "Before"),
    ("view.beforeAfter", "Before / After"),
    ("#Tab", "Hide Panels"),
    ("#Shift+Tab", "Hide Everything"),
    ("view.lightsOut", "Lights Out"),
    ("dialog.copySettings", "Copy Settings"),
    ("develop.paste", "Paste Settings"),
    ("dialog.export", "Export"),
];

/// A shortcut as a keycap shows it ("⇧⌘E", ".").
fn keycap(sc: &str) -> String {
    let named = |k: &str| match k {
        "Period" => ".".to_string(),
        "Comma" => ",".to_string(),
        "Backslash" => "\\".to_string(),
        "Tab" => "Tab".to_string(),
        k => k.to_string(),
    };
    let s = crate::menus::menubar::shortcut_text(sc, true);
    // the key is whatever follows the modifier glyphs
    let cut = s.char_indices().find(|(_, c)| !"⌃⌥⇧⌘".contains(*c)).map_or(s.len(), |(i, _)| i);
    format!("{}{}", &s[..cut], named(&s[cut..]))
}

/// The cheat sheet, with each key as the keymap has it now (rows whose command has no key are left out).
pub fn cheat_sheet(app: &LightcraftApp) -> Vec<(String, &'static str)> {
    CHEAT
        .iter()
        .filter_map(|(id, label)| {
            let sc = match id.strip_prefix('#') {
                Some(fixed) => fixed,
                None => crate::shortcuts::shortcut_of(&app.ui.settings.keymap, id)?,
            };
            (!sc.is_empty()).then(|| (keycap(sc), *label))
        })
        .collect()
}

/// The library's backup interval id (`None`: no library on disk, or one of the quit choices).
#[cfg(not(target_arch = "wasm32"))]
fn backup_interval(app: &LightcraftApp) -> Option<Option<&'static str>> {
    let lib = crate::classic::backup::library(app)?;
    Some(Some(lightcraft_engine::classic_backup::load(&lib).interval.id()))
}

#[cfg(target_arch = "wasm32")]
fn backup_interval(_: &LightcraftApp) -> Option<Option<&'static str>> {
    None
}

/// The connector's cards: access, the Claude apps, another assistant (the Connector page and Connector Home).
fn connector_cards(l: &mut Lines, act: &mut Option<Act>) {
    use lightcraft_engine::classic_connect::Client;
    let on = lightcraft_engine::classic_agents::saved();
    let about = if on {
        "On. A connected assistant works in this window while it's open, and on this library when it's closed."
    } else {
        "Off. A connected assistant can't use this window. Connecting one below turns this on."
    };
    if l.card("switch", Some(Glyph::Shield), "Assistant access", about, None, Some(if on { "Turn Off" } else { "Turn On" }), None) {
        *act = Some(Act::Connector(!on));
    }
    for client in Client::ALL {
        let id = if client == Client::ClaudeDesktop { "claude" } else { "claudeCode" };
        let (state, button) = match (client.present(), client.connected()) {
            (_, true) => (Some("Connected  ✓"), None),
            (true, false) => (None, Some("Connect")),
            (false, false) => (Some("Not installed"), None),
        };
        if l.card(id, Some(Glyph::Chat), client.title(), client.about(), state, button, None) {
            *act = Some(Act::Connect(client));
        }
    }
    if l.card("other", Some(Glyph::Plug), "Another assistant", "Anything that speaks MCP (ChatGPT, Cursor, LM Studio, Gemini CLI and others): copy the setup and paste it into that app's MCP servers.", None, Some("Copy Setup"), None) {
        *act = Some(Act::CopySetup);
    }
}

/// The width of a page's column.
fn column(page: usize) -> f32 {
    match page {
        page::BYOM | page::DONE => 720.0,
        _ => 600.0,
    }
}

/// Draw the setup over the window when it is open.
#[allow(clippy::cognitive_complexity)] // The Setup Assistant's pages in one painter pass, as the other Classic dialogs.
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
            // Connector Home opened from the walk goes back to where it was
            let back_to = (to == HOME && st.page < HOME).then_some(st.page).or(if to == HOME { st.back_to } else { None });
            st = Setup { page: to, since: Some(now), back_to, found: st.found.take(), denoisers: st.denoisers.take(), ..Default::default() };
            gone = 0.0;
        }
    }
    let age = (now - st.since.unwrap_or(since)) as f32;
    let gt = if app.reduce_motion() { 1.0e6 } else { age };
    // a dialog a page opened (a file chooser's answer, the import window) is used above this; the page waits
    let live = st.leaving.is_none() && app.ui.dialog.is_none();
    if !app.session.segmenter.installed() && lightcraft_engine::classic_models::pack("objects").is_some_and(|p| p.installed()) {
        app.session.segmenter.dir = lightcraft_engine::config::default_sam3_dir();
    }
    let page_now = st.page;
    let mut act = None;
    // the keys: Return goes on, ← / → step, Esc leaves (shortcuts wait while the setup is open)
    let pressed = st.key.take();
    if live {
        let key = |k: egui::Key| pressed == Some(k) || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
        if key(egui::Key::Escape) {
            act = Some(Act::Close);
        } else if key(egui::Key::Enter) {
            act = Some(match page_now {
                page::DONE => Act::Close,
                HOME => st.back_to.map_or(Act::Close, Act::Go),
                p => Act::Go(p + 1),
            });
        } else if key(egui::Key::ArrowRight) {
            if page_now < page::DONE {
                act = Some(Act::Go(page_now + 1));
            }
        } else if key(egui::Key::ArrowLeft) {
            match page_now {
                HOME => act = st.back_to.map(Act::Go),
                p if p > 0 => act = Some(Act::Go(p - 1)),
                _ => {}
            }
        }
    }
    egui::Area::new(egui::Id::unique("classic-setup")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
        let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
        field(ui.painter(), r, now);
        let compact = r.height() < 900.0;
        let hero = if compact { 40.0 } else { 64.0 };
        // the page lives between the skip link and the footer; a page taller than that scrolls
        let body = Rect::from_min_max(pos2(r.left(), r.top() + if compact { 58.0 } else { 80.0 }), pos2(r.right(), r.bottom() - 96.0));
        let w = column(st.page).min(r.width() - 80.0);
        let tall = st.content_h > body.height();
        if tall {
            if ui.rect_contains_pointer(body) {
                st.scroll -= ui.input(|i| i.smooth_scroll_delta.y);
            }
            st.scroll = st.scroll.clamp(0.0, st.content_h - body.height());
        } else {
            st.scroll = 0.0;
        }
        let start = if tall { body.top() - st.scroll } else { body.center().y - st.content_h / 2.0 };
        let full_clip = ui.clip_rect();
        ui.set_clip_rect(if tall { body } else { body.expand2(vec2(0.0, 24.0)) }.intersect(full_clip));
        let mut l = Lines { ui, t: &t, age, gone: ease(gone), gt, slot: 0, x: r.center().x - w / 2.0, y: start, w, live, gap: if compact { 8.0 } else { 10.0 }, compact };
        match st.page {
            page::WELCOME => {
                l.hero(Glyph::Aperture, if compact { 76.0 } else { 96.0 });
                l.text("WELCOME TO", t.semibold(11.0), 0.70, 14.0);
                l.text("LightCraft Classic", t.font(46.0), 1.0, 14.0);
                l.text("Lightroom Classic's layout, your Mac's horsepower, no subscription.\nGive me two minutes and it's set up the way you like.", t.font(15.0), 0.80, 34.0);
                if l.pills(&[("begin", "Let's Go", true)]).is_some() {
                    act = Some(Act::Go(page::BYOM));
                }
            }
            page::BYOM => {
                use lightcraft_engine::classic_models::PACKS;
                l.hero(Glyph::Mac, hero);
                l.title(st.page, "LightCraft Classic is B.Y.O.M.");
                l.text("Bring Your Own Model", t.semibold(13.0), 0.78, 10.0);
                l.text(
                    "The clever stuff runs right here on your Mac. You choose which models come down, and which assistant, if any, gets a seat.",
                    t.font(13.0),
                    0.80,
                    if compact { 16.0 } else { 22.0 },
                );
                l.columns(
                    &[
                        (Glyph::Shield, "Runs here", "Masks, depth and denoise run on this Mac. Your photos, masks and edits never leave it, and there's no account."),
                        (Glyph::Models, "You pick the models", "Nothing big downloads unless you say so. Here's what each one does, how big it is and whose licence it's under."),
                        (Glyph::Chat, "Bring your own LLM", "Want an assistant? Hook up Claude, or anything that speaks MCP. It only sees a photo when it asks for one."),
                    ],
                    if compact { 14.0 } else { 22.0 },
                );
                let mut rows = vec![vec!["Subject, People, Background, faces".to_string(), "Apple Vision, built into macOS".into(), "0 MB".into(), "Ready  ✓".into()]];
                for pack in &PACKS {
                    let installed = pack.installed() || (pack.id == "objects" && app.session.segmenter.installed());
                    rows.push(vec![pack.title.to_string(), pack.terms.to_string(), megabytes(pack.bytes()), if installed { "Installed  ✓".into() } else { "When you ask".into() }]);
                }
                let denoisers = st.denoisers.get_or_insert_with(|| {
                    let listed = app.session.execute("denoise.models.list", &json!({})).unwrap_or(Value::Null);
                    listed["models"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|m| m["known"].as_bool() == Some(true) && m["id"].as_str() != Some("builtin"))
                        .map(|m| {
                            (m["name"].as_str().unwrap_or("").to_string(), m["licence"]["name"].as_str().unwrap_or("").to_string(), m["sizeBytes"].as_u64().unwrap_or(0), m["installed"].as_bool() == Some(true))
                        })
                        .collect()
                });
                for (name, licence, bytes, installed) in denoisers.iter() {
                    rows.push(vec!["Raw denoise (optional)".into(), format!("{name}, {licence}"), megabytes(*bytes), if *installed { "Installed  ✓".into() } else { "When you ask".into() }]);
                }
                l.table(&["WHAT IT DOES", "MODEL AND LICENCE", "SIZE", "HERE"], &rows, &[0.31, 0.43, 0.10, 0.16]);
            }
            page::FEATURES => {
                use lightcraft_engine::classic_models::{self as models, State};
                l.hero(Glyph::Lasso, hero);
                l.title(st.page, "Intelligent features");
                l.text(
                    "These make the one-click masks, Lens Blur and generative Remove work. Select Subject, People and Background already run on macOS, so these are extras. Once here, they work offline.",
                    t.font(13.0),
                    0.80,
                    if compact { 10.0 } else { 16.0 },
                );
                let mut missing = 0u64;
                let mut any_running = false;
                for pack in setup_packs() {
                    let state = models::state(pack.id);
                    let installed = pack.installed() || (pack.id == "objects" && app.session.segmenter.installed());
                    let running = matches!(state, State::Running { .. });
                    any_running |= running;
                    if !installed {
                        missing += pack.bytes();
                    }
                    let (line, button, progress) = match &state {
                        State::Running { done, total } => (None, Some("Cancel"), Some(if *total > 0 { *done as f32 / *total as f32 } else { 0.0 })),
                        _ if installed => (Some("Installed  ✓"), None, None),
                        State::Failed(_) => (None, Some("Try Again"), None),
                        State::Idle => (None, Some("Download"), None),
                    };
                    let g = match pack.id {
                        "objects" => Glyph::Lasso,
                        "scene" => Glyph::Scene,
                        // generative Remove: a photo with something taken out of it
                        "generate" | "remove" => Glyph::Photos,
                        _ => Glyph::Depth,
                    };
                    let about = format!("{} {}, {}.", pack.gives, megabytes(pack.bytes()), pack.terms);
                    if l.card(pack.id, Some(g), pack.title, &about, line, button, progress) {
                        act = Some(if running { Act::PackCancel(pack.id) } else { Act::Pack(pack.id) });
                    }
                    if let State::Failed(e) = &state {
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
                let all: u64 = setup_packs().map(|p| p.bytes()).sum();
                l.space(2.0);
                l.text(
                    &format!(
                        "All {} come to {}, about {} raw photos' worth. On disk now: the app {}, models {}.",
                        setup_packs().count(),
                        megabytes(all),
                        (all / 30_000_000).max(1),
                        megabytes(app_b),
                        megabytes(models_b),
                    ),
                    t.semibold(12.5),
                    0.92,
                    6.0,
                );
                // (a short window drops the sales pitch and the footnote so the four cards and Download All fit)
                if !compact {
                    l.text(
                        "Worth it? A sky, a person or a building gets selected in one click instead of minutes of brushing, Lens Blur falls off with real distance, like a fast lens, and a painted-out distraction is filled in from its surroundings.",
                        t.font(12.5),
                        0.74,
                        12.0,
                    );
                }
                let get_all = format!("Download All  ·  {}", megabytes(missing));
                if missing > 0 && !any_running && l.pills(&[("all", &get_all, false)]).is_some() {
                    act = Some(Act::AllPacks);
                }
                if !compact {
                    l.space(8.0);
                    l.text("Downloads keep going in the background while you carry on. Settings has them too.", t.font(12.0), 0.60, 0.0);
                }
            }
            page::WORK => {
                l.hero(Glyph::Catalog, hero);
                l.title(st.page, "Bring your work");
                l.text(
                    "I had a look around this Mac for what Lightroom Classic and Camera Raw keep. It's all read-only: your catalogs and Adobe's folders stay exactly as they are.",
                    t.font(13.0),
                    0.80,
                    16.0,
                );
                let found = look_once(&mut st);
                match &found {
                    None => {
                        l.card("looking", Some(Glyph::Catalog), "Looking…", "Searching Pictures, Documents, the Desktop and Adobe's folders.", Some(""), None, None);
                    }
                    Some(f) => {
                        // catalogs: the two most recently found, each opens the import window
                        if f.catalogs.is_empty()
                            && l.card("catalog", Some(Glyph::Catalog), "Lightroom catalog", "None in Pictures, Documents or on the Desktop. If yours lives somewhere else, point me at it.", None, Some("Choose…"), None)
                        {
                            act = Some(Act::Run("file.importLightroom"));
                        }
                        for (i, c) in f.catalogs.iter().take(2).enumerate() {
                            let name = c.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                            let about = format!("{}\nPhotos, folders, collections, ratings, keywords and Develop settings.", c.parent().map(|p| p.display().to_string()).unwrap_or_default());
                            if l.card(&format!("catalog{i}"), Some(Glyph::Catalog), &name, &about, None, Some("Import…"), None) {
                                act = Some(Act::Catalog(c.clone()));
                            }
                        }
                        let about = if f.preset_files == 0 {
                            "No Lightroom or Camera Raw presets turned up. Choose .xmp, .lrtemplate, .dcp or .cube files, or a folder of them.".to_string()
                        } else {
                            format!(
                                "{} preset and profile files in {} of Adobe's folders: your Develop presets, imported packs, and camera and creative profiles.",
                                f.preset_files,
                                f.preset_dirs.len(),
                            )
                        };
                        let label = if f.preset_files == 0 { "Choose…" } else { "Import All" };
                        if l.card("presets", Some(Glyph::Presets), "Presets and profiles", &about, st.said.as_deref().filter(|_| f.preset_files > 0), st.said.is_none().then_some(label).or((f.preset_files == 0).then_some(label)), None) {
                            act = Some(if f.preset_files == 0 { Act::Run("file.importPresets") } else { Act::Presets });
                        }
                    }
                }
                if l.card("photos", Some(Glyph::Photos), "Photos", "Add a folder or a card of raw files, JPEGs or TIFFs where they are, or copy them in.", None, Some("Import…"), None) {
                    act = Some(Act::Run("file.addPhotos"));
                }
                if let Some(e) = st.error.as_deref() {
                    l.text(e, t.font(12.0), 0.85, 6.0);
                }
            }
            page::LENS => {
                l.hero(Glyph::Lens, hero);
                l.title(st.page, "Lens profiles");
                l.text(
                    "Distortion, vignetting and colour fringing, fixed for the lens each photo was taken with. A raw that carries its own corrections uses those first; the rest look their lens up here.",
                    t.font(13.0),
                    0.80,
                    16.0,
                );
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
                let about = format!("lensfun's open database of lenses and cameras (CC BY-SA 3.0), about {} MB from GitHub. Nothing goes up, just the database coming down.", lensfun_download::download_megabytes());
                if l.card("lens", Some(Glyph::Lens), "Lens database", &about, state, button, progress) {
                    act = Some(Act::Lens);
                }
                if let Some(e) = st.error.as_deref() {
                    l.text(e, t.font(12.0), 0.85, 6.0);
                }
                let lcp = look_once(&mut st).map_or(0, |f| f.lens_profiles);
                let note = if lcp > 0 {
                    format!("I also spotted {lcp} of Adobe's lens profiles (.lcp) on this Mac. They're used as they are, the same ones Lightroom picks; lensfun covers the lenses they don't.")
                } else {
                    "No Adobe lens profiles on this Mac (Camera Raw installs them); lensfun covers most lenses.".to_string()
                };
                l.space(4.0);
                l.text(&note, t.font(12.5), 0.70, 0.0);
            }
            page::CAMERAS => {
                use lightcraft_engine::adobe_cameras::{self as cams, ReadStatus};
                l.hero(Glyph::Camera, hero);
                l.title(st.page, "Camera data");
                l.text(
                    "Camera Raw starts every raw at an exposure it keeps per camera. If Adobe DNG Converter is on this Mac (it's free), I read those numbers straight from it, so your photos open as bright as they do in Lightroom. The numbers stay on this Mac.",
                    t.font(13.0),
                    0.80,
                    16.0,
                );
                let status = cams::read_status();
                let present = std::path::Path::new(cams::CONVERTER).exists();
                let (about, state, button): (String, Option<&str>, Option<&str>) = match &status {
                    ReadStatus::Done(n) => (format!("Read {n} cameras from the converter in Applications. It's read again when the converter is updated."), None, Some("Read Again")),
                    ReadStatus::Reading => ("Reading the converter… a few seconds.".into(), Some("Reading…"), None),
                    ReadStatus::Off => ("Turned off for this run (LIGHTCRAFT_ADOBE_CAMERAS).".into(), Some("Off"), None),
                    ReadStatus::NoConverter => ("Not installed. It's a free download from Adobe; once it's in Applications, come back and press Check Again.".into(), None, Some("Get It…")),
                    ReadStatus::NoPython => ("Reading it takes Python 3, which comes with Apple's command line developer tools (xcode-select --install in Terminal).".into(), None, Some("Try Again")),
                    ReadStatus::Failed(e) => (format!("That didn't work: {e}"), None, Some("Try Again")),
                    ReadStatus::Idle if present => ("Installed, not read yet.".into(), None, Some("Read Now")),
                    ReadStatus::Idle => ("Not installed. It's a free download from Adobe; once it's in Applications, come back and press Check Again.".into(), None, Some("Get It…")),
                };
                let getting = button == Some("Get It…");
                if l.card(if getting { "cameraGet" } else { "cameraRead" }, Some(Glyph::Camera), "Adobe DNG Converter", &about, state, button, None) {
                    act = Some(if getting { Act::Link(DNG_CONVERTER_URL) } else { Act::CameraRead });
                }
                if getting && l.pills(&[("cameraRead", "Check Again", false)]).is_some() {
                    act = Some(Act::CameraRead);
                }
                if getting {
                    l.space(10.0);
                }
                l.card(
                    "cameraWithout",
                    Some(Glyph::Presets),
                    "No converter, no problem",
                    "Without it I fall back on exposure values we measured ourselves for the cameras we've tested, and for anything else an estimate from the camera's own JPEGs.",
                    None,
                    None,
                    None,
                );
            }
            page::CARDS => {
                use crate::classic::cards::{CardAction, action};
                l.hero(Glyph::Card, hero);
                l.title(st.page, "Cards and backups");
                l.text("Two small things now that save a headache later.", t.font(13.0), 0.80, 16.0);
                let modes = [(CardAction::Off, "off", "Do Nothing"), (CardAction::Notice, "notice", "Just Tell Me"), (CardAction::Open, "open", "Open Import")];
                let now_mode = action(app);
                let options: Vec<(&str, &str)> = modes.iter().map(|(_, id, l)| (*id, *l)).collect();
                if let Some(i) = l.choices(
                    "cardAction",
                    Glyph::Card,
                    "When a card goes in",
                    "Lightroom throws its Import window at you. By default I just mention it up in the identity plate, and you import when you're ready.",
                    &options,
                    modes.iter().position(|(m, _, _)| *m == now_mode),
                ) {
                    act = Some(Act::CardAction(modes[i].0));
                }
                let interval = match st.backup {
                    Some((i, at)) if now - at < 2.0 => Some(i),
                    _ => {
                        let i = backup_interval(app);
                        if let Some(i) = i {
                            st.backup = Some((i, now));
                        }
                        i
                    }
                };
                match interval {
                    Some(current) => {
                        let options = [("never", "Never"), ("daily", "Daily"), ("weekly", "Weekly"), ("monthly", "Monthly")];
                        if let Some(i) = l.choices(
                            "backup",
                            Glyph::Backup,
                            "Back up my library",
                            "Quietly, in the background, once you've left the app alone for a minute. The Catalog tab in Settings has where they go and how many to keep.",
                            &options,
                            options.iter().position(|(id, _)| Some(*id) == current),
                        ) {
                            act = Some(Act::Backup(options[i].0));
                        }
                    }
                    None => l.text("This library isn't a folder on disk, so there's nothing to back up.", t.font(12.5), 0.70, 6.0),
                }
                if let Some(e) = st.error.as_deref() {
                    l.text(e, t.font(12.0), 0.85, 6.0);
                }
            }
            page::CONNECTOR => {
                l.hero(Glyph::Plug, hero);
                l.title(st.page, "Connector");
                l.text(
                    "Want a hand? Let an assistant work in here with you: masks, edits in your style, culling, imports and exports. The connector runs on this Mac, and the assistant only sees a photo when it asks for one.",
                    t.font(13.0),
                    0.80,
                    16.0,
                );
                connector_cards(&mut l, &mut act);
                if let Some(e) = st.error.as_deref() {
                    l.text(e, t.font(12.0), 0.90, 6.0);
                }
                l.space(4.0);
                if l.pills(&[("connectorHome", "More in Connector Home", false)]).is_some() {
                    act = Some(Act::Go(HOME));
                }
            }
            page::DONE => {
                l.hero(Glyph::Keys, hero);
                l.text("ALL SET", t.semibold(11.0), 0.70, 10.0);
                l.text("You're set. Go make something.", t.font(if compact { 32.0 } else { 38.0 }), 1.0, 10.0);
                l.text("The keys worth knowing. They're Lightroom's, so your fingers know most of them already.", t.font(14.0), 0.78, if compact { 18.0 } else { 24.0 });
                let sheet = cheat_sheet(app);
                l.keys(&sheet, 3);
                l.space(if compact { 16.0 } else { 22.0 });
                l.text("Setup Assistant in the Help menu plays this again.", t.font(12.5), 0.62, 16.0);
                match l.pills(&[("replay", "Play Again", false), ("start", "Open LightCraft Classic", true)]) {
                    Some(0) => act = Some(Act::Go(page::WELCOME)),
                    Some(1) => act = Some(Act::Close),
                    _ => {}
                }
            }
            _ => {
                // Connector Home
                l.hero(Glyph::Plug, hero);
                l.text("CONNECTOR", t.semibold(11.0), 0.70, 10.0);
                l.text("Connector Home", t.font(30.0), 1.0, 8.0);
                l.text(
                    "Let an assistant work in LightCraft Classic with you: make masks, edit in your style, cull, import and export. The connector runs on this Mac; an assistant sees a photo only when it asks this app for one.",
                    t.font(13.0),
                    0.80,
                    16.0,
                );
                connector_cards(&mut l, &mut act);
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
                let back = st.back_to;
                let label = if back.is_some() { "Back to Setup" } else { "Done" };
                if l.pills(&[("done", label, true)]) == Some(0) {
                    act = Some(back.map_or(Act::Close, Act::Go));
                }
            }
        }
        st.content_h = l.y - start;
        ui.set_clip_rect(full_clip);
        // a page taller than the window shows where it is scrolled to
        if tall {
            let track = body.shrink2(vec2(0.0, 6.0));
            let frac = body.height() / st.content_h;
            let bar_h = (track.height() * frac).max(24.0);
            let top = track.top() + (track.height() - bar_h) * (st.scroll / (st.content_h - body.height()).max(1.0));
            let x = r.center().x + w / 2.0 + 22.0;
            ui.painter().rect_filled(Rect::from_min_size(pos2(x, top), vec2(4.0, bar_h)), CornerRadius::same(2), white(0.30));
        }
        // the footer: Back on the left, the page dots, Next on the right
        let a = ease(age / 0.8) * (1.0 - ease(gone));
        let fw = 720.0_f32.min(r.width() - 80.0);
        let fx = r.center().x - fw / 2.0;
        let fy = r.bottom() - 66.0;
        if st.page < PAGES {
            for i in 0..PAGES {
                let c = pos2(r.center().x + (i as f32 - (PAGES as f32 - 1.0) / 2.0) * 16.0, fy + 16.0);
                let hit = Rect::from_center_size(c, vec2(14.0, 18.0));
                let resp = ui.interact(hit, egui::Id::unique("classic-setup").with(("dot", i)), if live { Sense::click() } else { Sense::hover() });
                crate::widgets::register(ui, format!("button:setup.dot{i}"), hit);
                let on = i == st.page;
                ui.painter().circle_filled(c, if on { 3.5 } else { 2.5 }, white(a * if on { 0.95 } else if resp.hovered() && live { 0.75 } else { 0.40 }));
                if resp.clicked() && !on {
                    act = Some(Act::Go(i));
                }
            }
        }
        if (page::BYOM..=page::DONE).contains(&st.page) && pill_at(ui, &t, live, "back", "Back", fx, fy, 32.0, false, a).1 {
            act = Some(Act::Go(st.page - 1));
        }
        if st.page < page::DONE && st.page != page::WELCOME {
            let label = match st.page {
                page::BYOM => "Pick My Models",
                page::CONNECTOR => "Finish",
                _ => "Next",
            };
            let g = ui.painter().layout_no_wrap(label.to_string(), t.semibold(13.0), Color32::WHITE);
            if pill_at(ui, &t, live, "next", label, fx + fw - (g.size().x + 34.0), fy, 32.0, true, a).1 {
                act = Some(Act::Go(st.page + 1));
            }
        }
        if st.page < page::DONE {
            let g = ui.painter().layout_no_wrap("Skip setup".into(), t.font(12.5), white(a * 0.70));
            let sr = Rect::from_min_size(pos2(r.right() - 34.0 - g.size().x, r.top() + if compact { 30.0 } else { 44.0 }), g.size()).expand(6.0);
            let resp = ui.interact(sr, egui::Id::unique("classic-setup").with("skip"), if live { Sense::click() } else { Sense::hover() });
            crate::widgets::register(ui, "button:setup.skip", sr);
            let g = ui.painter().layout_no_wrap("Skip setup".into(), t.font(12.5), white(a * if resp.hovered() { 1.0 } else { 0.70 }));
            ui.painter().galley(sr.min + vec2(6.0, 6.0), g, Color32::WHITE);
            if resp.clicked() {
                act = Some(Act::Close);
            }
        }
        // out of black on the way in
        if st.page == page::WELCOME && age < 0.9 {
            ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(((1.0 - ease(age / 0.9)) * 255.0) as u8));
        }
    });
    ctx.request_repaint();
    let mut keep = true;
    match act {
        Some(Act::Go(to)) => {
            if st.leaving.is_none() {
                st.leaving = Some((to.min(HOME), now));
            }
        }
        Some(Act::Close) => keep = false,
        Some(Act::Lens) => st.error = crate::lens_db::download_default(app).err(),
        Some(Act::Pack(id)) => st.error = lightcraft_engine::classic_models::start(id).err(),
        Some(Act::PackCancel(id)) => lightcraft_engine::classic_models::cancel(id),
        Some(Act::AllPacks) => {
            st.error = None;
            for pack in setup_packs() {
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
        Some(Act::CameraRead) => lightcraft_engine::adobe_cameras::read_in_background(true),
        Some(Act::Link(url)) => st.error = crate::links::open(app, url).err(),
        Some(Act::CardAction(a)) => app.ui.settings.classic_cards.action = Some(a),
        Some(Act::Backup(interval)) => {
            st.error = app.run("classic.catalog.backupSettings", json!({"interval": interval})).err();
            st.backup = None;
            #[cfg(not(target_arch = "wasm32"))]
            crate::classic::backup::reload(app);
        }
        None => {}
    }
    if keep {
        app.ui.classic_setup = Some(st);
    }
}

/// What the look round this computer found, starting it the first time it is asked for (off the UI thread).
fn look_once(st: &mut Setup) -> Option<Found> {
    let slot = st.found.get_or_insert_with(|| {
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let to = slot.clone();
        let _ = std::thread::Builder::new().name("classic-setup-look".into()).spawn(move || {
            let f = look();
            *to.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(f);
        });
        slot
    });
    slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_open_by_number_or_name_and_clamp_to_connector_home() {
        assert_eq!(Setup::at(42).page, HOME);
        assert_eq!(page_of(None), Ok(0));
        assert_eq!(page_of(Some(&json!(3))), Ok(page::WORK));
        assert_eq!(page_of(Some(&json!(99))), Ok(HOME));
        for (i, n) in NAMES.iter().enumerate() {
            assert_eq!(page_of(Some(&json!(n))), Ok(i), "{n}");
        }
        assert_eq!(page_of(Some(&json!("BYOM"))), Ok(page::BYOM));
        assert!(page_of(Some(&json!("nowhere"))).is_err());
        assert!(page_of(Some(&json!(-1))).is_err());
        assert_eq!(NAMES[HOME], "home");
    }

    #[test]
    fn steps_count_the_pages_between_the_welcome_and_the_end() {
        assert_eq!(Setup::step(page::WELCOME), None);
        assert_eq!(Setup::step(page::BYOM), Some((1, 7)));
        assert_eq!(Setup::step(page::CONNECTOR), Some((7, 7)));
        assert_eq!(Setup::step(page::DONE), None);
        assert_eq!(Setup::step(HOME), None);
    }

    #[test]
    fn keycaps_read_like_the_menus() {
        assert_eq!(keycap("Cmd+Shift+E"), "⇧⌘E");
        assert_eq!(keycap("Shift+Tab"), "⇧Tab");
        assert_eq!(keycap("Period"), ".");
        assert_eq!(keycap("\\"), "\\");
        assert_eq!(keycap("G"), "G");
    }
}
