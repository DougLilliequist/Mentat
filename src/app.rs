//! The window: camera, input, and how the scene is drawn.

mod search;
mod side;
mod focus;
mod events;
mod funcs;
mod hand;
mod map;
mod mini;
mod welcome;
mod wish;
mod briefs;
#[cfg(test)]
mod film;

use crate::gpu::{self, Box2, Cord as CordStyle, Frame, Wire2};
use events::{APIS, EVENTS};
use crate::lang::Tok;
use crate::link::{self, Focus, MarkState, Server, Shared, home};
use crate::lang::Lang;
use crate::layout::Place;
use crate::project::{Update, root_of, watch};
use crate::resolve::{Change, Graph, Wire, changes, file_name, parent};
use crate::scene::{BODY_PAD, FONT, GROW, HEAD, Intro, LINE, Node, SHRINK, Scene, TILE, TILES, Tile, WIDTH, WRITE, ease_out_expo, port};
use crate::tree::{Tree, within};
use eframe::egui::text::{CCursor, LayoutJob, TextFormat};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Key, Painter, Pos2, Rect, Sense, Stroke, StrokeKind,
    Vec2, pos2, vec2,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const HEADER: f32 = 48.0;
const FOOTER: f32 = 34.0;
const MARGIN: f32 = 24.0;
const PANEL: f32 = 272.0;
/// Font size above which code is text you scroll, not texture.
const READABLE: f32 = 7.5;
/// Between frames when only light along the cords moves.
/// A file that's done says so for this long, and then it's a file like any other.
const DONE: f64 = 10.0;
/// How long another level or project takes to come in, as on the portfolio.
const REVEAL: f64 = 0.62;
const GLYPHS: usize = 2048;
const FLOW: std::time::Duration = std::time::Duration::from_millis(16);

/// A device's head on screen grows with the zoom up to this many points, so that a file opened to read, or focused, keeps
/// its room for code.
const TALLEST_HEAD: f32 = 40.0;

/// The height of a device's head in world units, at `zoom`.
fn head(zoom: f32) -> f32 {
    HEAD.min(TALLEST_HEAD / zoom)
}

/// The patch's part of the window, between header and footer.
fn canvas(view: Rect) -> Rect {
    Rect::from_min_max(pos2(view.left(), view.top() + HEADER), pos2(view.right(), view.bottom() - FOOTER))
}

fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

fn sans(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

fn fonts() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    for (name, bytes) in [
        ("host", include_bytes!("../assets/HostGrotesk-400.ttf").as_slice()),
        ("host-medium", include_bytes!("../assets/HostGrotesk-500.ttf")),
        ("geist", include_bytes!("../assets/GeistMono-400.ttf")),
    ] {
        f.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    // egui's own fonts stay behind ours for the glyphs ours lack.
    let prop = f.families.entry(FontFamily::Proportional).or_default();
    let fallback = prop.clone();
    prop.insert(0, "host".into());
    f.families.entry(FontFamily::Monospace).or_default().insert(0, "geist".into());
    // Signs that agents like to use and neither has.
    for name in ["ZapfDingbats", "Apple Symbols"] {
        if let Ok(bytes) = std::fs::read(format!("/System/Library/Fonts/{name}.ttf")) {
            f.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            f.families.entry(FontFamily::Monospace).or_default().push(name.into());
        }
    }
    f.families.insert(FontFamily::Name("medium".into()), [vec!["host-medium".into()], fallback].concat());
    f
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t)
}

/// The portfolio's tokens, light and dark, plus the one hue: a light red for what is broken.
#[derive(Clone, Copy)]
struct Palette {
    bg: Color32,
    fg: Color32,
    mute: Color32,
    rule: Color32,
    frame: Color32,
    body: Color32,
    head: Color32,
    edge: Color32,
    cord: Color32,
    bad_body: Color32,
    bad_head: Color32,
    bad: Color32,
}

impl Palette {
    fn at(dark: f32) -> Self {
        let c = |l: u32, d: u32| {
            let rgb = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
            mix(rgb(l), rgb(d), dark)
        };
        Palette {
            bg: c(0xffffff, 0x0f0f0f),
            fg: c(0x111111, 0xececec),
            mute: c(0x6b6b6b, 0x8c8c8c),
            rule: c(0xe2e2e2, 0x262626),
            frame: c(0xf7f7f7, 0x141414),
            body: c(0xffffff, 0x1c1c1c),
            head: c(0xe4e4e4, 0x2c2c2c),
            edge: c(0xc6c6c6, 0x3a3a3a),
            cord: c(0xa8a8a8, 0x5c5c5c),
            bad_body: c(0xffeeec, 0x331f1f),
            bad_head: c(0xffd4cf, 0x4f2c2b),
            bad: c(0xe0685f, 0xe88a82),
        }
    }
}

/// Text that belongs to the patch. egui puts every glyph and every line on a whole pixel, at sizes of its
/// own, so while the view moves each of them jumps at another moment. This is laid out at one of a few sizes
/// and stretched to fit.
struct Ink {
    galley: Arc<egui::Galley>,
    scale: f32,
}

impl Ink {
    /// The size to lay out at, and what to stretch that by. 15 is one of them, where an open file is read.
    fn size(want: f32) -> (f32, f32) {
        let step = 15.0 * (((want / 15.0).log2() * 6.0 - 0.01).ceil() / 6.0).exp2();
        (step, want / step)
    }

    fn line(paint: &Painter, text: impl ToString, size: f32, font: fn(f32) -> FontId, c: Color32) -> Self {
        let (step, scale) = Self::size(size);
        Ink { galley: paint.layout_no_wrap(text.to_string(), font(step), c), scale }
    }

    fn wrapped(paint: &Painter, text: String, size: f32, font: fn(f32) -> FontId, c: Color32, width: f32) -> Self {
        let (step, scale) = Self::size(size);
        Ink { galley: paint.layout(text, font(step), c, width / scale), scale }
    }

    fn size_now(&self) -> Vec2 {
        self.galley.size() * self.scale
    }

    fn draw(self, paint: &Painter, at: Pos2, crisp: bool) {
        let ppp = paint.ctx().pixels_per_point();
        let whole = (at.to_vec2() * ppp).round() / ppp;
        let mut t = egui::epaint::TextShape::new(whole.to_pos2(), self.galley, Color32::PLACEHOLDER);
        if self.scale != 1.0 {
            t.transform(egui::emath::TSTransform::from_scaling(self.scale));
            t.pos = whole.to_pos2();
        }
        let rest = at.to_vec2() - whole;
        if !crisp || self.scale != 1.0 {
            let texel = self.scale / ppp;
            for r in &mut Arc::make_mut(&mut t.galley).rows {
                // Only the text as a whole is put on a pixel; what's inside it stays where it is.
                if !crisp {
                    r.pos += rest;
                }
                // Glyphs are cut out tight, so between pixels their edges would come and go. The atlas
                // keeps a blank texel around each: half of that lets them fade out instead.
                let visuals = &mut Arc::make_mut(&mut r.row).visuals;
                let glyphs = visuals.glyph_vertex_range.clone();
                for q in visuals.mesh.vertices[glyphs].as_chunks_mut::<4>().0 {
                    let mid = q[0].pos + (q[3].pos - q[0].pos) * 0.5;
                    for v in q {
                        let out = vec2((v.pos.x - mid.x).signum(), (v.pos.y - mid.y).signum()) * 0.5;
                        v.pos += out * texel;
                        v.uv += out;
                    }
                }
            }
        }
        paint.add(t);
    }
}

/// The patch as it was last drawn. egui redraws the whole window for every move of the pointer and every
/// letter in the terminal; the patch is only worked out again when something in it is different.
#[derive(Default)]
struct Kept {
    /// What it was made from.
    key: u64,
    /// It was still moving.
    restless: bool,
    /// How full the glyph atlas was. When that drops, egui started a new one and old text points nowhere.
    glyphs: f32,
    shapes: Vec<egui::epaint::ClippedShape>,
}

/// The shader's dither for what egui draws: a pattern per step, which repeats over any area.
struct Dots(Vec<egui::TextureHandle>);

impl Dots {
    fn new(ctx: &egui::Context) -> Self {
        let two = |x: usize, y: usize| 2 * ((x ^ y) & 1) + (y & 1);
        let order = |x: usize, y: usize| 16 * two(x, y) + 4 * two(x >> 1, y >> 1) + two(x >> 2, y >> 2);
        let step = |n: usize| {
            let dots = (0..64).map(|i| if order(i % 8, i / 8) < n { Color32::WHITE } else { Color32::TRANSPARENT }).collect();
            ctx.load_texture(format!("dots-{n}"), egui::ColorImage::new([8, 8], dots), egui::TextureOptions::NEAREST_REPEAT)
        };
        Dots((0..=64).map(step).collect())
    }

    /// Fills `share` of the pixels of `r`.
    fn fill(&self, paint: &Painter, r: Rect, share: f32, c: Color32) {
        let n = (share.clamp(0.0, 1.0) * 64.0).round() as usize;
        if n == 0 {
            return;
        }
        let ppp = paint.ctx().pixels_per_point();
        let tile = (2.0 * ppp).round() * 8.0 / ppp;
        let mut m = egui::Mesh::with_texture(self.0[n].id());
        m.add_rect_with_uv(r, Rect::from_min_max((r.min.to_vec2() / tile).to_pos2(), (r.max.to_vec2() / tile).to_pos2()), c);
        paint.add(m);
    }
}

/// How far a tab reacts around its text.
const TAB_MARGIN: Vec2 = vec2(6.0, 8.0);

/// A word that is a link or a tab, as in the header: grey, white while hovered or chosen, and underlined while chosen.
#[allow(clippy::too_many_arguments)]
fn tab(ui: &mut egui::Ui, paint: &Painter, p: &Palette, at: Pos2, align: Align2, text: &str, on: bool, id: egui::Id) -> egui::Response {
    let g = paint.layout_no_wrap(text.into(), sans(13.0), Color32::PLACEHOLDER);
    let r = align.anchor_size(at, g.size());
    let res = ui.interact(r.expand2(TAB_MARGIN), id, Sense::click());
    res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, text));
    paint.galley_with_override_text_color(r.min, g, if on || res.hovered() { p.fg } else { p.mute });
    if on {
        paint.hline(r.x_range(), r.bottom() + 2.0, Stroke::new(1.0, p.fg));
    }
    res.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// What the cover says while the first read goes on: one word, and after a while the next, like a mentat at work.
const THOUGHTS: [&str; 10] = [
    "Thinking",
    "Computing",
    "Weighing",
    "Plans within plans",
    "Tracing",
    "Deducing",
    "Feints within feints",
    "Projecting",
    "Considering",
    "Calculating",
];
/// How long each word stays, and how long the dither takes to change it.
const THOUGHT: f64 = 2.4;
const SWAP: f64 = 0.36;

/// The word `t` seconds into the first read, how much of it is dithered away (0 to 1), and the seconds until it
/// changes again (0 while the dither moves). A short read only ever says the first word.
fn thinking(t: f64) -> (&'static str, f32, f64) {
    let i = (t / THOUGHT).floor().max(0.0);
    let local = t - i * THOUGHT;
    let half = SWAP / 2.0;
    let word = THOUGHTS[i as usize % THOUGHTS.len()];
    if i > 0.0 && local < half {
        (word, (1.0 - local / half) as f32, 0.0)
    } else if local > THOUGHT - half {
        (word, ((local - (THOUGHT - half)) / half) as f32, 0.0)
    } else {
        (word, 0.0, THOUGHT - half - local)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Cam {
    center: Pos2,
    /// World units per point. Moving this and `center` in step reads as one straight move.
    span: f32,
}

impl Cam {
    fn zoom(self) -> f32 {
        1.0 / self.span
    }
}

/// World to screen.
#[derive(Clone, Copy)]
struct View {
    screen: Rect,
    cam: Cam,
}

impl View {
    fn pos(self, w: Pos2) -> Pos2 {
        self.screen.center() + (w - self.cam.center) / self.cam.span
    }

    fn rect(self, r: Rect) -> Rect {
        Rect::from_min_max(self.pos(r.min), self.pos(r.max))
    }

    fn world(self, s: Pos2) -> Pos2 {
        self.cam.center + (s - self.screen.center()) * self.cam.span
    }
}

#[derive(Clone, Copy, PartialEq, Hash, Debug)]
enum Filter {
    All,
    Emitters,
    /// Routes, requests and outside services.
    Api,
    Errors,
}

impl Filter {
    const ALL: [Filter; 4] = [Filter::All, Filter::Emitters, Filter::Api, Filter::Errors];

    fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Emitters => "Emitters",
            Filter::Api => "API",
            Filter::Errors => "Errors",
        }
    }

    /// The level apart it opens, if it opens one.
    fn level(self) -> Option<&'static str> {
        match self {
            Filter::Emitters => Some(EVENTS),
            Filter::Api => Some(APIS),
            _ => None,
        }
    }

    /// The one kind of cord its level shows.
    fn wire(self) -> Option<Wire> {
        match self {
            Filter::Emitters => Some(Wire::Event),
            Filter::Api => Some(Wire::Api),
            _ => None,
        }
    }

    fn of_level(level: &str) -> Option<Filter> {
        Filter::ALL.into_iter().find(|f| f.level() == Some(level))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Wheel {
    Zoom,
    Code(usize),
    /// The scroll took us to another level, and its tail should do nothing there.
    Spent,
}

pub struct App {
    shared: Shared,
    server: Option<Server>,
    check: Option<String>,
    root: Option<PathBuf>,
    /// The other worktrees of the repository on screen.
    worktrees: Option<crate::worktree::Watch>,
    updates: Option<crate::project::Watch>,
    /// A graph that came in while this project was out of sight.
    fresh: Option<Arc<Graph>>,
    baking: Option<(usize, usize)>,
    /// When the cover first showed the words of the first read.
    thinking_from: Option<f64>,
    /// Everything that was read, and the part of it on show.
    whole: Arc<Graph>,
    graph: Arc<Graph>,
    /// Languages left out, by label.
    hidden: BTreeSet<String>,
    /// Cords turn at right angles instead of curving.
    straight: bool,
    /// Light runs along the cords of whatever the pointer is on.
    flow: bool,
    /// Some of it is in view.
    flowing: bool,
    motion: Motion,
    plan_seen: u64,
    tree: Tree,
    /// The folder on screen.
    level: String,
    scene: Scene,
    /// Where the person left the camera on other levels.
    cams: HashMap<String, Cam>,
    cam: Cam,
    fly: Option<Cam>,
    /// The view still shows everything, so keep it that way as the patch grows.
    fitted: bool,
    /// Where to return to when the open device closes.
    back: Option<Cam>,
    dark: Option<bool>,
    shade: f32,
    filter: Filter,
    selected: Option<usize>,
    open: Option<usize>,
    /// Files the agent pointed at.
    pointed: BTreeSet<usize>,
    follow: bool,
    /// What agents were at work on at the last look; the view follows what is new in it.
    working: BTreeSet<String>,
    /// What this turn of an agent's changed, shown in place of the code until it is over.
    briefs: briefs::Briefs,
    /// Files to follow once the project on screen is read: work seen in it before it was.
    due: Vec<String>,
    /// The level the events level was opened from, to go back to.
    events_from: String,
    /// Work that started in another worktree, to go to once nothing is in your hands.
    waiting: Option<crate::worktree::Work>,
    wheel: Option<(Wheel, f64)>,
    log: Vec<(f64, &'static str, String)>,
    projects: Vec<PathBuf>,
    search: search::Search,
    published: String,
    side: side::Side,
    /// Other projects that are still linked, latest first.
    parked: Vec<side::Desk>,
    size: Vec2,
    probe: Option<Arc<crate::verify::Probe>>,
    dots: Dots,
    kept: Kept,
    hand: hand::Hand,
    drag: Option<hand::Drag>,
    wishes: wish::Wishes,
    /// What's on screen was swapped for something else, which then comes in dot by dot.
    cut: bool,
    cut_at: f64,
    /// A level to go to as soon as there's a frame to do it in.
    going: Option<String>,
    /// How far the map in the corner is in: 0 out of sight, 1 there.
    mini: f32,
    /// The open file fills the window, and this is how it was before.
    focus: Option<focus::Before>,
    /// On a file's level: its functions and the calls between them.
    calls: Option<funcs::Calls>,
    /// The whole project at once, above the top level. `level` stays the level it was opened from.
    map: Option<map::Map>,
    /// The first screen, for someone new: the MCP server, the keys, a project.
    welcome: Option<welcome::Welcome>,
}

/// What the person chose, kept between runs: `cords`, and `hidden` languages per project.
/// Whether the view is being moved, for what only belongs there at rest.
#[derive(Default)]
struct Motion {
    cam: Option<Cam>,
    /// Points that code scrolled this frame.
    code: f32,
    /// Points per second, lagging behind.
    pace: f32,
    moving: bool,
    /// 0 under way, 1 at rest or coming to it.
    calm: f32,
    /// Seconds since anything moved at all.
    rest: f32,
}

impl Motion {
    /// Returns whether it is still changing.
    /// Edges and text may settle on whole pixels.
    fn crisp(&self) -> bool {
        self.rest > 0.25
    }

    fn step(&mut self, cam: Cam, scene: bool, dt: f32) -> bool {
        let was = self.cam.replace(cam).unwrap_or(cam);
        // A zoom moves things by about this much halfway to the edge.
        let shift = (cam.center - was.center).length() / cam.span + (cam.span / was.span).ln().abs() * 400.0 + std::mem::take(&mut self.code);
        self.rest = if scene || shift > 1e-4 { 0.0 } else { self.rest + dt };
        let speed = (shift / dt.max(0.001)).min(6000.0);
        // Speeding up hides, slowing down shows again, and a steady pace leaves it as it is.
        if speed < 10.0 || speed < self.pace * 0.6 {
            self.moving = false;
        } else if speed > self.pace * 1.2 {
            self.moving = true;
        }
        self.pace += (speed - self.pace) * (1.0 - (-dt * 4.0).exp());
        let (want, rate) = if self.moving { (0.0, 16.0) } else { (1.0, 5.0) };
        self.calm += (want - self.calm) * (1.0 - (-dt * rate).exp());
        if (want - self.calm).abs() < 0.01 {
            self.calm = want;
        }
        self.moving || self.calm < 1.0 || !self.crisp()
    }
}

fn settings() -> serde_json::Value {
    if cfg!(test) {
        return json!({});
    }
    std::fs::read_to_string(home().join("settings.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).filter(|s: &serde_json::Value| s.is_object()).unwrap_or(json!({}))
}

fn save_setting(change: impl FnOnce(&mut serde_json::Value)) {
    if cfg!(test) {
        return;
    }
    // Read again first: another window may have saved since.
    let mut s = settings();
    change(&mut s);
    write_whole("settings.json", format!("{s:#}"));
}

/// Writes one of Mentat's own files all at once: two windows, or a crash halfway, never leave half of it.
fn write_whole(name: &str, text: String) {
    let part = format!("{name}.{}.part", std::process::id());
    if std::fs::write(home().join(&part), text).is_ok() && std::fs::rename(home().join(&part), home().join(name)).is_err() {
        let _ = std::fs::remove_file(home().join(&part));
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, dir: Option<PathBuf>, check: Option<String>, terminal: Option<Option<String>>) -> Self {
        cc.egui_ctx.set_fonts(fonts());
        if let Some(rs) = &cc.wgpu_render_state {
            gpu::install(rs);
        }
        // Tests start as someone new: none of the projects of whoever runs them.
        let list = if cfg!(test) { String::new() } else { std::fs::read_to_string(home().join("projects")).unwrap_or_default() };
        let projects: Vec<PathBuf> = list.lines().map(PathBuf::from).filter(|p| p.is_dir()).collect();
        let mut app = App {
            shared: Shared::default(),
            server: None,
            check,
            root: None,
            worktrees: None,
            updates: None,
            fresh: None,
            baking: None,
            thinking_from: None,
            whole: Arc::default(),
            graph: Arc::default(),
            hidden: BTreeSet::new(),
            straight: settings()["cords"] != "splines",
            flow: settings()["flow"] != false,
            flowing: false,
            motion: Motion::default(),
            plan_seen: 0,
            tree: Tree::default(),
            level: String::new(),
            scene: Scene::default(),
            cams: HashMap::new(),
            cam: Cam { center: Pos2::ZERO, span: 1.0 },
            fly: None,
            fitted: true,
            back: None,
            dark: None,
            shade: if cc.egui_ctx.system_theme() == Some(egui::Theme::Light) { 0.0 } else { 1.0 },
            filter: Filter::All,
            selected: None,
            open: None,
            pointed: BTreeSet::new(),
            follow: settings()["follow"] != false,
            working: BTreeSet::new(),
            briefs: Default::default(),
            due: vec![],
            events_from: String::new(),
            waiting: None,
            wheel: None,
            log: vec![],
            projects,
            search: Default::default(),
            published: String::new(),
            side: side::Side::new(terminal.clone().flatten()),
            parked: vec![],
            size: Vec2::ZERO,
            probe: None,
            dots: Dots::new(&cc.egui_ctx),
            kept: Kept::default(),
            hand: Default::default(),
            drag: None,
            wishes: Default::default(),
            cut: false,
            cut_at: f64::MIN,
            going: None,
            mini: 0.0,
            focus: None,
            calls: None,
            map: None,
            welcome: None,
        };
        if terminal.is_some() {
            (app.side.on, app.side.focused) = (true, true);
        }
        // Someone new: no project linked before, and the first screen not yet seen through.
        let first = !cfg!(test) && app.projects.is_empty() && settings()["welcomed"] != true;
        if let Some(d) = dir.or_else(|| app.projects.first().cloned()) {
            app.link(&d, &cc.egui_ctx);
        }
        if first {
            app.welcome = Some(welcome::Welcome::new());
        }
        app
    }

    /// Hands the window over to the checks in `verify.rs`.
    pub fn verify(&mut self, ctx: &egui::Context, own: Option<PathBuf>) {
        let probe = Arc::<crate::verify::Probe>::default();
        self.welcome = None;
        self.side = side::Side::new(Some(crate::verify::CHATTER.into()));
        (self.side.on, self.side.focused) = (false, false);
        self.probe = Some(probe.clone());
        crate::verify::start(probe, ctx.clone(), self.shared.clone(), self.root.clone().unwrap_or_default(), own);
    }

    fn report(&self, ctx: &egui::Context, view: Rect, start: std::time::Instant) {
        let Some(probe) = &self.probe else { return };
        probe.frames.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        probe.frame_us.fetch_add(start.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        let v = View { screen: view, cam: self.cam };
        *probe.seen.lock().unwrap() = crate::verify::Seen {
            baked: self.baking.is_none() && !self.scene.nodes.is_empty(),
            files: self.graph.nodes.len(),
            view,
            devices: self.scene.nodes.iter().filter(|n| n.alive()).map(|n| (v.rect(n.rect), n.folder.is_some())).collect(),
            atlas: ctx.fonts(|f| f.font_image_size()),
        };
    }

    /// Links a project: bakes it once, then follows it. A folder inside a repository links the
    /// repository and opens on that folder.
    fn link(&mut self, dir: &Path, ctx: &egui::Context) {
        let root = root_of(dir);
        let dir = dir.canonicalize().unwrap_or(dir.to_path_buf());
        let level = dir.strip_prefix(&root).map(|l| l.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        self.open_project(root, level, None, ctx);
    }

    /// `at` is the view and the time, when there is a patch to move on already.
    fn open_project(&mut self, root: PathBuf, level: String, at: Option<(Rect, f64)>, ctx: &egui::Context) {
        // One watch serves every worktree of a repository.
        let known = self.worktrees.as_ref().is_some_and(|w| w.list.lock().unwrap().iter().any(|t| t.path == root || t.path.canonicalize().is_ok_and(|p| p == root)));
        if !known {
            let wake = ctx.clone();
            self.worktrees = Some(crate::worktree::watch(&root, move || wake.request_repaint()));
        }
        if self.show_project(Some(root.clone())) {
            match at {
                _ if self.baking.is_some() => self.level = level,
                Some((view, now)) => {
                    // What changed meanwhile first, or a new folder wouldn't be there to go to.
                    self.take_updates(now, view);
                    self.size = Vec2::ZERO;
                    self.goto(&level, view, now);
                }
                None => self.going = Some(level),
            }
            return;
        }
        self.level = level;
        // A worktree is remembered as its project: the main one, whose menu lists them all.
        let project = crate::worktree::main_of(&root).unwrap_or_else(|| root.clone());
        self.projects.retain(|p| *p != project);
        self.projects.insert(0, project);
        self.projects.truncate(12);
        #[cfg(not(test))]
        {
            let list: Vec<_> = self.projects.iter().map(|p| p.to_string_lossy()).collect();
            let _ = std::fs::create_dir_all(home());
            write_whole("projects", list.join("\n"));
        }
        let wake = ctx.clone();
        self.server = link::serve(&root, self.shared.clone(), move || wake.request_repaint());
        let wake = ctx.clone();
        self.updates = Some(watch(&root, self.check.clone(), move || wake.request_repaint()));
        self.hand = hand::Hand::load(&root);
        self.root = Some(root);
        (self.baking, self.thinking_from) = (Some((0, 0)), None);
    }

    fn pick_folder(&mut self, ctx: &egui::Context) {
        if let Some(d) = rfd::FileDialog::new().set_title("Link a project").pick_folder() {
            self.link(&d, ctx);
        }
    }

    fn take_updates(&mut self, now: f64, view: Rect) {
        // What came in while the project was out of sight is old news: whoever wrote it, nobody is thinking it now.
        let catch_up = self.fresh.is_some();
        let mut fresh = self.fresh.take();
        for u in self.updates.iter().flat_map(|r| r.try_iter()) {
            match u {
                // Progress is sent from several threads and can arrive out of order.
                Update::Baking(d, t) if self.baking.is_some() => self.baking = Some((d.max(self.baking.map_or(0, |b| b.0)), t)),
                Update::Baking(..) => {}
                Update::Graph(g) => fresh = Some(g),
            }
        }
        let (version, stale, focus) = {
            let mut s = self.shared.lock();
            let changed = s.plan_version != self.plan_seen;
            (s.plan_version, changed || fresh.is_some(), s.focus.take())
        };
        // An agent that talks to the window is still at its turn, also while no file changes. One that says it is still
        // at work (a mark at work, files left in its plan) and was heard lately keeps the turn on; quiet is for one that says nothing.
        let (heard, saying) = {
            let s = self.shared.lock();
            (s.heard, !s.plan.is_empty() || s.marks.values().any(|m| m.state == MarkState::Working))
        };
        let lately = heard.is_some_and(|t| t.elapsed().as_secs_f64() < briefs::LATELY);
        if let Some(t) = heard {
            self.briefs.stir(now - t.elapsed().as_secs_f64());
        }
        if saying && lately {
            self.briefs.stir(now);
        }
        self.briefs.settle(now);
        if stale && (fresh.is_some() || self.baking.is_none()) {
            let first = self.baking.is_some();
            self.plan_seen = version;
            let before = self.graph.clone();
            if let Some(g) = fresh {
                self.whole = g;
                if first {
                    self.choose_languages();
                }
                self.baking = None;
            }
            self.rebuild(view, now, first);
            let news = if first { vec![] } else { changes(&before, &self.graph) };
            // Before the files that arrived leave the plan: what it said of them is the agent's thought.
            if !catch_up && !news.is_empty() {
                self.briefs.stir(now);
                // A sign of an agent: one in front in the terminal, one that called the link lately, or the file in its plan or marks.
                let agent = lately || self.side.agent().is_some();
                let s = self.shared.lock();
                let said = |p: &str| {
                    let planned = s.plan.get(p);
                    let marked = s.marks.get(p).is_some_and(|m| m.updating || m.state == MarkState::Working);
                    (agent || planned.is_some() || marked).then(|| planned.map(|n| n.note.clone()).unwrap_or_default())
                };
                self.briefs.changed(&before, &self.graph, &news, said);
            }
            self.mark_updates(&before, &news);
            let mut edited = vec![];
            for c in news {
                let (verb, path) = match c {
                    Change::Added(p) => ("new", p),
                    Change::Removed(p) => ("removed", p),
                    Change::Edited(p) => ("edited", p),
                    Change::Broke(p) => ("error", p),
                    Change::Mended(p) => ("mended", p),
                };
                // Whichever device the file is in blinks, on any level.
                if let Some(i) = self.scene.device_of(&path) {
                    self.scene.nodes[i].touched = now;
                }
                if verb == "new" {
                    self.new_file(&path);
                }
                if verb != "removed" {
                    edited.push(path.clone());
                }
                self.log.push((now, verb, path));
            }
            if !edited.is_empty() {
                self.follow_to(&edited, view, now);
            }
        }
        // What an agent starts work on, it said so or it is in its plan: the view goes there before the file changes.
        if self.baking.is_none() {
            let working: BTreeSet<String> = self.shared.lock().marks.iter().filter(|m| m.1.state == MarkState::Working).map(|m| m.0.clone()).collect();
            let new: Vec<String> = working.difference(&self.working).filter(|p| self.graph.nodes.contains_key(*p) || self.tree.is_dir(p.trim_end_matches('/'))).cloned().collect();
            self.working = working;
            if !new.is_empty() {
                self.follow_to(&new, view, now);
            }
        }
        if self.baking.is_none() && !self.due.is_empty() {
            let due: Vec<String> = std::mem::take(&mut self.due).into_iter().filter(|p| self.graph.nodes.contains_key(p)).collect();
            if !due.is_empty() {
                self.follow_to(&due, view, now);
            }
        }
        // Wait for the bake, so a focus sent to a window that just opened still lands.
        if let Some(f) = focus {
            if self.baking.is_some() {
                self.shared.lock().focus = Some(f);
            } else {
                self.focus(f, view, now);
            }
        }
        self.land(now);
        self.log.retain(|l| now - l.0 < 8.0);
    }

    /// With Follow on, to the level of `paths` and the devices they are in, unless a file is open or something is
    /// being dragged: what is in your hands stays there.
    fn follow_to(&mut self, paths: &[String], view: Rect, now: f64) {
        if !self.follow || self.open.is_some() || self.drag.is_some() {
            return;
        }
        // On the level of the file itself, its functions are what you look at.
        if self.calls.is_some() && paths.iter().all(|p| *p == self.level) {
            return;
        }
        self.goto(&self.tree.common(paths), view, now);
        let ids: Vec<usize> = paths.iter().filter_map(|p| self.scene.device_of(p)).collect();
        if !ids.is_empty() {
            self.fly = Some(self.frame_nodes(&ids, view));
            self.fitted = false;
        }
    }

    fn flip_follow(&mut self) {
        self.follow = !self.follow;
        save_setting(|s| s["follow"] = json!(self.follow));
    }

    /// A file that exists and is in the plan with a note is being updated: it says so, as a ghost does, until it is written.
    /// Then it is done, and out of the plan, or it would be marked again.
    fn mark_updates(&self, before: &Graph, news: &[Change]) {
        let mut guard = self.shared.lock();
        let s = &mut *guard;
        // A planned file that arrived is done with the plan: from now on a change to it is an update like any other.
        for c in news {
            if let Change::Added(p) = c {
                s.plan.remove(p);
            }
        }
        let there = |p: &String| before.nodes.contains_key(p) && self.whole.nodes.contains_key(p);
        let planned = |p: &String| s.plan.get(p).is_some_and(|n| !n.note.is_empty() && there(p));
        s.marks.retain(|p, m| !m.is_updating() || planned(p));
        for (path, n) in &s.plan {
            // What the agent marked itself stays as it said.
            if !n.note.is_empty() && there(path) && s.marks.get(path).is_none_or(|m| m.updating) {
                s.marks.insert(path.clone(), link::Mark { state: MarkState::Working, text: n.note.clone(), since: None, updating: true });
            }
        }
        for p in news.iter().filter_map(Change::written) {
            if let Some(m) = s.marks.get_mut(p).filter(|m| m.is_updating()) {
                m.state = MarkState::Done;
                m.since = None;
                s.plan.remove(p);
            }
        }
    }

    /// Puts the graph, the plan and the choice of languages on the patch.
    fn rebuild(&mut self, view: Rect, now: f64, first: bool) {
        let plan = self.plan();
        self.graph = if self.hidden.is_empty() { self.whole.clone() } else { Arc::new(self.whole.without(&self.hidden)) };
        self.tree = Tree::new(self.graph.nodes.keys().chain(plan.keys().filter(|p| !self.graph.nodes.contains_key(*p))));
        // A file's level stays for as long as the file has functions.
        let level = if self.calls.is_some() && self.has_level(&self.level) { self.level.clone() } else { self.tree.settle(&self.level) };
        let moved = level != self.level && !first;
        if moved {
            // The folder on screen is gone.
            self.leave_scene();
        }
        self.level = level;
        if self.map.is_some() {
            // The level comes back when the map is left, and its functions are read then.
            self.relay_map();
            return;
        }
        self.read_calls();
        let intro = if first { Intro::Pour } else if moved { Intro::Still } else { Intro::Live };
        self.sync(now, intro);
        for id in [&mut self.selected, &mut self.open] {
            *id = id.filter(|&i| self.scene.nodes[i].alive());
        }
        self.pointed.retain(|&i| self.scene.nodes[i].alive());
        if first {
            self.cam = self.fit(view);
        } else if self.fitted || moved {
            (self.fly, self.fitted) = (Some(self.fit(view)), true);
        }
    }

    /// The agent's plan, less what wouldn't be shown once written.
    fn plan(&self) -> BTreeMap<String, link::Planned> {
        let mut plan = self.shared.lock().plan.clone();
        plan.retain(|p, _| Lang::of(Path::new(p)).is_none_or(|l| !self.hidden.contains(l.label())));
        plan
    }

    /// Files per language, most first.
    fn languages(&self) -> Vec<(&'static str, usize)> {
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        self.whole.nodes.values().for_each(|n| *count.entry(n.facts.lang.label()).or_default() += 1);
        let mut list: Vec<_> = count.into_iter().collect();
        list.sort_by_key(|l| std::cmp::Reverse(l.1));
        list
    }

    /// As left last time. At first, Rust is left out of projects that are mostly something else: a port
    /// or a native module beside a web project reads as a second project on top of it.
    fn choose_languages(&mut self) {
        let root = self.root.as_ref().map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
        self.hidden = match settings()["hidden"][&root].as_array() {
            Some(list) => list.iter().filter_map(|l| l.as_str()).map(String::from).collect(),
            None => {
                let rust = self.languages().iter().find(|l| l.0 == "Rust").map_or(0, |l| l.1);
                if rust * 2 < self.whole.nodes.len() { BTreeSet::from(["Rust".to_string()]) } else { BTreeSet::new() }
            }
        };
        // Opened on a folder that has nothing else.
        let here = |n: &(&String, &crate::resolve::NodeInfo)| within(&self.level, n.0);
        if self.whole.nodes.iter().filter(here).all(|n| self.hidden.contains(n.1.facts.lang.label())) {
            self.hidden.clear();
        }
    }

    fn toggle_language(&mut self, label: &str, view: Rect, now: f64) {
        if !self.hidden.remove(label) {
            self.hidden.insert(label.into());
        }
        self.rebuild(view, now, false);
        if let Some(root) = &self.root {
            let root = root.to_string_lossy().into_owned();
            save_setting(|s| s["hidden"][root] = json!(self.hidden));
        }
    }

    fn flip_cords(&mut self) {
        self.straight = !self.straight;
        save_setting(|s| s["cords"] = json!(if self.straight { "straight" } else { "splines" }));
    }

    fn flip_flow(&mut self) {
        self.flow = !self.flow;
        save_setting(|s| s["flow"] = json!(self.flow));
    }

    fn focus(&mut self, f: Focus, view: Rect, now: f64) {
        // Pointing at a file that is left out brings its language back, without making that a habit.
        let left_out: Vec<&str> =
            f.paths.iter().filter_map(|p| self.whole.nodes.get(p)).map(|n| n.facts.lang.label()).filter(|l| self.hidden.contains(*l)).collect();
        if !left_out.is_empty() {
            left_out.iter().for_each(|l| _ = self.hidden.remove(*l));
            self.rebuild(view, now, false);
        }
        (self.selected, self.open, self.filter) = (None, None, Filter::All);
        self.pointed.clear();
        match (f.paths.as_slice(), f.line) {
            ([], _) => self.fit_all(view),
            ([dir], _) if self.tree.is_dir(dir) => {
                self.goto(dir, view, now);
                self.fit_all(view);
            }
            ([file], line) => {
                self.reveal(file, view, now);
                if let (Some(line), Some(i)) = (line, self.selected) {
                    self.open_node(i, view);
                    let n = &mut self.scene.nodes[i];
                    let shown = (n.target.height() - HEAD - BODY_PAD * 2.0) / LINE;
                    n.scroll.y = (line as f32 - 1.0 - shown * 0.35).max(0.0) * LINE;
                }
            }
            (files, _) => {
                if !files.iter().all(|f| self.scene.index.contains_key(f)) {
                    self.goto(&self.tree.common(files), view, now);
                }
                self.pointed = files.iter().filter_map(|p| self.scene.device_of(p)).collect();
                let ids: Vec<usize> = self.pointed.iter().copied().collect();
                self.fly = Some(self.frame_nodes(&ids, view));
                self.fitted = false;
            }
        }
    }

    // --- levels -----------------------------------------------------------

    fn leave_scene(&mut self) {
        self.cut = true;
        self.scene = Scene::default();
        (self.selected, self.open, self.back, self.focus) = (None, None, None, None);
        // A scroll that is still rolling was meant for the last level.
        if let Some(w) = &mut self.wheel {
            w.0 = Wheel::Spent;
        }
        self.pointed.clear();
        self.drag = None;
    }

    /// Goes to another folder's level. The camera move is the transition: a level grows out of its
    /// own device, and shrinks back into it.
    fn goto(&mut self, dir: &str, view: Rect, now: f64) {
        let to = if self.has_level(dir) { dir.to_string() } else { self.tree.settle(dir) };
        let from_map = self.map.is_some();
        if to == self.level && !from_map {
            return;
        }
        let screen = View { screen: view, cam: self.cam };
        let as_file = |dir: &str| format!("{dir}/");
        let door = match from_map {
            // Down from the map: the level grows out of its region.
            true => self.map_door(&to, view),
            false => {
                let door = self.tree.device(&self.level, &as_file(&to)).and_then(|d| self.scene.index.get(&d)).or_else(|| self.scene.index.get(&as_file(&to)));
                // A file is its own door.
                let door = door.or_else(|| self.scene.index.get(&to));
                door.map(|&i| screen.rect(self.scene.nodes[i].rect))
            }
        };
        if !from_map {
            self.keep_cam();
        }
        self.map = None;
        let from = std::mem::replace(&mut self.level, to);
        // Emitters is the events level (see `filter()`); out of it, all files show again.
        if events::apart(&self.level) && !events::apart(&from) {
            (self.events_from, self.filter) = (from.clone(), Filter::All);
        }
        let out_of_file = self.calls.is_some();
        self.leave_scene();
        self.read_calls();
        self.sync(now, Intro::Still);

        let kept = self.cams.get(&self.level).copied();
        self.fly = Some(kept.unwrap_or_else(|| self.fit(view)));
        self.fitted = kept.is_none();
        let back = (within(&self.level, &from) && !from_map).then(|| self.tree.device(&self.level, &if out_of_file { from.clone() } else { as_file(&from) })).flatten();
        self.cam = match back.and_then(|d| self.scene.index.get(&d)) {
            Some(&i) => self.show(self.scene.nodes[i].target, view, 100.0, false),
            None => {
                let door = door.unwrap_or(Rect::from_center_size(view.center(), view.size() * 0.6));
                let all = self.scene.bounds().unwrap_or(view);
                let span = (all.width() / door.width()).max(all.height() / door.height());
                Cam { center: all.center() - (door.center() - view.center()) * span, span }
            }
        };
    }

    fn up(&mut self, view: Rect, now: f64) {
        match self.level_up() {
            Some(up) => self.goto(&up, view, now),
            // Above the top level is the map.
            None => self.open_map(view),
        }
    }

    /// Selects a file or folder wherever it is, changing level only if this one doesn't show it.
    fn reveal(&mut self, id: &str, view: Rect, now: f64) {
        self.open = None;
        if !self.scene.index.get(id).is_some_and(|&i| self.scene.nodes[i].alive()) {
            self.goto(parent(id.trim_end_matches('/')), view, now);
        }
        if let Some(i) = self.scene.index.get(id).copied().or_else(|| self.scene.device_of(id)) {
            self.select(i, view);
        }
    }

    /// Zooms by `factor`, with what is under the pointer kept under it.
    fn zoom_at(&mut self, p: Pos2, factor: f32, view: Rect) {
        let at = View { screen: view, cam: self.cam }.world(p);
        self.cam.span = (self.cam.span / factor).clamp(1.0 / 8.0, self.fit(view).span * 1.6);
        self.cam.center = at - (p - view.center()) * self.cam.span;
        (self.fly, self.fitted) = (None, false);
    }

    /// The project's folder name.
    fn project_name(&self) -> String {
        self.root.as_ref().and_then(|r| r.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Remembers where the camera is on this level, to come back to it; a level left as it was fitted is fitted again.
    fn keep_cam(&mut self) {
        match self.fitted || self.open.is_some() {
            true => self.cams.remove(&self.level),
            false => self.cams.insert(self.level.clone(), self.fly.unwrap_or(self.cam)),
        };
    }

    /// A file on its folder's level that has a level of functions under it.
    fn opens_into(&self, n: &Node) -> bool {
        self.calls.is_none() && n.place == Place::Inside && self.has_level(&n.id)
    }

    /// What a double click does: folders and files with functions are entered, the rest is opened.
    fn enter(&mut self, i: usize, view: Rect, now: f64) {
        let n = &self.scene.nodes[i];
        if n.folder.is_some() || self.opens_into(n) {
            let dir = n.path().to_string();
            self.goto(&dir, view, now);
        } else {
            self.open_node(i, view);
        }
    }

    // --- camera -----------------------------------------------------------

    /// The breadcrumb takes a line of its own: it starts at the map.
    fn header(&self) -> f32 {
        HEADER + if self.root.is_some() { 24.0 } else { 0.0 }
    }

    /// Points the patch has to show things in, between the margins.
    fn space(&self, view: Rect, panel: bool) -> Vec2 {
        let side = if panel { PANEL + MARGIN } else { 0.0 };
        vec2(view.width() - MARGIN * 2.0 - side, view.height() - self.header() - FOOTER - 28.0).max(vec2(80.0, 80.0))
    }

    fn show(&self, world: Rect, view: Rect, max_zoom: f32, panel: bool) -> Cam {
        let side = if panel { PANEL + MARGIN } else { 0.0 };
        let room = self.space(view, panel);
        let span = (world.width() / room.x).max(world.height() / room.y).max(1.0 / max_zoom);
        // The middle of the free area, not of the window.
        let off = vec2(side * 0.5, (FOOTER - self.header()) * 0.5);
        Cam { center: world.center() + off * span, span }
    }

    fn fit(&self, view: Rect) -> Cam {
        if let Some(m) = &self.map {
            return self.show(m.land.bounds.expand(24.0), view, 3.0, false);
        }
        let mut all = self.scene.bounds().unwrap_or(Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)));
        // Curved cords that run back up bend over the top row, and the agent's notes hang below the last.
        all = Rect::from_min_max(all.min - vec2(0.0, 24.0), all.max + vec2(0.0, 24.0));
        self.show(all, view, 1.6, false)
    }

    fn fit_all(&mut self, view: Rect) {
        self.fly = Some(self.fit(view));
        self.fitted = true;
    }

    fn frame_nodes(&self, ids: &[usize], view: Rect) -> Cam {
        let r = ids.iter().map(|&i| self.scene.nodes[i].home).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
        self.show(r.expand(50.0), view, 2.2, self.selected.is_some())
    }

    fn neighbours(&self, i: usize) -> BTreeSet<usize> {
        let mut set: BTreeSet<usize> =
            self.scene.cords.values().filter(|c| c.dying.is_none()).filter_map(|c| if c.from == i { Some(c.to) } else { (c.to == i).then_some(c.from) }).collect();
        set.insert(i);
        set
    }

    /// Selects a device and frames it with everything it is wired to.
    fn select(&mut self, i: usize, view: Rect) {
        self.selected = Some(i);
        let near: Vec<usize> = self.neighbours(i).into_iter().collect();
        self.fly = Some(self.frame_nodes(&near, view));
        self.fitted = false;
    }

    fn open_node(&mut self, i: usize, view: Rect) {
        if self.open.is_none() {
            self.back = Some(self.fly.unwrap_or(self.cam));
        }
        (self.selected, self.open) = (Some(i), Some(i));
        self.scene.nodes[i].target = self.reading(i, view);
        self.fly = Some(self.show(self.scene.nodes[i].target, view, 15.0 / FONT, self.focus.is_none()));
        self.fitted = false;
        if self.scene.nodes[i].facts.is_some() {
            self.opened();
        }
    }

    /// An open file grows over its neighbours to as much code as the window can show.
    fn reading(&self, i: usize, view: Rect) -> Rect {
        if self.focused() == Some(i) {
            return self.filling(i, view);
        }
        let n = &self.scene.nodes[i];
        let Some(f) = &n.facts else { return n.home };
        let code = (f.lines.len() + 1) as f32 * LINE + HEAD + BODY_PAD * 2.0;
        let room = (view.height() - self.header() - FOOTER - 28.0) * FONT / 15.0;
        Rect::from_min_size(n.home.min, vec2(WIDTH, n.home.height().max(code.min(room))))
    }

    /// Under the open file.
    fn covered(&self, i: usize) -> bool {
        if let Some(o) = self.focused() {
            return o != i;
        }
        self.open.is_some_and(|o| o != i && self.scene.nodes[o].rect.expand(3.0).intersects(self.scene.nodes[i].rect))
    }

    fn close(&mut self, view: Rect) {
        self.open = None;
        self.fly = Some(self.back.take().unwrap_or_else(|| self.fit(view)));
    }

    // --- input ------------------------------------------------------------

    fn node_at(&self, w: Pos2, now: f64) -> Option<usize> {
        let hit = |&i: &usize| {
            let n = &self.scene.nodes[i];
            n.alive() && now > n.born && n.rect.contains(w)
        };
        self.open.filter(hit).or_else(|| (0..self.scene.nodes.len()).find(hit))
    }

    fn input(&mut self, ui: &mut egui::Ui, view: Rect, now: f64) -> Option<usize> {
        let ctx = ui.ctx().clone();
        let v = View { screen: view, cam: self.cam };
        let r = ui.interact(canvas(view), ui.id().with("patch"), Sense::click_and_drag());
        let pointer = r.hover_pos();
        // In focus there is one file, and all of the patch is it.
        let hover = match self.focused() {
            Some(i) => pointer.map(|_| i),
            None => pointer.and_then(|p| self.node_at(v.world(p), now)),
        };

        let level = self.level.clone();
        let typing = self.search_keys(&ctx, view, now);
        if self.search.list.is_some() {
            if r.clicked() {
                self.search.list = None;
            }
            return None;
        }
        // `hover`, and everything else that counts devices, is about the level it was made on.
        if self.level != level {
            return None;
        }

        if self.focus.is_some() {
        } else if self.dragging(&r, v, now) {
            ctx.set_cursor_icon(if self.framed().is_some() { egui::CursorIcon::Crosshair } else { egui::CursorIcon::Grabbing });
        } else if r.dragged() {
            self.cam.center -= r.drag_delta() * self.cam.span;
            (self.fly, self.fitted) = (None, false);
        }
        if r.double_clicked() {
            match hover {
                // Reading, a double click is about the word.
                Some(i) if self.open == Some(i) => {}
                Some(i) => self.enter(i, view, now),
                None => {
                    self.open = None;
                    self.fit_all(view);
                }
            }
        } else if r.clicked() && ctx.input(|i| i.modifiers.command) && hover.is_some() && hover != self.open && self.listener().is_some() {
            self.selected = hover;
            self.mention(hover.unwrap());
        } else if r.clicked() && ctx.input(|i| i.modifiers.shift) && self.open.is_none() {
            // One more, or one less.
            self.pointed.extend(self.selected.take());
            if let Some(i) = hover
                && !self.pointed.remove(&i)
            {
                self.pointed.insert(i);
            }
        } else if r.clicked() {
            self.selected = hover;
            self.pointed.clear();
            if hover != self.open {
                self.open = None;
            } else if let Some(at) = pointer
                && self.place_caret(v.world(at))
                && ctx.input(|i| i.modifiers.command)
            {
                self.go_to_declaration(view, now);
                return None;
            }
        }

        if self.level != level {
            return None;
        }

        let (scroll, pinch, wheeling) = ctx.input(|i| (i.smooth_scroll_delta(), i.zoom_delta(), i.is_scrolling()));
        if let Some(p) = pointer
            && (scroll != Vec2::ZERO || pinch != 1.0 || wheeling)
        {
            // What a scroll does is settled when it starts, so zooming in never turns into scrolling halfway.
            let latched = self.wheel.filter(|w| now - w.1 < 0.18).map(|w| w.0);
            let mode = latched.unwrap_or(match hover {
                Some(i) if self.focused() == Some(i) => Wheel::Code(i),
                Some(i) if self.scene.nodes[i].facts.is_some() && FONT * self.cam.zoom() >= READABLE && v.world(p).y > self.scene.nodes[i].rect.top() + head(self.cam.zoom()) => Wheel::Code(i),
                _ => Wheel::Zoom,
            });
            self.wheel = Some((mode, now));
            let mut factor = pinch;
            match mode {
                Wheel::Code(i) => {
                    let n = &mut self.scene.nodes[i];
                    let lines = n.facts.as_ref().map_or(0, |f| f.lines.len()) as f32;
                    let cols = n.facts.iter().flat_map(|f| &f.lines).map(|l| l.cols).max().unwrap_or(0) as f32;
                    let room = vec2(n.rect.width() - 24.0, n.rect.height() - HEAD - BODY_PAD * 2.0);
                    let limit = (vec2(cols * FONT * 0.6, lines * LINE) - room).max(Vec2::ZERO);
                    let was = n.scroll;
                    n.scroll = (n.scroll - scroll * self.cam.span).clamp(Vec2::ZERO, limit);
                    self.motion.code = (n.scroll - was).length() / self.cam.span;
                }
                Wheel::Zoom => factor *= (scroll.y * 0.004).exp(),
                Wheel::Spent => factor = 1.0,
            }
            // Zooming far enough into a folder enters it, and far enough out of a level leaves it.
            let door = hover.filter(|&i| {
                factor > 1.0 && self.scene.nodes[i].folder.is_some() && v.rect(self.scene.nodes[i].rect).width() > view.width() * 0.6
            });
            if let Some(i) = door {
                self.enter(i, view, now);
                self.wheel = Some((Wheel::Spent, now));
                return None;
            }
            if factor < 1.0 && self.cam.span >= self.fit(view).span * 1.55 {
                self.up(view, now);
                self.wheel = Some((Wheel::Spent, now));
                return None;
            }
            if factor != 1.0 {
                self.zoom_at(p, factor, view);
            }
        }

        if r.secondary_clicked()
            && let Some(p) = pointer
        {
            self.wish(v.world(p), hover);
        }
        if typing || self.wishes.typing {
            return hover;
        }
        let key = |k| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
        if key(Key::Escape) {
            if self.focus.is_some() {
                self.unfocus();
            } else if self.open.is_some() {
                self.close(view);
            } else if self.selected.take().is_some() {
            } else if !self.pointed.is_empty() || self.filter != Filter::All {
                self.pointed.clear();
                self.filter = Filter::All;
            } else {
                self.up(view, now);
            }
        }
        if key(Key::U) {
            self.up(view, now);
            return None;
        }
        if key(Key::F) {
            self.open = None;
            self.fit_all(view);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter))
        {
            for i in self.selected.map_or(self.pointed.iter().copied().collect(), |i| vec![i]) {
                self.mention(i);
            }
        }
        if key(Key::Enter)
            && let Some(i) = self.selected
        {
            self.enter(i, view, now);
            return None;
        }
        if key(Key::R) {
            self.tidy(view, now);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Z)) {
            self.undo_move(view, now);
        }
        if key(Key::T) {
            self.flip_theme(&ctx);
        }
        if key(Key::C) {
            self.flip_cords();
        }
        if key(Key::A) {
            self.flip_flow();
        }
        if key(Key::L) {
            self.flip_follow();
        }
        self.take_open(&ctx);
        hover
    }

    /// ⌘O, or a folder dropped on the window: another project. True when one was asked for.
    fn take_open(&mut self, ctx: &egui::Context) -> bool {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::O)) {
            self.pick_folder(ctx);
            return true;
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).find(|p| p.is_dir()));
        if let Some(d) = dropped {
            self.link(&d, ctx);
            return true;
        }
        false
    }

    fn is_dark(&self, ctx: &egui::Context) -> bool {
        self.dark.unwrap_or(ctx.system_theme() != Some(egui::Theme::Light))
    }

    fn flip_theme(&mut self, ctx: &egui::Context) {
        self.dark = Some(!self.is_dark(ctx));
    }

    // --- drawing ----------------------------------------------------------

    /// Which devices are in focus, or `None` when all of them are.
    fn lit(&self, hover: Option<usize>) -> Option<HashSet<usize>> {
        if let Some(i) = self.selected {
            return Some(self.neighbours(i).into_iter().collect());
        }
        if !self.pointed.is_empty() {
            return Some(self.pointed.iter().copied().collect());
        }
        let pick = |f: &dyn Fn(&Node) -> bool| Some(self.scene.nodes.iter().enumerate().filter(|n| f(n.1)).map(|n| n.0).collect());
        match self.filter() {
            Filter::Errors => pick(&|n| !n.problems.is_empty()),
            Filter::Emitters => {
                let ends = self.scene.cords.values().filter(|c| c.kind == Wire::Event).flat_map(|c| [c.from, c.to]);
                Some(ends.chain(self.scene.nodes.iter().enumerate().filter(|n| n.1.is_emitter()).map(|n| n.0)).collect())
            }
            Filter::Api => {
                // Also who serves or calls without a cord here: a route no file in the project requests.
                let ends = self.scene.cords.values().filter(|c| c.kind == Wire::Api).flat_map(|c| [c.from, c.to]);
                let speak = |n: &Node| n.facts.as_ref().is_some_and(|f| f.speaks()) || events::service_of(&n.id).is_some();
                Some(ends.chain(self.scene.nodes.iter().enumerate().filter(|n| speak(n.1)).map(|n| n.0)).collect())
            }
            Filter::All => hover.map(|i| self.neighbours(i).into_iter().collect()),
        }
    }

    /// Stands for everything `patch` draws from, apart from time: what changes with time says so itself.
    fn patch_key(&self, ui: &egui::Ui, view: Rect, hover: Option<usize>) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        let mut reals = |r: &[f32]| r.iter().for_each(|x| x.to_bits().hash(&mut h));
        let sides = |r: Rect| [r.min.x, r.min.y, r.max.x, r.max.y];
        reals(&sides(view));
        reals(&[self.cam.center.x, self.cam.center.y, self.cam.span, self.shade, self.motion.calm, ui.ctx().pixels_per_point()]);
        for n in &self.scene.nodes {
            reals(&sides(n.rect));
            reals(&[n.scroll.x, n.scroll.y]);
        }
        (self.scene.version, &self.root, &self.level, hover, self.selected, self.open, &self.pointed, self.filter()).hash(&mut h);
        (self.straight, self.flow, self.motion.crisp(), self.baking.is_some(), self.holding(), self.focus.is_some()).hash(&mut h);
        let hit = |c: &crate::find::Hit| (c.line, c.start, c.end);
        self.search.caret.as_ref().map(hit).hash(&mut h);
        if let Some(b) = &self.search.bar {
            b.at.hash(&mut h);
            b.hits.iter().for_each(|c| hit(c).hash(&mut h));
        }
        for (path, m) in &self.shared.lock().marks {
            (path, m.state.label(), &m.text).hash(&mut h);
        }
        self.plan_seen.hash(&mut h);
        self.briefs.key(ui.input(|i| i.time), &mut h);
        h.finish()
    }

    /// Takes away done marks that were there long enough. True while one is on its way out.
    fn age_marks(&self, ctx: &egui::Context, now: f64) -> bool {
        let mut shared = self.shared.lock();
        shared.marks.retain(|_, m| m.state != MarkState::Done || now - *m.since.get_or_insert(now) < DONE);
        let left = shared.marks.values().filter(|m| m.state == MarkState::Done).filter_map(|m| m.since).map(|t| DONE - (now - t)).fold(f64::MAX, f64::min);
        if left > 1.0 && left <= DONE {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left - 1.0));
        }
        left <= 1.0
    }

    /// Draws the patch, from what was kept of it if that still holds.
    fn show_patch(&mut self, ui: &egui::Ui, view: Rect, hover: Option<usize>, p: &Palette, (now, dt): (f64, f32), stirring: bool) -> bool {
        let layer = ui.layer_id();
        let key = self.patch_key(ui, view, hover);
        let glyphs = ui.fonts(|f| f.font_atlas_fill_ratio());
        let moving = stirring | self.age_marks(ui.ctx(), now) | self.briefs.tick(ui.ctx(), now);
        let afresh = self.probe.as_ref().is_some_and(|p| p.afresh.load(std::sync::atomic::Ordering::Relaxed));
        if !afresh && !moving && !self.kept.restless && key == self.kept.key && glyphs >= self.kept.glyphs {
            ui.ctx().graphics_mut(|g| {
                let list = g.entry(layer);
                for s in &self.kept.shapes {
                    list.add(s.clip_rect, s.shape.clone());
                }
            });
            self.kept.glyphs = glyphs;
            return false;
        }
        let start = std::time::Instant::now();
        let from = ui.ctx().graphics(|g| g.get(layer).map_or(0, |l| l.all_entries().len()));
        let busy = self.patch(ui, view, hover, p, now, dt);
        let shapes = ui.ctx().graphics(|g| g.get(layer).map(|l| l.all_entries().skip(from).cloned().collect())).unwrap_or_default();
        let glyphs = ui.fonts(|f| f.font_atlas_fill_ratio());
        self.kept = Kept { key, restless: busy || moving || self.flowing, glyphs, shapes };
        if let Some(p) = &self.probe {
            p.graph.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            p.graph_us.fetch_add(start.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        }
        busy || moving
    }

    fn patch(&mut self, ui: &egui::Ui, view: Rect, hover: Option<usize>, p: &Palette, now: f64, dt: f32) -> bool {
        let v = View { screen: view, cam: self.cam };
        let z = self.cam.zoom();
        let seen = Rect::from_min_max(v.world(view.min), v.world(view.max)).expand(20.0);
        let lit = self.lit(hover);
        let centre = self.selected.or(hover);
        let k = 1.0 - (-dt * 14.0).exp();
        let mut busy = false;
        let mut toward = |x: &mut f32, on: bool| {
            let t = if on { 1.0 } else { 0.0 };
            *x += (t - *x) * k;
            if (t - *x).abs() < 0.01 { *x = t } else { busy = true }
        };
        for (i, n) in self.scene.nodes.iter_mut().enumerate() {
            toward(&mut n.lit, lit.as_ref().is_none_or(|l| l.contains(&i)));
        }
        // The levels apart show their own cords alone.
        let only = self.filter().wire();
        for c in self.scene.cords.values_mut() {
            let on = match (&lit, centre) {
                (None, _) => true,
                (_, Some(i)) => c.from == i || c.to == i,
                (Some(l), None) => l.contains(&c.from) && l.contains(&c.to) && only.is_none_or(|k| c.kind == k),
            };
            toward(&mut c.lit, on);
            // Nothing gets through a broken cord, or one that is only planned.
            toward(&mut c.flow, self.flow && !c.broken && !c.planned && hover.is_some_and(|i| c.from == i || c.to == i));
            c.moved = (c.moved + c.flow * self.motion.calm * 26.0 * dt) % 10.0;
        }

        let mut frame = Frame::default();
        if self.holding() {
            frame.back = self.grid_dots(seen, z, p.mute);
        }
        // A dense patch needs quieter cords to stay readable from afar.
        let dense = (60.0 / self.scene.cords.len().max(1) as f32).clamp(0.3, 1.0).powf((1.6 - z).clamp(0.0, 1.0));
        let mut cords: Vec<(f32, Wire2)> = vec![];
        // Where a cord back up enters a folder, the file it is for.
        let mut names: Vec<(Pos2, bool, String)> = vec![];
        self.flowing = false;
        for c in self.scene.cords.values() {
            let (a, b) = self.scene.ends(c, now);
            let way = c.way.0;
            let path = [a, pos2(a.x, way.y1), pos2(way.x, way.y1), pos2(way.x, way.y2), pos2(b.x, way.y2), b];
            let reach = if self.straight { Rect::from_points(&path) } else { Rect::from_two_pos(a, b).expand(270.0) };
            if !reach.intersects(seen) || now < c.born || self.focus.is_some() {
                continue;
            }
            let written = ease_out_expo((now - c.born) / WRITE);
            let gone = c.dying.map_or(0.0, |d| ease_out_expo((now - d) / SHRINK));
            let on = lit.is_some() && c.lit > 0.0;
            let strong = if on { c.lit } else { 0.0 };
            // Events and web requests are signals, not imports: they stand out in tone, and march.
            let event = c.kind != Wire::Import;
            let base = if c.broken { p.bad } else { mix(p.cord, p.fg, if event { 0.45 } else { 0.0 }) };
            let quiet = if lit.is_some() { 0.16 + 0.84 * c.lit } else { if event || c.broken { 1.0 } else { dense } };
            // At rest, a cord that is only passing through gives way to the ones that belong here.
            let quiet = if on || event || c.broken || self.straight { quiet } else { quiet * (700.0 / (b - a).length()).clamp(0.22, 1.0).powf((z * 1.4).min(1.0) * ((self.scene.cords.len() as f32 - 60.0) / 200.0).clamp(0.0, 1.0)) };
            // One that goes back up steps aside for the way the level reads, until it is pointed at.
            let back = self.scene.back(c);
            let quiet = if back && !on && !c.broken { quiet * 0.4 } else { quiet };
            // Straight cords share lines, and see-through ones would add up there.
            // Splines cross anywhere, and thin out by letting the ones below through.
            // ast-grep-ignore: no-blended-fades
            let hush = |c: Color32| if self.straight { mix(p.bg, c, quiet) } else { c.gamma_multiply(quiet) };
            if back && self.scene.nodes[c.to].folder.is_some() && gone == 0.0 && written >= 1.0 {
                let first = crate::resolve::file_name(&c.users[0]).to_string();
                let text = if c.users.len() > 1 { format!("{first} +{}", c.users.len() - 1) } else { first };
                // Over the last run into the inlet, on the side it comes from.
                let (at, left) = if self.straight { (pos2(b.x, way.y2), way.x < b.x) } else { (b, true) };
                names.push((at, left, text));
            }
            let light = c.flow * self.motion.calm;
            // Leaves the light something to stand out from.
            let mut color = hush(mix(base, if c.broken { p.bad } else { p.fg }, strong * (0.85 - if event { 0.0 } else { 0.55 * c.flow })));
            // A fresh cord arrives bright and settles.
            let glow = 1.0 - ((now - c.born - WRITE) / 0.8).clamp(0.0, 1.0) as f32;
            if c.lit > 0.5 && self.baking.is_none() && glow > 0.0 {
                color = mix(color, if c.broken { p.bad } else { p.fg }, glow * 0.7);
                busy = true;
            }
            let style = match () {
                _ if c.planned => CordStyle::Dashed,
                _ if c.kind == Wire::Api => CordStyle::Dotted,
                _ if event => CordStyle::Striped,
                _ if light > 0.0 => CordStyle::Flowing,
                _ => CordStyle::Solid,
            };
            // At any zoom: what tells cords apart is their tone and their stripes.
            let width = 1.0;
            let color2 = match style {
                CordStyle::Dashed | CordStyle::Dotted => Color32::TRANSPARENT,
                // How strong the light is, for the shader, which dithers by it.
                // ast-grep-ignore: no-blended-fades
                CordStyle::Flowing => Color32::from_rgba_premultiplied(p.fg.r(), p.fg.g(), p.fg.b(), (light * 255.0) as u8),
                _ => hush(mix(p.bg, p.mute, 0.35)),
            };
            let mut w = Wire2::new(a, b, [gone, written], width, style, color, color2);
            // Stripes march from the emitter to whoever is listening. Lights keep one time, so they're in step on a shared line.
            w.moved = if event { c.moved } else { (now * 64.0 % 160.0) as f32 };
            self.flowing |= light > 0.0;
            let order = strong + c.flow * 0.5 + if event || c.broken { 0.1 } else { 0.0 };
            if !self.straight {
                cords.push((order, w));
                continue;
            }
            let long: f32 = path.windows(2).map(|s| (s[1] - s[0]).length()).sum();
            let (from, to) = (gone * long, written * long);
            let mut along = 0.0;
            // Cords on one line are in step there, so count from the end they have in common.
            let start = if c.merges { -long } else { 0.0 };
            for s in path.windows(2) {
                let (d, len) = (s[1] - s[0], (s[1] - s[0]).length());
                let (t0, t1) = ((from - along).clamp(0.0, len), (to - along).clamp(0.0, len));
                if t1 - t0 > 0.01 {
                    cords.push((order, w.piece(s[0] + d * (t0 / len), s[0] + d * (t1 / len), start + along + t0)));
                }
                along += len;
            }
        }
        cords.sort_by(|a, b| a.0.total_cmp(&b.0));
        frame.wires = cords.into_iter().map(|c| c.1).collect();

        // A mark on a file shows on whatever device holds it here.
        let mut marks: BTreeMap<usize, Vec<(String, link::Mark)>> = BTreeMap::new();
        for (path, m) in &self.shared.lock().marks {
            if let Some(i) = self.scene.device_of(path) {
                marks.entry(i).or_default().push((path.clone(), m.clone()));
            }
        }
        let pitch = LINE * z;
        // Too small for detail, a device has to read as a light tile.
        let far = ((0.42 - z) / 0.3).clamp(0.0, 1.0);
        // What is in a head shrinks with it, once it stops growing.
        let (hd, k) = (head(z), head(z) / HEAD);
        for (i, n) in self.scene.nodes.iter().enumerate() {
            if now < n.born || n.gone(now) || self.covered(i) {
                continue;
            }
            let r = n.drawn(now);
            if !r.intersects(seen) || r.width() < 0.5 {
                continue;
            }
            let s = n.scale(now);
            // Out of focus, or not all here yet: fewer dots, in the same colours.
            let show = (0.28 + 0.72 * n.lit) * s.clamp(0.0, 1.0);
            let fade = |c: Color32| c;
            let bad = !n.problems.is_empty();
            let picked = self.selected == Some(i);
            let mark = marks.get(&i).map(|m| if m.iter().any(|m| m.1.state == MarkState::Working) { MarkState::Working } else { m[0].1.state });
            let flash = 1.0 - ((now - n.touched.max(n.born + GROW * 0.5)) / 1.2).clamp(0.0, 1.0) as f32;
            busy |= flash > 0.0;

            if n.folder.is_some() {
                // A second edge behind the first: there is more in here.
                let mut b = Box2::new(r.translate(Vec2::splat(4.0 * s)), show, fade(mix(p.bg, p.head, 0.5))).stroke(1.0, fade(p.edge));
                b.dash = if n.ghost.is_some() { 1.0 } else { 0.0 };
                frame.front.push(b);
            }
            let visitor = n.place != Place::Inside;
            if n.ghost.is_some() {
                let mut b = Box2::new(r, show, fade(mix(p.bg, p.frame, 0.5))).stroke(1.2, fade(p.mute));
                b.dash = 1.0;
                frame.front.push(b);
            } else if visitor && !bad && mark.is_none() {
                // Not part of this folder: hollow, as a reference to something that lives elsewhere.
                let edge = if self.pointed.contains(&i) || picked { p.fg } else { mix(p.edge, p.mute, 0.5) };
                let mut b = Box2::new(r, show, fade(p.bg)).stroke(if picked || self.pointed.contains(&i) { 1.6 } else { 1.0 }, fade(edge));
                b.head = fade(if picked { p.fg } else { p.bg }).to_array();
                b.split = hd * s;
                frame.front.push(b);
                if flash > 0.0 {
                    frame.front.push(Box2::new(r, flash * show, Color32::TRANSPARENT).stroke(2.0, p.fg));
                }
            } else {
                let (body, head, edge) = if bad { (p.bad_body, p.bad_head, mix(p.bad_head, p.bad, 0.5)) } else { (p.body, p.head, p.edge) };
                let body = mix(body, if bad { p.bad } else { p.mute }, far * 0.55);
                let head = mix(head, if bad { p.bad } else { p.mute }, far * 0.85);
                let edge = mix(edge, body, far);
                let mut b = Box2::new(r, show, fade(body)).stroke(1.0, fade(edge));
                b.head = fade(if picked { if bad { mix(p.bad_head, p.bad, 0.8) } else { p.fg } } else { head }).to_array();
                b.split = hd * s;
                match mark {
                    Some(MarkState::Working) => {
                        b = b.stroke(2.0, fade(p.fg));
                        // It doesn't march: an agent can be at it for an hour, and nothing here is new.
                        b.dash = 1.0;
                    }
                    Some(_) => b = b.stroke(1.8, fade(p.fg)),
                    None if self.pointed.contains(&i) => b = b.stroke(1.8, fade(p.fg)),
                    None if picked => b = b.stroke(1.4, fade(if bad { p.bad } else { p.fg })),
                    None => {}
                }
                frame.front.push(b);
                if flash > 0.0 && mark.is_none() {
                    frame.front.push(Box2::new(r, flash * show, Color32::TRANSPARENT).stroke(2.0, if bad { p.bad } else { p.fg }));
                }
            }

            // Nubs, as on a Max object: cords go in at the top and leave at the bottom.
            if z > 0.28 {
                let nub = |x: f32, y: f32, event: bool| {
                    let c = fade(if event { p.fg } else { p.mute });
                    Box2::new(Rect::from_center_size(pos2(x, y), vec2(if event { 9.0 } else { 7.0 }, 2.6) * s), show, c)
                };
                for (k, &e) in n.inlets.iter().enumerate() {
                    frame.front.push(nub(port(r, k as f32 / (n.inlets.len().max(2) - 1) as f32), r.top(), e));
                }
                for (k, &e) in n.outlets.iter().enumerate() {
                    frame.front.push(nub(port(r, k as f32 / (n.outlets.len().max(2) - 1) as f32), r.bottom(), e));
                }
                // An import that leads nowhere is a cord hanging loose.
                for k in 0..n.loose.min(4) {
                    let top = pos2(r.right() - (14.0 + k as f32 * 9.0) * s, r.top());
                    frame.front.push(Box2::new(Rect::from_min_max(top - vec2(0.6, 15.0 * s), top + vec2(0.6, 0.0)), show, fade(p.bad)));
                    frame.front.push(Box2::new(Rect::from_center_size(top - vec2(0.0, 16.0 * s), Vec2::splat(4.6 * s)), show, fade(p.bad)));
                }
            }
            if n.ghost.is_none() && !(visitor && n.folder.is_none()) && hd * z > 5.0 {
                // The activator light every Live device has. An emitter's has a ring.
                let at = r.min + vec2(11.0 * k, hd * 0.5) * s;
                let on = if picked { p.bg } else if bad { p.bad } else { p.fg };
                let led = |d: f32| Rect::from_center_size(at, Vec2::splat(d * k * s));
                if n.is_emitter() {
                    frame.front.push(Box2::new(led(9.5), show, Color32::TRANSPARENT).stroke(0.9 * z.clamp(0.6, 2.0), fade(on)));
                }
                frame.front.push(Box2::new(led(5.0), show, fade(on)));
            }

            if let Some(f) = &n.folder {
                let rows = ((n.rect.height() - hd - BODY_PAD * 2.0) / TILE.y).round() as usize;
                let at = r.min + vec2(9.0, hd + BODY_PAD + 1.0) * s;
                let ground = body_of(p, bad);
                for (k, t) in f.tiles.iter().take(rows * TILES).enumerate() {
                    let min = at + vec2((k % TILES) as f32 * TILE.x, (k / TILES) as f32 * TILE.y) * s;
                    let c = match t {
                        Tile::Plain(a) => mix(ground, p.mute, if *a { 0.62 } else { 0.42 }),
                        Tile::Emitter => p.fg,
                        Tile::Broken => p.bad,
                        Tile::Ghost => ground,
                    };
                    let mut b = Box2::new(Rect::from_min_size(min, vec2(9.0, 7.0) * s), show, fade(c));
                    if *t == Tile::Ghost {
                        b = b.stroke(1.0, fade(p.mute));
                    }
                    frame.front.push(b);
                }
            }

            // From afar, code is texture: one bar a line.
            if let Some(f) = &n.facts
                && n.place == Place::Inside
                && FONT * z * s < 5.0
                && pitch * s > 1.0
            {
                let ink = fade(mix(body_of(p, bad), p.fg, 0.30 * ((pitch * s - 1.0) / 1.5).clamp(0.0, 1.0)));
                let soft = fade(mix(body_of(p, bad), p.fg, 0.14 * ((pitch * s - 1.0) / 1.5).clamp(0.0, 1.0)));
                let (x0, adv) = (r.left() + 18.0 * s, FONT * 0.6 * s);
                let right = r.right() - 6.0 * s;
                let mut y = r.top() + (hd + BODY_PAD) * s;
                let skip = (n.scroll.y / LINE) as usize;
                for l in f.lines.iter().skip(skip) {
                    if y + LINE * s > r.bottom() - 2.0 * s {
                        break;
                    }
                    let (a, b) = (x0 + l.indent as f32 * adv, (x0 + l.cols as f32 * adv).min(right));
                    if b > a {
                        let c = if l.spans.iter().all(|s| s.2 == Tok::Comment) { soft } else { ink };
                        frame.front.push(Box2::new(Rect::from_min_max(pos2(a, y + 1.0 * s), pos2(b, y + 3.2 * s)), show, c));
                    }
                    y += LINE * s;
                }
            }
        }
        ui.painter().add(gpu::callback(view, frame, self.cam.center, z, ui.ctx().pixels_per_point(), self.motion.crisp()));
        self.labels(ui, v, p, now, seen, &marks);
        let size = 6.5 * z;
        if size > 4.0 {
            let paint = ui.painter();
            for (at, left, text) in names {
                let ink = Ink::line(paint, text, size, mono, p.mute);
                let s = ink.size_now();
                let at = v.pos(at) + vec2(if left { -s.x - 4.0 * z } else { 4.0 * z }, -s.y - 2.0 * z);
                ink.draw(paint, at, self.motion.crisp());
            }
        }
        busy
    }

    fn labels(&self, ui: &egui::Ui, v: View, p: &Palette, now: f64, seen: Rect, marks: &BTreeMap<usize, Vec<(String, link::Mark)>>) {
        let z = v.cam.zoom();
        let paint = ui.painter();
        let crisp = self.motion.crisp();

        for (i, n) in self.scene.nodes.iter().enumerate() {
            let s = n.scale(now);
            if now < n.born || n.gone(now) || !n.drawn(now).intersects(seen) || s < 0.05 || self.covered(i) {
                continue;
            }
            let (r, z) = (v.rect(n.drawn(now)), z * s);
            // The head and what is in it, which stop growing at `TALLEST_HEAD`.
            let hz = z * head(v.cam.zoom()) / HEAD;
            let picked = self.selected == Some(i);
            let dim = 0.28 + 0.72 * n.lit;
            let bad = !n.problems.is_empty();
            // A name stays readable for as long as it roughly fits its device.
            let size = 10.5 * hz;
            if r.width() >= 50.0 {
                let title = size.max(9.0);
                let head = Rect::from_min_size(r.min, vec2(r.width(), HEAD * hz));
                let ink = if n.ghost.is_some() { p.mute } else if picked { p.bg } else if n.place != Place::Inside && n.folder.is_none() { mix(p.mute, p.fg, 0.5) } else { p.fg };
                let faint = if picked { mix(p.fg, p.bg, 0.6) } else { p.mute };
                let mut right = r.right() - 8.0 * hz;
                let visitor = n.place != Place::Inside && n.folder.is_none();
                if visitor && size > 5.0 {
                    // Where it lives, under its name.
                    // On a file's level, where a function lives is a file, not a folder.
                    let dir = format!("{}{}", parent(&n.id), if self.calls.is_some() { "" } else { "/" });
                    let at = pos2(r.left() + 9.0 * hz, head.bottom() + 3.0 * hz);
                    let body = Rect::from_min_max(at, r.max - vec2(8.0, 0.0) * hz).intersect(paint.clip_rect());
                    Ink::line(paint, dir, 7.0 * hz, mono, mix(p.bg, p.mute, dim)).draw(&paint.with_clip_rect(body), at, crisp);
                }
                let service = events::service_of(&n.id);
                let tag = match (&n.facts, &n.folder) {
                    // Close is there instead.
                    _ if visitor || self.focused() == Some(i) => None,
                    // Out of their folders, files say where they are from: the last two of them.
                    // A service says what it is for.
                    _ if service.is_some() => service.map(|s| crate::http::kind_of(s).to_string()),
                    _ if events::apart(&self.level) => {
                        let file = self.real(&n.id);
                        let dir = parent(&file);
                        let short = dir.rsplitn(3, '/').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/");
                        Some(if short.len() < dir.len() { format!("…/{short}/") } else if dir.is_empty() { String::new() } else { format!("{dir}/") })
                    }
                    // The outside services a file calls, before its language: what handles payments shows from afar.
                    (Some(f), _) if !f.services.is_empty() => {
                        let mut names: Vec<&str> = f.services.keys().map(String::as_str).take(2).collect();
                        let more = format!("+{}", f.services.len().saturating_sub(2));
                        if f.services.len() > 2 {
                            names.push(&more);
                        }
                        Some(format!("{} · {} {}", names.join(", "), f.lang.label(), f.lines.len()))
                    }
                    (Some(f), _) => Some(format!("{} {}", f.lang.label(), f.lines.len())),
                    (_, Some(f)) => Some(format!("{} {}{}", f.files, if self.calls.is_some() { "function" } else { "file" }, if f.files == 1 { "" } else { "s" })),
                    _ => None,
                };
                if let Some(t) = tag
                    && size > 6.0
                {
                    let g = Ink::line(paint, t, 7.0 * hz, mono, mix(p.bg, faint, dim));
                    right -= g.size_now().x;
                    let at = pos2(right, head.center().y - g.size_now().y * 0.5);
                    g.draw(paint, at, crisp);
                    right -= 6.0 * hz;
                }
                let x = r.left() + if n.ghost.is_some() || visitor { 9.0 } else { 20.0 } * hz;
                let mid = head.center().y.max(r.top() + title * 0.6);
                let clip = paint.with_clip_rect(Rect::from_min_max(pos2(x, r.top()), pos2(right, head.bottom().max(mid + title * 0.6))).intersect(paint.clip_rect()));
                let g = Ink::line(&clip, self.name(n), title, medium, mix(p.bg, ink, dim));
                let at = pos2(x, mid - g.size_now().y * 0.5);
                g.draw(&clip, at, crisp);
                if let Some(note) = &n.ghost
                    && n.folder.is_none()
                    && size > 5.5
                {
                    let body = Rect::from_min_max(pos2(x, head.bottom()), r.max - vec2(8.0, 4.0) * hz);
                    let g = Ink::wrapped(paint, note.clone(), 8.5 * hz, sans, mix(p.bg, p.mute, dim), body.width());
                    g.draw(&paint.with_clip_rect(body.intersect(paint.clip_rect())), body.min, crisp);
                }
            }
            let mut thinking = false;
            if FONT * z >= 5.0 && n.place == Place::Inside {
                thinking = self.thought(paint, n, (i, r, z), (p, dim), marks.get(&i), now);
            }
            if let Some(m) = marks.get(&i).filter(|_| !thinking) {
                // Readable from any height: this is the agent talking to the person.
                let size = (8.0 * z).clamp(10.0, 13.0);
                let line = |(path, m): &(String, link::Mark)| {
                    let of = if n.folder.is_some() { format!("{}  ", file_name(path)) } else { String::new() };
                    let state = if m.is_updating() { "updating" } else { m.state.label() };
                    format!("{of}{state}  {}", m.text).trim_end().to_string()
                };
                let mut text = m.iter().take(3).map(line).collect::<Vec<_>>().join("\n");
                if m.len() > 3 {
                    text += &format!("\n{} more", m.len() - 3);
                }
                let width = (r.width() * 1.6).clamp(160.0, 360.0);
                let g = Ink::wrapped(paint, text, size, mono, p.bg, width);
                let at = pos2(r.left(), r.bottom() + 6.0 * z.min(1.0));
                let plate = Rect::from_min_size(at, g.size_now() + vec2(12.0, 6.0));
                let left = m.iter().map(|m| m.1.since.map_or(1.0, |t| (DONE - (now - t)).clamp(0.0, 1.0) as f32)).fold(0.0, f32::max);
                // The text is the paper showing through, so it goes with the plate.
                self.dots.fill(paint, plate, left, mix(p.bg, p.fg, dim));
                g.draw(paint, at + vec2(6.0, 3.0), crisp);
            }
            if bad && r.width() > 130.0 && FONT * z < 5.0 && self.filter() == Filter::Errors {
                let t = &n.problems[0].msg;
                Ink::line(paint, t, 10.0, mono, p.bad).draw(paint, pos2(r.left(), r.bottom() + 5.0), crisp);
            }
        }
    }

    /// What a device is called on this level.
    fn name<'a>(&self, n: &'a Node) -> &'a str {
        match n.folder {
            // A skipped folder is part of the name, and one from elsewhere needs its whole path.
            Some(_) if n.place == Place::Inside && !self.level.is_empty() => &n.path()[self.level.len() + 1..],
            Some(_) => n.path(),
            None if events::name_of(&n.id).is_some() => events::name_of(&n.id).unwrap_or(&n.id),
            // A file that is one class: its name says nothing on each of its functions.
            None => match self.calls.as_ref().and_then(|c| c.owner.as_deref()) {
                Some(o) if n.place == Place::Inside => {
                    let name = file_name(&n.id);
                    name.strip_prefix(o).and_then(|r| r.strip_prefix("::").or_else(|| r.strip_prefix('.'))).unwrap_or(name)
                }
                _ => file_name(&n.id),
            },
        }
    }

    /// Where a device's code goes.
    fn body(&self, r: Rect, z: f32) -> Rect {
        Rect::from_min_max(r.min + vec2(0.0, (head(self.cam.zoom()) + BODY_PAD) * z), r.max - vec2(5.0, BODY_PAD * 0.5) * z)
    }

    /// The body of a file's device: its code, or while an agent's turn is on, what the change is about.
    /// True when that is shown, so its mark needn't say it again below.
    fn thought(&self, paint: &Painter, n: &Node, (i, r, z): (usize, Rect, f32), (p, dim): (&Palette, f32), marks: Option<&Vec<(String, link::Mark)>>, now: f64) -> bool {
        // An open file is read: its code, always. So is one nothing is said of.
        if self.open == Some(i) || n.folder.is_some() || (marks.is_none() && self.briefs.is_empty()) {
            self.code(paint, n, (r, z), (p, dim), None);
            return false;
        }
        // On a level apart, the device stands for its file.
        let file = self.real(&n.id);
        let phase = self.briefs.phase(&file, now);
        let thought = self.thinking(&file, marks, &phase);
        let Some((label, note, line)) = thought else {
            let changed = match &phase {
                Some(briefs::Phase::Marked(s)) => Some(&s.brief.lines),
                _ => None,
            };
            self.code(paint, n, (r, z), (p, dim), changed);
            if let Some(briefs::Phase::Revealing(left)) = phase {
                let body = self.body(r, z);
                self.dots.fill(&paint.with_clip_rect(body.intersect(paint.clip_rect())), body, left, body_of(p, !n.problems.is_empty()));
            }
            return false;
        };
        let crisp = self.motion.crisp();
        let body = self.body(r, z);
        let clip = paint.with_clip_rect(body.intersect(paint.clip_rect()));
        let x = r.left() + 20.0 * z;
        let width = body.right() - x - 8.0 * z;
        let mut y = body.top() + 2.0 * z;
        let small = Ink::line(&clip, label, FONT * z * 0.85, mono, mix(p.bg, p.mute, dim));
        let h = small.size_now().y;
        small.draw(&clip, pos2(x, y), crisp);
        y += h + 5.0 * z;
        if !note.is_empty() {
            let g = Ink::wrapped(&clip, note, FONT * z * 1.7, sans, mix(p.bg, p.fg, dim), width);
            let h = g.size_now().y;
            g.draw(&clip, pos2(x, y), crisp);
            y += h + 6.0 * z;
        }
        if !line.is_empty() {
            Ink::wrapped(&clip, line, FONT * z * 1.05, mono, mix(p.bg, p.fg, 0.75 * dim), width).draw(&clip, pos2(x, y), crisp);
        }
        true
    }

    /// What a file's device says in place of its code, if anything: a label, the agent's note, and a line under it.
    fn thinking(&self, file: &str, marks: Option<&Vec<(String, link::Mark)>>, phase: &Option<briefs::Phase>) -> Option<(&'static str, String, String)> {
        let working = marks.and_then(|m| m.iter().find(|m| m.0 == file && m.1.state == MarkState::Working));
        // What the plan says of a file at work, before it is written. The agent's own mark on a planned file is the same
        // thought, until this turn writes the file and the summary takes its place.
        let planned = working.and_then(|(path, m)| {
            let s = self.shared.lock();
            let plan = s.plan.get(path).filter(|p| !p.note.is_empty());
            let written = matches!(phase, Some(briefs::Phase::Summary(_) | briefs::Phase::Revealing(_)));
            if !m.updating && (plan.is_none() || written) {
                return None;
            }
            let functions = plan.filter(|p| !p.functions.is_empty()).map(|p| format!("in {}", crate::brief::few(&p.functions)));
            Some(("updating", plan.map_or_else(|| m.text.clone(), |p| p.note.clone()), functions.unwrap_or_default()))
        });
        match (planned, phase) {
            (Some(t), _) => Some(t),
            (None, Some(briefs::Phase::Summary(s))) => Some(("updated", s.note.clone(), s.brief.text.clone())),
            _ => None,
        }
    }

    fn code(&self, paint: &Painter, n: &Node, (r, z): (Rect, f32), (p, dim): (&Palette, f32), changed: Option<&BTreeSet<usize>>) {
        let crisp = self.motion.crisp();
        let (size, scale) = Ink::size(FONT * z);
        let Some(f) = &n.facts else { return };
        let body = self.body(r, z);
        let clip = paint.with_clip_rect(body.intersect(paint.clip_rect()));
        let pitch = LINE * z;
        let first = (n.scroll.y / LINE) as usize;
        let mut y = body.top() + (first as f32 * LINE - n.scroll.y) * z;
        let ground = body_of(p, !n.problems.is_empty());
        let shade = |c: Color32, a: f32| mix(ground, c, a * dim);
        let gutter = r.left() + 16.0 * z;
        let text_x = r.left() + 20.0 * z;
        let inner = clip.with_clip_rect(Rect::from_min_max(pos2(text_x - 1.0, body.top()), body.max).intersect(clip.clip_rect()));
        for (k, l) in f.lines.iter().enumerate().skip(first) {
            if y > clip.clip_rect().bottom() {
                break;
            }
            if y + pitch > clip.clip_rect().top() {
                let wrong = n.problems.iter().find(|q| q.line == k + 1);
                if wrong.is_some() {
                    clip.rect_filled(Rect::from_min_max(pos2(r.left() + 1.0, y), pos2(r.right() - 1.0, y + pitch)), CornerRadius::ZERO, mix(ground, p.bad, 0.22 * dim));
                }
                let here = self.search.caret.is_some_and(|c| c.line == k) && self.open.is_some_and(|i| self.scene.nodes[i].id == n.id);
                if here && wrong.is_none() {
                    clip.rect_filled(Rect::from_min_max(pos2(r.left() + 1.0, y), pos2(r.right() - 1.0, y + pitch)), CornerRadius::ZERO, mix(ground, p.fg, 0.07));
                }
                if changed.is_some_and(|c| c.contains(&k)) {
                    // Changed in the last turn: a bar in the margin, as an editor has.
                    clip.rect_filled(Rect::from_min_max(pos2(r.left() + 3.0 * z, y), pos2(r.left() + 5.0 * z, y + pitch)), CornerRadius::ZERO, p.fg);
                }
                let number = if here { p.fg } else if wrong.is_some() { p.bad } else { shade(p.mute, 0.55) };
                let g = Ink::line(&clip, f.start + k + 1, FONT * z * 0.8, mono, number);
                // Smaller than the code, on the same baseline.
                let at = pos2(gutter - g.size_now().x, y + g.size_now().y * 0.2);
                g.draw(&clip, at, crisp);
                let mut job = LayoutJob::default();
                for &(a, b, tok) in &l.spans {
                    let color = match tok {
                        Tok::Text => shade(p.fg, 0.78),
                        Tok::Key => shade(p.fg, 1.0),
                        Tok::Str => shade(p.fg, 0.56),
                        Tok::Comment => shade(p.fg, 0.36),
                    };
                    job.append(&l.text[a..b], 0.0, TextFormat::simple(mono(size), color));
                }
                if let Some(q) = wrong {
                    job.append(&format!("    {}", q.msg), 0.0, TextFormat::simple(mono(size), p.bad));
                }
                let g = paint.layout_job(job);
                let left = text_x - n.scroll.x * z;
                if self.open.is_some_and(|i| self.scene.nodes[i].id == n.id) {
                    for (h, here) in self.marks_on(k).filter(|h| h.0.end <= l.text.len()) {
                        let x = |b: usize| left + g.pos_from_cursor(CCursor::new(l.text[..b].chars().count())).left() * scale;
                        let mark = Rect::from_min_max(pos2(x(h.start) - 1.0, y), pos2(x(h.end) + 1.0, y + pitch));
                        inner.rect_filled(mark, CornerRadius::ZERO, mix(ground, p.fg, if here { 0.36 } else { 0.18 }));
                        if here {
                            inner.rect_stroke(mark, CornerRadius::ZERO, Stroke::new(1.0, p.fg), StrokeKind::Inside);
                        }
                    }
                }
                Ink { galley: g, scale }.draw(&inner, pos2(left, y), crisp);
            }
            y += pitch;
        }
        let all = f.lines.len() as f32 * LINE;
        let room = n.rect.height() - HEAD - BODY_PAD * 2.0;
        if all > room + 1.0 {
            let track = Rect::from_min_max(pos2(r.right() - 3.5 * z, body.top()), pos2(r.right() - 2.5 * z, body.bottom()));
            let h = (track.height() * room / all).max(8.0);
            let y = track.top() + (track.height() - h) * (n.scroll.y / (all - room)).clamp(0.0, 1.0);
            paint.rect_filled(Rect::from_min_size(pos2(track.left(), y), vec2(track.width(), h)), CornerRadius::ZERO, shade(p.mute, 0.5));
        }
    }

    fn chrome(&mut self, ui: &mut egui::Ui, view: Rect, hover: Option<usize>, p: &Palette, now: f64) {
        let ctx = ui.ctx().clone();
        let paint = ui.painter().clone();
        let top = Rect::from_min_size(view.min, vec2(view.width(), HEADER));
        let bottom = Rect::from_min_max(pos2(view.left(), view.bottom() - FOOTER), view.max);
        paint.rect_filled(top, CornerRadius::ZERO, p.bg);
        paint.rect_filled(bottom, CornerRadius::ZERO, p.bg);
        let mid = top.center().y;

        let link = |ui: &mut egui::Ui, at: Pos2, align: Align2, text: &str, on: bool| -> egui::Response {
            let id = ui.id().with(("link", text.split(' ').next(), at.x as i32 / 40));
            tab(ui, &paint, p, at, align, text, on, id)
        };

        // Project name, which is also the way to another project.
        let name = Some(self.project_name()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Mentat".into());
        let g = paint.layout_no_wrap(name, medium(13.0), p.fg);
        let r = Rect::from_min_size(pos2(view.left() + MARGIN, mid - g.size().y * 0.5), g.size());
        paint.galley(r.min, g, p.fg);
        let menu = ui.interact(r.expand(8.0), ui.id().with("project"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let mut go = None;
        let mut tree = None;
        egui::Popup::menu(&menu).show(|ui| {
            // This project's worktrees first: one project in focus, and the places it is worked on.
            let trees = self.worktree_list();
            if let Some(main) = trees.first().map(|w| w.path.clone()) {
                for (k, w) in trees.iter().enumerate() {
                    let here = self.root.as_ref() == Some(&w.path);
                    let label = format!("{}{}{}", if k > 0 { "  " } else { "" }, w.short(&main), if w.fresh { "  ■" } else { "" });
                    if ui.add_enabled(!here, egui::Button::new(label)).on_hover_text(w.tip()).clicked() {
                        tree = Some(w.path.clone());
                    }
                }
                ui.separator();
            }
            for d in self.projects.iter().filter(|d| !trees.iter().any(|w| w.path == **d)) {
                if ui.button(d.file_name().unwrap_or_default().to_string_lossy()).on_hover_text(d.to_string_lossy()).clicked() {
                    go = Some(d.clone());
                }
            }
            ui.separator();
            if ui.button("Link a project…").clicked() {
                self.pick_folder(&ctx);
            }
            if ui.button("Welcome and keys").clicked() {
                self.welcome = Some(welcome::Welcome::new());
            }
        });
        if let Some(d) = go {
            self.link(&d, &ctx);
        }
        if let Some(t) = tree {
            self.open_worktree(t, &ctx);
        }

        // Counts are for the whole project, so a fault three levels down still shows up here.
        let files = self.graph.nodes.len();
        let broken = self.graph.nodes.values().filter(|n| !n.problems.is_empty()).count();
        let emitters = self.graph.nodes.values().filter(|n| n.facts.emits_any()).count();
        let api = events::ends(&self.graph, APIS).len();
        let mut x = (view.left() + view.width() * 0.25).max(r.right() + 40.0);
        let counts = [files, emitters, api, broken];
        // API only where there is some: most projects have no web in them.
        for (f, n) in Filter::ALL.into_iter().zip(counts).filter(|f| f.0 != Filter::Api || f.1 > 0) {
            let res = link(ui, pos2(x, mid), Align2::LEFT_CENTER, f.label(), self.filter() == f);
            let count = paint.text(pos2(res.rect.right() - 3.0, mid - 9.0), Align2::LEFT_TOP, n, mono(10.0), if f == Filter::Errors && n > 0 { p.bad } else { p.mute });
            if res.clicked() {
                self.choose_filter(f, view, now);
            }
            x = count.right() + 22.0;
        }
        let right = view.right() - MARGIN;
        // Beside a terminal there may only be room for what has no key worth remembering.
        let tidy = if self.arranged() { 112.0 } else { 0.0 };
        let roomy = right - x > 330.0 + tidy;
        // Languages, which can be left out of the patch.
        let languages = self.languages();
        if languages.len() > 1 {
            x += 26.0;
            for (label, n) in languages {
                let hidden = self.hidden.contains(label);
                let g = paint.layout_no_wrap(label.into(), sans(13.0), Color32::PLACEHOLDER);
                let r = Align2::LEFT_CENTER.anchor_size(pos2(x, mid), g.size());
                if r.right() + 40.0 > right - if roomy { 322.0 + tidy } else { 150.0 + tidy } {
                    break;
                }
                let res = ui.interact(r.expand2(vec2(6.0, 8.0)), ui.id().with(("lang", label)), Sense::click());
                let color = if hidden != res.hovered() { p.mute } else { p.fg };
                paint.galley_with_override_text_color(r.min, g, color);
                if hidden {
                    paint.hline(r.x_range(), mid + 1.0, Stroke::new(1.0, color));
                }
                let count = paint.text(pos2(r.right() + 3.0, mid - 9.0), Align2::LEFT_TOP, n, mono(10.0), p.mute);
                let tip = format!("{} {label} files", if hidden { "Show" } else { "Hide" });
                if res.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                    self.toggle_language(label, view, now);
                }
                x = count.right() + 16.0;
            }
        }
        let dark = self.is_dark(&ctx);
        if link(ui, pos2(right, mid), Align2::RIGHT_CENTER, if dark { "Light" } else { "Dark" }, false).clicked() {
            self.flip_theme(&ctx);
        }
        if link(ui, pos2(right - 52.0, mid), Align2::RIGHT_CENTER, "Fit", false).clicked() {
            self.open = None;
            self.fit_all(view);
        }
        if roomy {
            if link(ui, pos2(right - 90.0, mid), Align2::RIGHT_CENTER, "Follow", self.follow).clicked() {
                self.flip_follow();
            }
            if link(ui, pos2(right - 148.0, mid), Align2::RIGHT_CENTER, if self.straight { "Splines" } else { "Straight" }, false).clicked() {
                self.flip_cords();
            }
            if link(ui, pos2(right - 212.0, mid), Align2::RIGHT_CENTER, "Flow", self.flow).clicked() {
                self.flip_flow();
            }
        }
        if self.arranged() && (roomy || right - 270.0 > x) {
            // Beside a terminal too: a level moved by hand has to have a way back.
            let res = link(ui, pos2(right - if roomy { 328.0 } else { 172.0 }, mid), Align2::RIGHT_CENTER, "Reset layout", false);
            let others = self.hand.levels.len() - 1;
            let tip = match others {
                0 => "This level back to the layout (R). ⌘Z undoes it.".to_string(),
                n => format!("This level back to the layout (R). Shift-click: also the {n} other level{} moved by hand. ⌘Z undoes it.", if n == 1 { "" } else { "s" }),
            };
            if res.on_hover_text(tip).clicked() {
                if ui.input(|i| i.modifiers.shift) { self.tidy_all(view, now) } else { self.tidy(view, now) }
            }
        }
        if link(ui, pos2(right - if roomy { 254.0 } else { 90.0 }, mid), Align2::RIGHT_CENTER, "Terminal", self.side.on).clicked() {
            self.toggle_side();
        }

        // The way back up.
        // The map first, as `None`; on the map, only that.
        let mut trail: Vec<Option<String>> = vec![None];
        if self.map.is_none() {
            trail.extend(self.trail().into_iter().map(Some));
        }
        if self.root.is_some() {
            let (mut x, y) = (view.left() + MARGIN, top.bottom() + 14.0);
            let mut go = None;
            for (k, level) in trail.iter().enumerate() {
                let here = k + 1 == trail.len();
                let text = match (k, level) {
                    (_, None) => "Map".to_string(),
                    (_, Some(level)) if events::apart(level) => Filter::of_level(level).map_or("", Filter::label).to_string(),
                    (1, _) => self.project_name(),
                    (_, Some(level)) => {
                        let above = trail[k - 1].as_deref().unwrap_or_default();
                        level[if above.is_empty() { 0 } else { above.len() + 1 }..].to_string()
                    }
                };
                let g = paint.layout_no_wrap(text.clone(), mono(11.0), Color32::PLACEHOLDER);
                let r = Rect::from_min_size(pos2(x, y - g.size().y * 0.5), g.size());
                paint.rect_filled(r.expand2(vec2(5.0, 3.0)), CornerRadius::ZERO, p.bg);
                let res = ui.interact(r.expand2(vec2(4.0, 6.0)), ui.id().with(("crumb", k)), Sense::click());
                res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, &text));
                paint.galley_with_override_text_color(r.min, g, if here || res.hovered() { p.fg } else { p.mute });
                if !here && res.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    go = Some(level.clone());
                }
                x = r.right();
                if !here {
                    x = paint.text(pos2(x + 8.0, y), Align2::LEFT_CENTER, "/", mono(11.0), p.mute).right() + 8.0;
                }
            }
            // The map is easy to get lost in: the way back is always there, in a box.
            if self.map.is_some() {
                let name = match self.level.as_str() {
                    "" => self.project_name(),
                    l if events::apart(l) => Filter::of_level(l).map_or("", Filter::label).to_string(),
                    l => l.to_string(),
                };
                let text = format!("Back to {name}");
                let word = paint.layout_no_wrap(text.clone(), sans(13.0), Color32::PLACEHOLDER);
                let keys = paint.layout_no_wrap("Esc".into(), mono(11.0), Color32::PLACEHOLDER);
                let inner = Rect::from_min_size(pos2(x + 16.0, y - word.size().y * 0.5), vec2(word.size().x + 10.0 + keys.size().x, word.size().y));
                let r = inner.expand2(vec2(9.0, 5.0));
                let res = ui.interact(r, ui.id().with("off the map"), Sense::click());
                res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &text));
                paint.rect_filled(r, CornerRadius::ZERO, p.bg);
                paint.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, if res.hovered() { p.fg } else { p.mute }), egui::StrokeKind::Inside);
                paint.galley_with_override_text_color(inner.min, word, p.fg);
                paint.galley_with_override_text_color(pos2(inner.right() - keys.size().x, y - keys.size().y * 0.5), keys, p.mute);
                if res.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    go = Some(Some(self.level.clone()));
                }
            }
            match go {
                Some(Some(level)) => self.goto(&level, view, now),
                Some(None) => self.open_map(view),
                None => {}
            }
        }

        // Footer: what's under the pointer, otherwise what the patch is doing.
        let y = bottom.center().y;
        // A click above may have changed the level, and then the index is stale.
        let hover = hover.filter(|&i| i < self.scene.nodes.len());
        let left = match hover.map(|i| &self.scene.nodes[i]) {
            _ if self.map.is_some() => self.map_hint().unwrap_or_default(),
            _ if self.focus.is_some() => "Esc close   ⌘F find   ⌘L line   ⌘F12 structure   ⌘B declaration   Alt F7 usages   F2 next error".into(),
            _ if self.open.is_some() => "⌘⇧F12 focus   ⌘F find   ⌘L line   ⌘F12 structure   ⌘B declaration   Alt F7 usages   F2 next error   Shift Shift files   ⌘ Shift F all files".into(),
            Some(n) if n.folder.is_some() => match n.problems.first() {
                Some(q) => format!("{}   {}", n.path(), q.msg),
                None => format!("{}   double-click to enter", n.path()),
            },
            Some(n) if n.ghost.is_some() => format!("{}   planned", n.id),
            Some(n) => match n.problems.first() {
                Some(q) => format!("{}:{}   {}", self.real(&n.id), n.facts.as_ref().map_or(0, |f| f.start) + q.line, q.msg),
                None => {
                    let lines = n.facts.as_ref().map_or(0, |f| f.lines.len());
                    // The way down to its functions, which nothing else on screen tells of.
                    let funcs = self.graph.nodes.get(&n.id).filter(|_| self.calls.is_none() && n.place == Place::Inside).map_or(0, |g| g.facts.funcs.len());
                    match funcs {
                        0 => format!("{}   {lines} lines", self.real(&n.id)),
                        k => format!("{}   {lines} lines   double-click for its {k} function{}", n.id, if k == 1 { "" } else { "s" }),
                    }
                }
            },
            None if self.pointed.len() > 1 => format!("{} selected", self.pointed.len()),
            None => self.root.as_deref().map(link::shown).unwrap_or_default(),
        };
        let bad = self.open.is_none() && hover.is_some_and(|i| !self.scene.nodes[i].problems.is_empty());
        paint.text(pos2(view.left() + MARGIN, y), Align2::LEFT_CENTER, left, mono(11.0), if bad { p.bad } else { p.mute });
        let here = self.scene.nodes.iter().filter(|n| n.alive()).count();
        let live = if self.server.is_some() { "live" } else { "live, no agent link" };
        // Whose work this is.
        let agent = self.side.agent().map(|a| format!("{a}   ")).unwrap_or_default();
        if self.root.is_some() && self.baking.is_none() {
            let here = match &self.map {
                Some(m) => format!("{} folders", m.land.regions.len() - 1),
                None => format!("{here} on this level"),
            };
            paint.text(pos2(right, y), Align2::RIGHT_CENTER, format!("{agent}{here}   {files} files   {live}"), mono(11.0), p.mute);
        }
        for (k, (t, verb, path)) in self.log.iter().rev().take(5).enumerate() {
            let a = (1.0 - (now - t - 6.0) / 2.0).clamp(0.0, 1.0) as f32;
            let c = if *verb == "error" { p.bad } else { p.fg };
            let r = paint.text(pos2(view.left() + MARGIN, bottom.top() - 8.0 - k as f32 * 17.0), Align2::LEFT_BOTTOM, format!("{verb:<8} {path}"), mono(11.0), c);
            self.dots.fill(&paint, r, 1.0 - a, p.bg);
        }
        // Nothing to draw until the first of them starts to go.
        if let Some(next) = self.log.iter().map(|l| l.0 + 6.0 - now).reduce(f64::min) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(next.max(0.033)));
        }
    }

    fn panel(&mut self, ui: &mut egui::Ui, view: Rect, p: &Palette, now: f64) {
        let Some(i) = self.selected.filter(|_| self.focus.is_none()) else { return };
        let n = &self.scene.nodes[i];
        let (mut go, mut add, mut focus, mut code): (Option<String>, bool, bool, bool) = (None, false, false, false);
        let inside = self.opens_into(n);
        let listener = self.listener();
        let area = Rect::from_min_max(pos2(view.right() - PANEL - MARGIN, view.top() + HEADER + 8.0), pos2(view.right() - MARGIN, view.bottom() - FOOTER - 8.0));
        let link = |ui: &mut egui::Ui, text: &str, to: &str, color: Color32, go: &mut Option<String>| {
            let text = egui::RichText::new(text).font(mono(11.0)).color(color);
            let r = ui.add(egui::Label::new(text).truncate().sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.hovered() {
                ui.painter().hline(r.rect.x_range(), r.rect.bottom(), Stroke::new(1.0, p.mute));
            }
            if r.clicked() {
                *go = Some(to.into());
            }
        };
        let title = |ui: &mut egui::Ui, t: &str, n: usize| {
            ui.add_space(14.0);
            ui.label(egui::RichText::new(format!("{t}  {n}")).font(sans(13.0)).color(p.mute));
        };
        // A few lines under a heading, muted: how a file calls another, or a service.
        let quiet = |ui: &mut egui::Ui, id: egui::Id, lines: &[String]| {
            ui.indent(id, |ui| {
                for l in lines.iter().take(6) {
                    ui.label(egui::RichText::new(l).font(mono(11.0)).color(p.mute));
                }
            });
        };
        // From the whole graph rather than this level's cords, so folders name the files behind each cord.
        let mine = |f: &str| if n.folder.is_some() { within(n.path(), f) } else { f == n.id };
        let wired = |out: bool, kind: Wire| -> BTreeMap<&str, Vec<String>> {
            let mut far: BTreeMap<&str, Vec<String>> = BTreeMap::new();
            let shown = self.calls.as_ref().map_or(&self.graph, |c| &c.graph);
            for ((a, b, k), e) in &shown.edges {
                let (near, other) = if out { (a, b) } else { (b, a) };
                if *k == kind && mine(near) && !mine(other) {
                    far.entry(other).or_default().extend(e.names.iter().cloned());
                }
            }
            far
        };
        egui::Area::new(ui.id().with("panel")).fixed_pos(area.min).order(egui::Order::Middle).show(ui.ctx(), |ui| {
            // An Area offers the height it had last time, which would clip a longer list than the one before.
            ui.set_max_height(area.height());
            let fill = mix(p.bg, p.frame, 0.6);
            egui::Frame::new().fill(fill).stroke(Stroke::new(1.0, p.rule)).corner_radius(0).inner_margin(16).show(ui, |ui| {
                ui.set_width(PANEL - 32.0);
                egui::ScrollArea::vertical().max_height(area.height() - 34.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 3.0);
                    ui.set_width(PANEL - 32.0);
                    let path = self.real(n.path());
                    ui.label(egui::RichText::new(file_name(&path)).font(medium(18.0)).color(p.fg));
                    let dir = parent(&path);
                    if path != n.path() {
                        // Out of its folder: the way to it there.
                        link(ui, &format!("{dir}/"), &path, p.mute, &mut go);
                    } else if !dir.is_empty() {
                        link(ui, dir, &format!("{dir}/"), p.mute, &mut go);
                    }
                    if n.folder.is_some() {
                        ui.add_space(8.0);
                        link(ui, "Enter", &n.id, p.fg, &mut go);
                    }
                    if inside {
                        // A file's functions, and its code as a whole.
                        ui.add_space(8.0);
                        link(ui, "Enter", &format!("{}/", n.id), p.fg, &mut go);
                        let text = egui::RichText::new("Code").font(mono(11.0)).color(p.fg);
                        code = ui.add(egui::Label::new(text).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                    }
                    if n.facts.is_some() {
                        ui.add_space(8.0);
                        let text = egui::RichText::new("Focus").font(mono(11.0)).color(p.fg);
                        focus = ui.add(egui::Label::new(text).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Fill the window with this file (⌘⇧F12). Esc closes it.").clicked();
                    }
                    if let Some(who) = &listener {
                        ui.add_space(8.0);
                        let text = egui::RichText::new(format!("Add to {who}")).font(mono(11.0)).color(p.fg);
                        add = ui.add(egui::Label::new(text).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("⌘Enter, or ⌘-click a file").clicked();
                    }
                    if let Some(note) = &n.ghost {
                        ui.add_space(8.0);
                        ui.label(egui::RichText::new(format!("Planned. {note}")).font(sans(13.0)).color(p.fg));
                    }
                    for q in n.problems.iter().take(12) {
                        ui.add_space(6.0);
                        let text = if n.folder.is_some() { q.msg.clone() } else { format!("{}:  {}", q.line, q.msg) };
                        ui.label(egui::RichText::new(text).font(mono(11.0)).color(p.bad));
                    }
                    // One block per event, with its listeners under it.
                    let heard = wired(true, Wire::Event);
                    let mut events: BTreeSet<String> = n.facts.as_ref().map(|f| f.emits.clone()).unwrap_or_default();
                    events.extend(heard.values().flatten().cloned());
                    if !events.is_empty() {
                        title(ui, "Emits", events.len());
                    }
                    for e in &events {
                        ui.label(egui::RichText::new(e).font(medium(13.0)).color(p.fg));
                        let ears: Vec<&str> = heard.iter().filter(|h| h.1.contains(e)).map(|h| *h.0).collect();
                        ui.indent(e, |ui| {
                            if ears.is_empty() {
                                ui.label(egui::RichText::new("no listeners found").font(mono(11.0)).color(p.mute));
                            }
                            ears.iter().for_each(|h| link(ui, &self.real(h), h, p.fg, &mut go));
                        });
                    }
                    for (t, out, kind) in [("Listens to", false, Wire::Event), ("Used by", true, Wire::Import), ("Uses", false, Wire::Import)] {
                        let list = wired(out, kind);
                        if !list.is_empty() {
                            title(ui, t, list.len());
                            list.keys().for_each(|h| link(ui, &self.real(h), h, p.fg, &mut go));
                        }
                    }
                    // The web: the routes it serves, who calls them or it, what it calls, and the outside services it uses.
                    let file = n.facts.as_ref().filter(|_| n.folder.is_none());
                    let routes = file.map_or(&[][..], |f| &f.routes);
                    if !routes.is_empty() {
                        title(ui, "Serves", routes.len());
                        for r in routes {
                            ui.label(egui::RichText::new(r.label()).font(mono(11.0)).color(p.fg));
                        }
                    }
                    for (t, out) in [("Called by", true), ("Calls", false)] {
                        let mut list = wired(out, Wire::Api);
                        // Services have their own list below.
                        list.retain(|h, _| events::service_of(h).is_none());
                        if !list.is_empty() {
                            title(ui, t, list.len());
                            for (h, names) in &list {
                                link(ui, &self.real(h), h, p.fg, &mut go);
                                quiet(ui, egui::Id::new((t, h)), names);
                            }
                        }
                    }
                    let services = file.map(|f| &f.services).filter(|s| !s.is_empty());
                    if let Some(services) = services {
                        title(ui, "Services", services.len());
                        for (name, how) in services {
                            ui.label(egui::RichText::new(crate::http::service_line(name)).font(medium(13.0)).color(p.fg));
                            quiet(ui, egui::Id::new(name), how);
                        }
                    }
                });
            });
        });
        if add {
            self.mention(i);
        }
        if focus {
            self.toggle_focus(view);
        }
        if code {
            self.open_node(i, view);
        }
        match go {
            Some(dir) if dir.ends_with('/') => self.goto(dir.trim_end_matches('/'), view, now),
            Some(file) => self.reveal(&file, view, now),
            None => {}
        }
    }

    /// Nothing linked yet, or the first read is still going. Returns how long until the cover moves again (0: now).
    fn cover(&mut self, ui: &mut egui::Ui, view: Rect, p: &Palette, now: f64) -> Option<f64> {
        let ctx = ui.ctx().clone();
        let paint = ui.painter().clone();
        let at = pos2(view.left() + MARGIN, view.center().y - 60.0);
        if self.baking.is_none() {
            self.thinking_from = None;
        }
        if let Some((done, total)) = self.baking {
            let (word, share, next) = thinking(now - *self.thinking_from.get_or_insert(now));
            let r = paint.text(at, Align2::LEFT_TOP, word, medium(56.0), p.fg);
            if share > 0.0 {
                self.dots.fill(&paint, Rect::from_min_max(r.min - vec2(4.0, 4.0), pos2(view.right(), r.max.y + 4.0)), share, p.bg);
            }
            let line = if total > 0 { format!("{done} of {total} files") } else { "Looking for files".into() };
            paint.text(pos2(at.x + 3.0, r.bottom() + 8.0), Align2::LEFT_TOP, line, mono(11.0), p.mute);
            let w = (view.width() - MARGIN * 2.0) * done as f32 / total.max(1) as f32;
            paint.hline(at.x..=at.x + w, r.bottom() + 36.0, Stroke::new(1.0, p.fg));
            return Some(next);
        }
        let empty = self.root.is_some();
        let waiting = self.side.agent().filter(|_| !empty).map(String::from);
        let big = if empty { "No code here" } else if waiting.is_some() { "No project yet" } else { "Link a project" };
        let g = paint.layout_no_wrap(big.into(), medium(56.0), p.fg);
        let r = Rect::from_min_size(at, g.size());
        paint.galley(at, g, p.fg);
        let res = ui.interact(r, ui.id().with("cover"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        paint.text(pos2(at.x + 3.0, r.bottom() + 8.0), Align2::LEFT_TOP, waiting.map_or("Click to choose a folder, or drop one here".into(), |a| format!("It appears when {a} starts on one. Click to choose another")), mono(11.0), p.mute);
        if res.clicked() {
            self.pick_folder(&ctx);
        }
        None
    }

    /// Tells the agent's side what the person is looking at.
    fn publish(&mut self) {
        let at = |i: Option<usize>| i.map(|i| self.scene.nodes[i].path());
        let lines = self.open.map(|i| {
            let n = &self.scene.nodes[i];
            let first = (n.scroll.y / LINE) as usize + 1;
            [first, first + ((n.rect.height() - HEAD) / LINE) as usize]
        });
        let filter = match self.filter() {
            Filter::All => "all",
            Filter::Emitters => "emitters",
            Filter::Api => "api",
            Filter::Errors => "errors",
        };
        let key = format!("{} {:?} {:?} {lines:?} {filter} {:?} {:p}", self.level, at(self.selected), at(self.open), self.hidden, Arc::as_ptr(&self.whole));
        if key != self.published {
            let checks: serde_json::Map<_, _> = self
                .whole
                .checks
                .iter()
                .map(|(p, q)| (p.clone(), q.iter().map(|q| json!({ "line": q.line, "msg": q.msg })).collect::<Vec<_>>().into()))
                .collect();
            let view = json!({ "level": self.level, "selected": at(self.selected), "reading": at(self.open), "lines": lines, "filter": filter, "hidden": self.hidden, "checks": checks });
            self.shared.lock().view = view;
            self.published = key;
        }
    }
}

fn body_of(p: &Palette, bad: bool) -> Color32 {
    if bad { p.bad_body } else { p.body }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        // egui lets its glyph atlas grow to this square before it starts over, in memory twice and on the GPU
        // once, and zooming keeps adding sizes. At the 8192 a GPU offers that is 750 MB.
        raw.max_texture_side = Some(raw.max_texture_side.unwrap_or(GLYPHS).min(GLYPHS));
        if let Some(p) = &self.probe {
            p.hook(raw);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let start = std::time::Instant::now();
        let ctx = ui.ctx().clone();
        let all = ctx.content_rect();
        let (now, dt) = ctx.input(|i| (i.time, i.stable_dt.min(0.05)));
        let view = self.side_input(ui, all);
        self.step_parked();
        self.take_updates(now, view);
        self.take_work(view, now, &ctx);
        if let Some(level) = self.going.take() {
            self.goto(&level, view, now);
        }
        if self.size != view.size() {
            // Beside a terminal, or in a window of another size.
            if self.fitted && self.size != Vec2::ZERO && self.baking.is_none() && self.open.is_none() {
                (self.cam, self.fly) = (self.fit(view), None);
            }
            self.refocus(view);
            self.size = view.size();
        }

        let want = if self.is_dark(&ctx) { 1.0 } else { 0.0 };
        self.shade += (want - self.shade) * (1.0 - (-dt * 6.0).exp());
        let mut busy = (want - self.shade).abs() > 0.002;
        if !busy {
            self.shade = want;
        }
        let p = Palette::at(self.shade);
        let mut visuals = if want > 0.5 { egui::Visuals::dark() } else { egui::Visuals::light() };
        visuals.override_text_color = Some(p.fg);
        for w in [&mut visuals.widgets.noninteractive, &mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active, &mut visuals.widgets.open] {
            w.corner_radius = CornerRadius::ZERO;
        }
        (visuals.window_corner_radius, visuals.menu_corner_radius) = (CornerRadius::ZERO, CornerRadius::ZERO);
        (visuals.window_shadow, visuals.popup_shadow) = (egui::Shadow::NONE, egui::Shadow::NONE);
        visuals.window_fill = p.bg;
        visuals.panel_fill = p.bg;
        visuals.window_stroke = Stroke::new(1.0, p.rule);
        visuals.text_cursor.stroke = Stroke::new(1.5, p.fg);
        visuals.selection.bg_fill = mix(p.bg, p.fg, 0.25);
        visuals.selection.stroke = Stroke::new(1.0, p.fg);
        ctx.set_visuals(visuals);
        ui.painter().rect(all, CornerRadius::ZERO, p.bg, Stroke::NONE, StrokeKind::Inside);
        let whole_clip = ui.clip_rect();
        ui.set_clip_rect(view);

        // Whatever closed the file ended focus too.
        if self.open.is_none() {
            self.focus = None;
        }
        for i in 0..self.scene.nodes.len() {
            self.scene.nodes[i].target = if self.open == Some(i) { self.reading(i, view) } else { self.scene.nodes[i].home };
        }
        let before = self.open.or(self.selected).map(|i| self.scene.nodes[i].rect.min);
        let stirring = self.scene.step(dt, now);
        busy |= stirring;
        if let (Some(a), Some(i), None) = (before, self.open.or(self.selected), self.fly) {
            // When the patch makes room for a new file, what you're reading stays put.
            self.cam.center += self.scene.nodes[i].rect.min - a;
        }
        let level = self.level.clone();
        // Indices don't survive a change of level.
        let hover = match (self.welcome.is_some(), self.map.is_some()) {
            (true, _) => None,
            (_, true) => {
                busy |= self.map_input(ui, view, now, dt);
                None
            }
            _ => self.input(ui, view, now).filter(|_| level == self.level),
        };
        if let Some(t) = self.fly {
            let k = 1.0 - (-dt * 7.0).exp();
            self.cam.center += (t.center - self.cam.center) * k;
            self.cam.span += (t.span - self.cam.span) * k;
            if (t.center - self.cam.center).length() < 0.3 * t.span && (t.span - self.cam.span).abs() < 0.002 * t.span {
                (self.cam, self.fly) = (t, None);
            }
            busy = true;
        }
        busy |= self.motion.step(self.cam, stirring, dt);
        if hover.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        if self.welcome.is_some() {
            self.welcome_ui(ui, view, &p);
        } else if self.map.is_some() {
            self.map_draw(ui, view, &p);
        } else if self.scene.nodes.iter().any(|n| !n.gone(now)) {
            busy |= self.show_patch(ui, view, hover, &p, (now, dt), stirring);
        } else if let Some(wait) = self.cover(ui, view, &p, now) {
            if wait <= 0.0 {
                busy = true;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
            }
        }
        if std::mem::take(&mut self.cut) {
            self.cut_at = now;
        }
        let shown = ((now - self.cut_at) / REVEAL) as f32;
        if shown < 1.0 {
            self.dots.fill(ui.painter(), view, 1.0 - shown * shown * (3.0 - 2.0 * shown), p.bg);
            busy = true;
        }
        if let Some(f) = self.framed() {
            let r = View { screen: view, cam: self.cam }.rect(f);
            self.dots.fill(ui.painter(), r, 0.125, p.fg);
            ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, p.fg), StrokeKind::Inside);
        }
        busy |= self.show_wishes(ui, view, &p, (now, dt));
        busy |= self.minimap(ui, view, &p, dt);
        self.focus_ui(ui, view, &p);
        self.chrome(ui, view, hover, &p, now);
        self.panel(ui, view, &p, now);
        self.search_ui(ui, view, &p, now);
        ui.set_clip_rect(whole_clip);
        self.side_ui(ui, all, view, &p);
        self.publish();
        self.report(&ctx, view, start);
        if busy {
            // The one place that asks for the next frame, while something moves.
            // ast-grep-ignore: no-repaint
            ctx.request_repaint();
        } else if self.flowing && ctx.input(|i| i.viewport().visible()) != Some(false) {
            ctx.request_repaint_after(FLOW);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn thinking_words() {
        assert_eq!(super::thinking(0.0), ("Thinking", 0.0, super::THOUGHT - super::SWAP / 2.0));
        let (w, share, next) = super::thinking(super::THOUGHT - 0.05);
        assert!(w == "Thinking" && share > 0.5 && next == 0.0, "the first word dithers away");
        let (w, share, _) = super::thinking(super::THOUGHT + 0.05);
        assert!(w == "Computing" && share > 0.5, "the next comes out of the dither");
        assert_eq!(super::thinking(super::THOUGHT * 3.0 + 1.0).0, "Plans within plans");
        assert_eq!(super::thinking(super::THOUGHT * 10.0 + 1.0).0, "Thinking", "and round again");
    }

    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::time::{Duration, Instant};

    const SIZE: Vec2 = vec2(1480.0, 920.0);

    /// A test window as the real one draws: kittest's predictable texture filtering clamps, so the 8x8 dither would not repeat.
    fn builder() -> egui_kittest::HarnessBuilder<App> {
        let render = eframe::egui_wgpu::RendererOptions { predictable_texture_filtering: false, ..eframe::egui_wgpu::RendererOptions::PREDICTABLE };
        Harness::builder().with_size(SIZE).with_pixels_per_point(2.0).with_step_dt(1.0 / 60.0).with_render_options(render)
    }

    fn window(dir: &Path) -> Harness<'static, App> {
        let dir = dir.to_path_buf();
        // Follow would take the view away from what most tests look at; `follows_work` turns it on.
        builder().wgpu().build_eframe(move |cc| {
            let mut a = App::new(cc, Some(dir), None, None);
            a.follow = false;
            a
        })
    }

    fn shot(h: &mut Harness<'_, App>, name: &str) -> image::RgbaImage {
        let img = h.render().expect("render");
        if let Ok(dir) = std::env::var("MENTAT_PNG") {
            img.save(format!("{dir}/{name}.png")).unwrap();
        }
        img
    }

    /// The pointer to `p`, then `times` clicks there, then time to settle.
    fn click(h: &mut Harness<'_, App>, p: Pos2, times: usize) {
        h.event(egui::Event::PointerMoved(p));
        h.step();
        for _ in 0..times {
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
            }
            h.step();
        }
        h.run_steps(90);
    }

    #[test]
    fn thinking_cover() {
        let dir = std::env::temp_dir().join(format!("mentat-thinking-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut h = window(&dir);
        until(&mut h, "bake", |a| a.baking.is_none());
        h.run_steps(90);
        let now = h.ctx.input(|i| i.time);
        // A long first read, three words in: still, then halfway through a swap.
        let a = h.state_mut();
        (a.baking, a.thinking_from) = (Some((3, 10)), Some(now - THOUGHT * 3.0 - 1.0));
        h.step();
        let still = shot(&mut h, "thinking");
        h.state_mut().thinking_from = Some(h.ctx.input(|i| i.time) - THOUGHT * 4.0 + SWAP / 4.0 + 1.0 / 60.0);
        h.step();
        let swap = shot(&mut h, "thinking-swap");
        let ink = |img: &image::RgbaImage| img.pixels().filter(|p| p.0[0] > 128).count();
        // Halfway: the word keeps some of its pixels, not all and not none.
        assert!(ink(&swap) < ink(&still) && ink(&swap) > ink(&still) / 4, "{} of {}", ink(&swap), ink(&still));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn welcome_first() {
        // A true first start: no project given and none from before.
        let mut h = builder().wgpu().build_eframe(|cc| {
            let mut a = App::new(cc, None, None, None);
            a.welcome = Some(welcome::Welcome::new());
            a
        });
        h.run_steps(60);
        shot(&mut h, "welcome-first");
        // Each agent has its own way in; Pi reads a file.
        h.get_by_label("Pi").click();
        h.run_steps(3);
        shot(&mut h, "welcome-pi");
        let _ = h.get_by_label("Load your first project");
    }

    #[test]
    fn welcome() {
        let dir = std::env::temp_dir().join(format!("mentat-welcome-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.js"), "export const a = 1;\n").unwrap();
        let mut h = window(&dir);
        h.state_mut().welcome = Some(welcome::Welcome::new());
        until(&mut h, "bake", |a| a.baking.is_none());
        h.run_steps(30);
        // It has the keys and the pointer: U does not go up to the map behind it.
        h.key_press(Key::U);
        h.run_steps(5);
        assert!(h.state().map.is_none() && h.state().welcome.is_some());
        let _ = h.get_by_label("Copy");
        shot(&mut h, "welcome");
        let name = format!("Open {}", dir.file_name().unwrap().to_string_lossy());
        h.get_by_label(&name).click();
        h.run_steps(60);
        assert!(h.state().welcome.is_none());
        assert!(h.state().scene.nodes.iter().any(|n| n.alive()), "the project shows once it is gone");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Steps frames until `ok`, with real time passing for the watcher thread.
    fn until(h: &mut Harness<'_, App>, what: &str, ok: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !ok(h.state()) {
            assert!(start.elapsed() < Duration::from_secs(15), "never saw: {what}");
            std::thread::sleep(Duration::from_millis(5));
            h.step();
        }
    }

    fn broken(a: &App, p: &str) -> bool {
        a.scene.get(p).is_some_and(|n| !n.problems.is_empty())
    }

    /// An agent's turn: what it will change, what it changed, and the code again once it is over.
    #[test]
    fn thought_patterns() {
        let dir = std::env::temp_dir().join(format!("mentat-thought-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let write = |p: &str, s: &str| std::fs::write(dir.join(p), s).unwrap();
        let items = "export function load(url) {\n  return fetch(url).then((r) => r.json());\n}\n\nexport function draw(items, el) {\n  el.textContent = items.join(', ');\n}\n";
        write("src/items.js", items);
        write("src/main.js", "import { load, draw } from './items.js';\n\nload('/data.json').then((d) => draw(d, document.body));\n");
        let mut h = window(&dir);
        until(&mut h, "bake", |a| a.baking.is_none() && a.scene.get("src/items.js").is_some());
        // A save with no sign of an agent (none in the terminal, none on the link, no plan): code, as it is.
        write("src/main.js", "import { load, draw } from './items.js';\n\n// mine\nload('/data.json').then((d) => draw(d, document.body));\n");
        until(&mut h, "the person's save", |a| a.whole.nodes.get("src/main.js").is_some_and(|n| n.facts.lines.len() == 4));
        h.run_steps(10);
        assert!(!h.state().briefs.has("src/main.js"), "a person's own save is no agent's thought");
        let s = h.state().shared.clone();
        s.apply(&json!({ "do": "focus", "paths": ["src/items.js"] }));
        h.run_steps(150);

        // Before: what the agent said it will do, in place of the code.
        s.apply(&json!({ "do": "plan", "nodes": [{ "path": "src/items.js", "note": "Sorts the items by name before they are drawn", "functions": ["draw", "byName"] }] }));
        h.run_steps(60);
        shot(&mut h, "thought-planned");
        let says = |h: &Harness<'_, App>| {
            let a = h.state();
            let marks: BTreeMap<String, Vec<(String, link::Mark)>> = [(String::new(), a.shared.lock().marks.clone().into_iter().collect())].into();
            let phase = a.briefs.phase("src/items.js", h.ctx.input(|i| i.time));
            a.thinking("src/items.js", marks.get(""), &phase).map(|t| (t.0, t.1, t.2))
        };
        let planned = Some(("updating", "Sorts the items by name before they are drawn".to_string(), "in draw(), byName()".to_string()));
        assert_eq!(says(&h), planned);
        // The agent marks the file itself: still what its plan says of it.
        s.apply(&json!({ "do": "mark", "path": "src/items.js", "state": "working", "text": "sorting" }));
        h.run_steps(5);
        assert_eq!(says(&h), planned);

        // After: what it did, through the rest of the turn.
        write("src/items.js", &items.replace("  el.textContent = items.join(', ');", "  el.textContent = items.sort(byName).join(', ');").replace("export function draw", "function byName(a, b) {\n  return a.name.localeCompare(b.name);\n}\n\nexport function draw"));
        until(&mut h, "the summary", |a| a.briefs.has("src/items.js"));
        h.run_steps(60);
        let Some(briefs::Phase::Summary(b)) = h.state().briefs.phase("src/items.js", h.ctx.input(|i| i.time)) else { panic!() };
        assert_eq!((b.note.as_str(), b.brief.text.as_str()), ("Sorts the items by name before they are drawn", "new byName() · changed draw() · +5 −1"));
        assert_eq!(says(&h).map(|t| t.0), Some("updated"), "written: what it did, though its own mark is still at work");
        shot(&mut h, "thought-summary");

        // Quiet for a while: the turn is over, and the code comes back with the changed lines marked.
        let now = h.ctx.input(|i| i.time);
        h.state_mut().briefs.over_in(now, 0.1);
        h.run_steps(20);
        assert!(matches!(h.state().briefs.phase("src/items.js", h.ctx.input(|i| i.time)), Some(briefs::Phase::Revealing(_))));
        shot(&mut h, "thought-revealing");
        h.run_steps(60);
        assert!(matches!(h.state().briefs.phase("src/items.js", h.ctx.input(|i| i.time)), Some(briefs::Phase::Marked(_))));
        shot(&mut h, "thought-marked");

        // A new file from the plan: its note goes with it, though it left the plan as it was written.
        s.apply(&json!({ "do": "plan", "nodes": [{ "path": "src/sort.js", "note": "Orders by name" }] }));
        h.run_steps(10);
        write("src/sort.js", "export function byName(a, b) {\n  return a.name.localeCompare(b.name);\n}\n");
        until(&mut h, "the new file's summary", |a| a.briefs.has("src/sort.js"));
        let Some(briefs::Phase::Summary(b)) = h.state().briefs.phase("src/sort.js", h.ctx.input(|i| i.time)) else { panic!() };
        assert_eq!((b.note.as_str(), b.brief.text.as_str()), ("Orders by name", "new byName() · +3 −0"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The whole loop as a person would see it, on a small project that changes underneath.
    #[test]
    fn a_living_project() {
        let dir = std::env::temp_dir().join(format!("mentat-app-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src/ui")).unwrap();
        let write = |p: &str, s: &str| std::fs::write(dir.join(p), s).unwrap();
        write("src/bus.js", "// One emitter for the whole app.\nexport class Bus {\n  emit(name, data) {\n    this.map.get(name)?.forEach((f) => f(data));\n  }\n}\n\nexport const bus = new Bus();\n");
        write("src/loader.js", "import { bus } from './bus.js';\n\nexport async function load(url) {\n  const r = await fetch(url);\n  bus.emit('loaded', await r.json());\n}\n");
        write("src/ui/panel.js", "import { bus } from '../bus.js';\n\nexport function panel(el) {\n  bus.on('loaded', (d) => {\n    el.textContent = `${d.length} items`;\n  });\n}\n");
        write("src/ui/list.js", "import { bus } from '../bus.js';\n\nexport const list = [];\nbus.on('loaded', (d) => list.push(...d));\n");
        write("src/main.js", "import { load } from './loader.js';\nimport { panel } from './ui/panel.js';\nimport { list } from './ui/list.js';\n\npanel(document.body);\nload('/data.json').then(() => console.log(list));\n");
        let mut h = window(&dir);
        until(&mut h, "bake", |a| a.scene.nodes.len() == 4);
        assert_eq!(h.state().level, "src", "a folder that only holds one folder is skipped");
        h.run_steps(170);
        shot(&mut h, "small-overview");
        let goto = |h: &mut Harness<'_, App>, level: &str| {
            h.state().shared.apply(&json!({ "do": "focus", "paths": [level] }));
            h.run_steps(150);
            assert_eq!(h.state().level, level);
        };
        goto(&mut h, "src/ui");
        shot(&mut h, "small-level");

        let loader = h.state().scene.index["src/loader.js"];
        let heard = h.state().scene.cords.values().filter(|c| c.from == loader && c.kind == Wire::Event).count();
        assert_eq!(heard, 2, "both listeners are wired to the emitter, which is on the level above");
        assert_eq!(h.state().scene.nodes[loader].place, Place::Above);

        // The agent plans a file, works on another, and points at them.
        let s = h.state().shared.clone();
        s.apply(&json!({ "do": "plan", "nodes": [{ "path": "src/ui/chart.js", "note": "Draws the loaded items as bars", "uses": ["src/ui/list.js"], "listens": [{ "to": "src/loader.js", "event": "loaded" }] }] }));
        s.apply(&json!({ "do": "mark", "path": "src/main.js", "state": "working", "text": "mounting the chart" }));
        until(&mut h, "ghost", |a| a.scene.get("src/ui/chart.js").is_some_and(|n| n.ghost.is_some()));
        h.run_steps(120);
        shot(&mut h, "small-plan");

        // The planned file arrives: the ghost turns solid in place, and grows real cords.
        write("src/ui/chart.js", "import { list } from './list.js';\nimport { bus } from '../bus.js';\n\nexport function chart(ctx) {\n  bus.on('loaded', () => {\n    list.forEach((v, i) => ctx.fillRect(i * 8, 0, 6, v));\n  });\n}\n");
        until(&mut h, "solid", |a| a.scene.get("src/ui/chart.js").is_some_and(|n| n.ghost.is_none()));
        assert_eq!(h.state().scene.cords.values().filter(|c| c.planned && c.dying.is_none()).count(), 0, "the plan is fulfilled");
        h.run_steps(60);

        // A file that exists, planned with a note, says it is being updated until it is written.
        s.apply(&json!({ "do": "plan", "nodes": [{ "path": "src/ui/list.js", "note": "Sorts the items first" }] }));
        let updating = |a: &App| a.shared.lock().marks.get("src/ui/list.js").map(|m| (m.updating, m.state, m.text.clone()));
        until(&mut h, "updating", |a| updating(a).is_some_and(|m| m.0 && m.1 == MarkState::Working && m.2.contains("Sorts")));
        assert!(h.state().scene.get("src/ui/list.js").is_some_and(|n| n.ghost.is_none()), "itself, not a ghost");
        h.run_steps(60);
        shot(&mut h, "small-updating");
        let had = std::fs::read_to_string(dir.join("src/ui/list.js")).unwrap();
        write("src/ui/list.js", &format!("{had}// sorted\n"));
        until(&mut h, "updated", |a| updating(a).is_some_and(|m| m.1 == MarkState::Done));
        assert!(!h.state().shared.lock().plan.contains_key("src/ui/list.js"), "out of the plan, so it isn't marked again");
        h.run_steps(60);

        // An unplanned file scales in, caught halfway.
        write("src/ui/legend.js", "import { chart } from './chart.js';\nexport const legend = () => chart;\n");
        until(&mut h, "new file", |a| a.scene.get("src/ui/legend.js").is_some());
        h.run_steps(5);
        let grown = h.state().scene.get("src/ui/legend.js").unwrap();
        let now = h.ctx.input(|i| i.time);
        assert!((0.05..0.98).contains(&grown.scale(now)), "mid-growth, at {}", grown.scale(now));
        shot(&mut h, "small-growing");
        h.run_steps(120);

        // A break turns it and only it red, then mending clears it. The folder above shows it too.
        write("src/ui/legend.js", "import { chrat } from './chart.js';\nimport './gone.js';\nexport const legend = () => chrat;\n");
        until(&mut h, "break", |a| broken(a, "src/ui/legend.js"));
        assert!(!broken(h.state(), "src/ui/chart.js"));
        h.run_steps(120);
        shot(&mut h, "small-broken");
        goto(&mut h, "src");
        assert!(broken(h.state(), "src/ui/") && !broken(h.state(), "src/loader.js"));
        shot(&mut h, "small-broken-above");
        s.apply(&json!({ "do": "focus", "paths": ["src/ui/legend.js"], "line": 1 }));
        h.run_steps(200);
        shot(&mut h, "small-open");
        assert_eq!(s.apply(&json!({ "do": "look" }))["view"]["reading"], "src/ui/legend.js");
        write("src/ui/legend.js", "import { chart } from './chart.js';\nexport const legend = () => chart;\n");
        until(&mut h, "mended", |a| !broken(a, "src/ui/legend.js"));

        h.key_press(Key::Escape);
        h.run_steps(2);
        h.key_press(Key::T);
        s.apply(&json!({ "do": "focus", "paths": ["src/loader.js"] }));
        h.run_steps(150);
        shot(&mut h, "small-emitter-light");

        goto(&mut h, "src/ui");
        std::fs::remove_file(dir.join("src/ui/legend.js")).unwrap();
        until(&mut h, "removal", |a| a.scene.get("src/ui/legend.js").is_some_and(|n| !n.alive()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Mouse paths: double click opens, scroll reads the code, Escape returns, scrolling out zooms.
    #[test]
    fn hands() {
        let dir = std::env::temp_dir().join(format!("mentat-hands-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lib/deep")).unwrap();
        std::fs::create_dir_all(dir.join("lib/many")).unwrap();
        for i in 0..14 {
            std::fs::write(dir.join(format!("lib/many/f{i}.js")), "export const line = 'of code';\n".repeat(150)).unwrap();
        }
        std::fs::write(dir.join("lib/c.js"), "import '../a.js';\n").unwrap();
        std::fs::write(dir.join("lib/deep/d.js"), "import '../c.js';\n").unwrap();
        std::fs::write(dir.join("a.js"), "export const a = 1;\n".to_string() + &"// line\n".repeat(200)).unwrap();
        std::fs::write(dir.join("b.js"), "import { a } from './a.js';\n").unwrap();
        let mut h = window(&dir);
        until(&mut h, "bake", |a| a.scene.nodes.len() == 3);
        h.run_steps(150);
        let at = |a: &App, p: &str| View { screen: Rect::from_min_size(Pos2::ZERO, SIZE), cam: a.cam }.pos(a.scene.get(p).unwrap().rect.center());
        let pos = at(h.state(), "a.js");
        let double = |h: &mut Harness<'_, App>, pos: Pos2| {
            for _ in 0..2 {
                h.drag_at(pos);
                h.step();
                h.drop_at(pos);
                h.step();
            }
            h.run_steps(120);
        };
        double(&mut h, pos);
        let i = h.state().scene.index["a.js"];
        assert_eq!(h.state().open, Some(i));
        let wheel = |h: &mut Harness<'_, App>, p: Pos2, y: f32| {
            h.hover_at(p);
            h.step();
            h.event(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, y), phase: egui::TouchPhase::Move, modifiers: Default::default() });
            h.run_steps(40);
        };
        let span = h.state().cam.span;
        let pos = at(h.state(), "a.js");
        wheel(&mut h, pos, -300.0);
        assert!(h.state().scene.nodes[i].scroll.y > 0.0, "scrolling over open code reads on");
        assert_eq!(h.state().cam.span, span);
        h.key_press(Key::Escape);
        h.run_steps(150);
        assert_eq!(h.state().open, None);
        let span = h.state().cam.span;
        wheel(&mut h, pos2(40.0, 800.0), 200.0);
        assert!(h.state().cam.span < span, "scrolling on the patch zooms in");

        // Folders are entered instead, by hand or by zooming right in, and left the same ways.
        h.key_press(Key::F);
        h.run_steps(150);
        let pos = at(h.state(), "lib/");
        double(&mut h, pos);
        assert_eq!(h.state().level, "lib");
        assert_eq!(h.state().scene.get("a.js").unwrap().place, Place::Above, "what the folder uses comes along");
        h.key_press(Key::Escape);
        h.run_steps(150);
        assert_eq!(h.state().level, "");
        for _ in 0..8 {
            if h.state().level.is_empty() {
                let pos = at(h.state(), "lib/");
                wheel(&mut h, pos, 120.0);
            }
        }
        assert_eq!(h.state().level, "lib", "zooming in enters, and the same scroll goes no further");
        h.run_steps(150);
        for _ in 0..3 {
            wheel(&mut h, pos2(60.0, 800.0), -150.0);
        }
        assert_eq!(h.state().level, "", "zooming out leaves");

        // On a full level devices are short, so an open file grows to the window, and shrinks back.
        h.run_steps(150);
        h.state().shared.apply(&json!({ "do": "focus", "paths": ["lib/many/f3.js"] }));
        h.run_steps(150);
        let height = |a: &App| a.scene.get("lib/many/f3.js").unwrap().rect.height();
        let small = height(h.state());
        h.state().shared.apply(&json!({ "do": "focus", "paths": ["lib/many/f3.js"], "line": 60 }));
        h.run_steps(150);
        shot(&mut h, "long-open");
        assert!(height(h.state()) > small * 1.5);
        h.key_press(Key::Escape);
        h.run_steps(150);
        assert!((height(h.state()) - small).abs() < 0.5);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// One sketch of a repository: the whole of it is read, and only the sketch is shown.
    #[test]
    fn one_sketch() {
        let dir = std::env::temp_dir().join(format!("mentat-sketch-{}", std::process::id()));
        for d in [".git", "src", "examples/sea", "examples/sky"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for (f, text) in [
            ("src/gpu.js", "export const gpu = 1;"),
            ("src/unused.js", "export const no = 1;"),
            ("examples/sea/sea.js", "import { gpu } from '../../src/gpu.js';\nexport const sea = gpu;"),
            ("examples/sky/sky.js", "import { gpu } from '../../src/gpu.js';"),
            ("main.js", "import './examples/sea/sea.js';"),
        ] {
            std::fs::write(dir.join(f), text).unwrap();
        }
        let mut h = window(&dir.join("examples/sea"));
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        let a = h.state();
        assert_eq!((a.level.as_str(), a.graph.nodes.len()), ("examples/sea", 5));
        let ids: BTreeSet<&str> = a.scene.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, BTreeSet::from(["examples/sea/sea.js", "main.js", "src/gpu.js"]));
        // The folder goes, and the view goes up to what's left.
        std::fs::remove_dir_all(dir.join("examples/sea")).unwrap();
        until(&mut h, "the level above", |a| a.level == "examples/sky");
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A web project with some Rust in it: the Rust stays out until it's asked for.
    #[test]
    fn languages() {
        let dir = std::env::temp_dir().join(format!("mentat-lang-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("rust")).unwrap();
        for (f, text) in [
            ("a.js", "export const a = 1;"),
            ("b.js", "import { a } from './a.js';"),
            ("cube.wgsl", "// shader"),
            ("rust/lib.rs", "const C: &str = include_str!(\"../cube.wgsl\");"),
        ] {
            std::fs::write(dir.join(f), text).unwrap();
        }
        let mut h = window(&dir);
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        let alive = |a: &App| a.scene.nodes.iter().filter(|n| n.alive()).count();
        assert_eq!((alive(h.state()), h.state().whole.nodes.len()), (3, 4));
        // The agent points at it.
        h.state().shared.apply(&json!({ "do": "focus", "paths": ["rust/lib.rs"] }));
        h.run_steps(60);
        assert_eq!((h.state().level.as_str(), h.state().hidden.len()), ("rust", 0));
        assert_eq!(h.state().scene.get("cube.wgsl").unwrap().place, Place::Above);
        h.state_mut().toggle_language("Rust", Rect::from_min_size(Pos2::ZERO, SIZE), 0.0);
        assert_eq!((h.state().level.as_str(), alive(h.state())), ("", 3), "a level that has nothing left gives way");
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// IntelliJ's keys, pressed as a person would.
    #[test]
    fn shortcuts() {
        use egui::Modifiers as M;
        let dir = std::env::temp_dir().join(format!("mentat-keys-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        let mesh = format!("{}export class BoxMesh {{\n  draw(pass) {{\n  }}\n}}\n", "// filler line\n".repeat(80));
        for (f, text) in [
            ("lib/BoxMesh.js", mesh.as_str()),
            ("lib/index.js", "export { BoxMesh } from './BoxMesh.js';"),
            ("main.js", "import { BoxMesh } from './lib/index.js';\nconst box = new BoxMesh();\nbox.draw();\nimport './gone.js';\n"),
            ("other.js", "// nothing about boxes\n"),
        ] {
            std::fs::write(dir.join(f), text).unwrap();
        }
        let mut h = window(&dir);
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        h.run_steps(120);
        let reading = |h: &Harness<'_, App>| h.state().open.map(|i| h.state().scene.nodes[i].id.clone()).unwrap_or_default();
        let caret = |h: &Harness<'_, App>| h.state().search.caret.map(|c| c.line + 1);
        let press = |h: &mut Harness<'_, App>, m: M, k: Key| {
            h.key_press_modifiers(m, k);
            h.run_steps(3);
        };
        let write = |h: &mut Harness<'_, App>, t: &str| {
            h.event(egui::Event::Text(t.into()));
            h.run_steps(3);
        };
        // ⇧⇧, then camel humps.
        for _ in 0..2 {
            for shift in [true, false] {
                h.event(egui::Event::ModifiersChanged(if shift { M::SHIFT } else { M::NONE }));
                h.event(egui::Event::Key { key: Key::ShiftLeft, physical_key: None, pressed: shift, repeat: false, modifiers: M::NONE });
                h.run_steps(3);
            }
        }
        assert!(h.state().search.list.is_some(), "shift twice");
        write(&mut h, "mj");
        press(&mut h, M::NONE, Key::Enter);
        h.run_steps(120);
        assert_eq!(reading(&h), "main.js");

        // ⌘F in the block. Letters go to the field rather than being commands.
        press(&mut h, M::COMMAND, Key::F);
        write(&mut h, "box");
        press(&mut h, M::NONE, Key::T);
        assert_eq!(h.state().search.bar.as_ref().unwrap().hits.len(), 4);
        assert_eq!(caret(&h), Some(1));
        for _ in 0..2 {
            press(&mut h, M::NONE, Key::Enter);
        }
        assert_eq!(caret(&h), Some(2));
        press(&mut h, M::COMMAND | M::SHIFT, Key::G);
        press(&mut h, M::COMMAND, Key::G);
        press(&mut h, M::COMMAND, Key::G);
        shot(&mut h, "find-in-file");
        assert_eq!(h.state().search.bar.as_ref().unwrap().at, 3);
        press(&mut h, M::NONE, Key::Escape);
        assert!(h.state().search.bar.is_none() && h.state().open.is_some(), "Esc closes the bar first");

        // ⌘B goes through the file that passes the name on, and ⌘⌥← comes back.
        h.state_mut().search.caret = Some(crate::find::Hit { line: 1, start: 16, end: 23 });
        press(&mut h, M::COMMAND, Key::B);
        h.run_steps(120);
        assert_eq!((reading(&h).as_str(), caret(&h)), ("lib/BoxMesh.js", Some(81)));
        shot(&mut h, "declaration");
        press(&mut h, M::COMMAND, Key::F12);
        assert!(h.state().search.list.is_some());
        shot(&mut h, "structure");
        press(&mut h, M::NONE, Key::Escape);
        press(&mut h, M::COMMAND | M::ALT, Key::ArrowLeft);
        h.run_steps(120);
        assert_eq!(reading(&h), "main.js");
        press(&mut h, M::COMMAND | M::ALT, Key::ArrowRight);
        h.run_steps(120);
        assert_eq!(reading(&h), "lib/BoxMesh.js");

        // On a declaration, ⌘B lists what uses it.
        h.state_mut().search.caret = Some(crate::find::Hit { line: 80, start: 13, end: 20 });
        press(&mut h, M::COMMAND, Key::B);
        shot(&mut h, "usages");
        press(&mut h, M::NONE, Key::Escape);

        // ⌘L, F2, ⌘E.
        press(&mut h, M::COMMAND, Key::L);
        write(&mut h, "40");
        press(&mut h, M::NONE, Key::Enter);
        assert_eq!(caret(&h), Some(40));
        press(&mut h, M::COMMAND, Key::E);
        press(&mut h, M::NONE, Key::Enter);
        h.run_steps(120);
        assert_eq!(reading(&h), "main.js", "the last file before this one");
        press(&mut h, M::NONE, Key::F2);
        assert_eq!(caret(&h), Some(4));

        // ⌘⇧F everywhere, and ⌘F on a folder only in there.
        press(&mut h, M::COMMAND | M::SHIFT, Key::F);
        write(&mut h, "boxmesh");
        shot(&mut h, "find-in-files");
        press(&mut h, M::NONE, Key::Escape);
        press(&mut h, M::NONE, Key::Escape);
        h.run_steps(60);
        press(&mut h, M::NONE, Key::U);
        h.run_steps(60);
        let lib = h.state().scene.index["lib/"];
        h.state_mut().selected = Some(lib);
        press(&mut h, M::COMMAND, Key::F);
        write(&mut h, "filler");
        shot(&mut h, "find-in-folder");
        press(&mut h, M::NONE, Key::ArrowDown);
        press(&mut h, M::NONE, Key::Enter);
        h.run_steps(120);
        assert_eq!((reading(&h).as_str(), caret(&h)), ("lib/BoxMesh.js", Some(2)));
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Thirty sketches, each smaller than the level that lists them.
    fn sketches(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mentat-{name}-{}", std::process::id()));
        for i in 0..30 {
            let d = dir.join(format!("examples/s{i:02}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("a.js"), format!("import {{ gpu }} from '../../gpu.js';\nexport const a{i} = gpu;\n{}", "// line\n".repeat(60))).unwrap();
            std::fs::write(d.join("b.js"), format!("import {{ a{i} }} from './a.js';\nbus.emit('e{i}');")).unwrap();
        }
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("gpu.js"), "export const gpu = 1;").unwrap();
        std::fs::write(dir.join("main.js"), "import './examples/s00/b.js';\nimport './gone.js';").unwrap();
        dir
    }

    fn roll(h: &Harness<'_, App>, y: f32) {
        let delta = vec2(0.0, y);
        h.event(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, phase: egui::TouchPhase::Move, modifiers: Default::default() });
    }

    /// Light leaves the file that provides, and runs to the one that uses it.
    #[test]
    fn flow() {
        let dir = std::env::temp_dir().join(format!("mentat-flow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("gives.js"), "export const a = 1;").unwrap();
        std::fs::write(dir.join("takes.js"), "import { a } from './gives.js';").unwrap();
        let mut h = window(&dir);
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        h.run_steps(200);
        for straight in [true, false] {
            // Stretched, so there's a length of cord to watch.
            let a = h.state_mut();
            a.straight = straight;
            let (from, to) = (a.scene.index["gives.js"], a.scene.index["takes.js"]);
            a.scene.nodes[to].home = a.scene.nodes[from].home.translate(vec2(0.0, a.scene.nodes[from].home.height() + 240.0));
            h.run_steps(120);
            h.state_mut().fit_all(Rect::from_min_size(Pos2::ZERO, SIZE));
            h.event(egui::Event::PointerMoved(pos2(60.0, 600.0)));
            h.run_steps(120);
            assert!(!h.state().flowing, "nothing runs until the pointer is on a file");
            let a = h.state();
            let v = View { screen: Rect::from_min_size(Pos2::ZERO, SIZE), cam: a.cam };
            let on = v.pos(a.scene.nodes[to].rect.center());
            h.event(egui::Event::PointerMoved(on));
            h.run_steps(60);
            let a = h.state();
            let c = a.scene.cords.values().next().unwrap();
            let (top, bottom) = a.scene.ends(c, f64::MAX);
            let (top, bottom) = (v.pos(top), v.pos(bottom));
            assert!(bottom.y - top.y > 170.0 && (top.x - bottom.x).abs() < 1.0, "{top:?} {bottom:?}");
            // The row where the light's sharp front is, in pixels from the outlet.
            let front = |h: &mut Harness<'_, App>| {
                let img = h.render().unwrap();
                let lum = |y: u32| (0..5).map(|k| img.get_pixel((top.x * 2.0) as u32 - 2 + k, y)[0]).max().unwrap() as i32;
                let (y0, y1) = (top.y as u32 * 2 + 16, bottom.y as u32 * 2 - 16);
                // The last lit row with a stretch of plain cord after it; the tail's dots have more of them close by.
                let lit = |y: u32| lum(y) > 200;
                let best = (y0..y1 - 60).rfind(|&y| lit(y) && !(y + 1..y + 60).any(lit)).unwrap_or(y0);
                (best - y0, lum(best) - lum(best + 3))
            };
            let mut went = vec![];
            for _ in 0..6 {
                let (a, step) = (front(&mut h), 4);
                h.run_steps(step);
                let b = front(&mut h);
                assert!(a.1 > 60 && b.1 > 60, "there is one to see: {a:?} {b:?}");
                // It may have found another one, a whole number of gaps away.
                went.push((b.0 as i32 - a.0 as i32).rem_euclid(320));
            }
            assert!(went.iter().all(|d| (6..=11).contains(d)), "down, at 64 points a second: {straight} {went:?}");
        }
        // Zooming puts the lights out, and they come back as it slows down.
        assert!(h.state().flowing && h.state().motion.calm == 1.0);
        for k in 0..20 {
            roll(&h, if k % 2 == 0 { 3.0 } else { 4.0 });
            h.step();
        }
        assert!(h.state().motion.calm < 0.1, "{}", h.state().motion.calm);
        let mut back = None;
        for k in 0..90 {
            let pace = 3.0 * (-(k as f32) / 20.0).exp();
            if pace > 0.1 {
                roll(&h, pace);
            }
            h.step();
            if back.is_none() && h.state().motion.calm > 0.5 {
                back = Some(k);
            }
        }
        assert!(back.is_some_and(|k| (5..60).contains(&k)), "{back:?}");
        assert!(h.state().flowing && h.state().motion.calm == 1.0);
        h.key_press(Key::A);
        h.run_steps(40);
        assert!(!h.state().flow && !h.state().flowing, "and it can rest");
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Done is news, not a state to stay in.
    #[test]
    fn done_fades() {
        let dir = std::env::temp_dir().join(format!("mentat-done-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.js"), "export const a = 1;").unwrap();
        std::fs::write(dir.join("b.js"), "").unwrap();
        let mut h = window(&dir);
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        for (p, s) in [("a.js", "done"), ("b.js", "review")] {
            h.state().shared.apply(&json!({ "do": "mark", "path": p, "state": s, "text": "written" }));
        }
        h.run_steps(60 * 8);
        assert_eq!(h.state().shared.lock().marks.len(), 2);
        h.run_steps(60 * 3);
        let left: Vec<String> = h.state().shared.lock().marks.keys().cloned().collect();
        assert_eq!(left, ["b.js"]);
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The terminal takes the typing, and leaves the patch its ⌘ shortcuts.
    #[cfg(unix)]
    #[test]
    fn terminal() {
        use egui::Modifiers as M;
        let dir = sketches("term");
        let mut h = window(&dir);
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        h.run_steps(60);
        assert!(!h.state().side.on, "a viewer until asked");
        assert!(h.state().listener().is_none());
        let wide = h.state().size.x;
        let cmd = M { command: true, mac_cmd: true, ..M::NONE };
        let sh = r#"printf '\033[1;32m+ added\033[0m \033[31m- removed\033[0m \033[7m inverse \033[0m \033[38;2;136;192;208mtruecolour\033[0m\r\n'
printf '╭──────────┬──────────╮\r\n│ ⏺ claude │ ✻ ⎿ ❯ ☐  │\r\n├──────────┼──────────┤\r\n│ ▐▛███▜▌  │ ▁▂▃▄▅▆▇█ │\r\n╰──────────┴──────────╯ ⠋⠙⠹ ⌥⇧ åäö\r\n%-60s|\r\n' 'a line of sixty, so the bar lands on column sixty-one'
exec cat"#;
        h.state_mut().side = side::Side::new(Some(sh.into()));
        let text = |h: &Harness<'_, App>| h.state().side.screen();
        until(&mut h, "a prompt", |a| a.side.screen().contains("sixty-one"));
        h.run_steps(30);
        assert!(h.state().size.x < wide && h.state().side.focused);
        // Letters that are shortcuts of the patch.
        let (dark, straight) = (h.state().dark, h.state().straight);
        for (k, t) in [(Key::T, "t"), (Key::C, "c"), (Key::U, "U")] {
            h.key_press(k);
            h.event(egui::Event::Text(t.into()));
            h.step();
        }
        until(&mut h, "what was typed", |a| a.side.screen().contains("tcU"));
        assert_eq!((h.state().dark, h.state().straight), (dark, straight));
        // A file goes in the prompt, named from the root of the disk as nobody said where they are.
        h.state_mut().goto("examples/s01", Rect::from_min_size(pos2(600.0, 0.0), vec2(800.0, 900.0)), 1.0);
        h.run_steps(120);
        shot(&mut h, "terminal");
        let i = h.state().scene.index["examples/s01/a.js"];
        let at = h.state().at(i);
        h.event(egui::Event::PointerMoved(at));
        h.step();
        for pressed in [true, false] {
            h.event(egui::Event::ModifiersChanged(cmd));
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: cmd });
            h.step();
        }
        h.event(egui::Event::ModifiersChanged(M::NONE));
        until(&mut h, "the file in the prompt", |a| a.side.screen().replace('\n', "").contains("examples/s01/a.js"));
        assert!(h.state().side.focused && h.state().selected == Some(i));
        h.run_steps(30);
        shot(&mut h, "terminal-mention");
        // ⌘F is still the patch's, and takes the keyboard along.
        h.key_press_modifiers(cmd, Key::F);
        h.run_steps(3);
        assert!(h.state().search.bar.is_some() && !h.state().side.focused);
        let before = text(&h);
        h.event(egui::Event::Text("gpu".into()));
        h.run_steps(10);
        assert_eq!(before, text(&h));
        h.key_press(Key::Escape);
        h.run_steps(2);
        // Back and forth, and away.
        h.key_press_modifiers(cmd, Key::J);
        h.run_steps(2);
        assert!(h.state().side.focused);
        h.key_press_modifiers(M::CTRL, Key::D);
        h.key_press_modifiers(M::CTRL, Key::D);
        until(&mut h, "the end", |a| a.side.ended());
        shot(&mut h, "terminal-ended");
        h.state_mut().toggle_side();
        h.run_steps(5);
        assert_eq!(h.state().size.x, wide);
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The terminal lists the project and its worktrees; a click opens one on the same folder, with a terminal of its own,
    /// and the one before goes on running.
    #[test]
    fn worktrees() {
        let base = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-worktrees-{}", std::process::id()));
        let main = base.join("proj");
        std::fs::create_dir_all(main.join("lib")).unwrap();
        std::fs::write(main.join("lib/a.js"), "export const a = 1;\n").unwrap();
        std::fs::write(main.join("lib/b.js"), "import { a } from './a.js';\nexport const b = a;\n").unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output();
            assert!(ok.is_ok_and(|o| o.status.success()), "git {args:?}");
        };
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["add", "."]);
        git(&main, &["commit", "-qm", "one"]);
        git(&main, &["worktree", "add", "-q", "-b", "side", "../proj-side"]);
        let side = base.join("proj-side");
        git(&side, &["mv", "lib/b.js", "b.js"]);

        let mut h = window(&main.join("lib"));
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        until(&mut h, "the list", |a| a.worktrees.as_ref().is_some_and(|w| w.list.lock().unwrap().len() == 2));
        h.state_mut().toggle_side();
        until(&mut h, "a terminal", |a| a.side.front.term.is_some());
        h.run_steps(5);
        h.get_by_label("side").click();
        until(&mut h, "the other worktree", |a| a.root.as_deref() == Some(side.as_path()) && a.baking.is_none() && !a.scene.nodes.is_empty());
        assert_eq!(h.state().level, "lib", "the same folder");
        assert!(h.state().graph.nodes.contains_key("b.js") && !h.state().graph.nodes.contains_key("lib/b.js"), "the moved file is where it went");
        h.run_steps(5);
        shot(&mut h, "worktrees");
        until(&mut h, "its own terminal", |a| a.side.front.term.is_some());
        // And back, to the terminal that was there.
        h.get_by_label("proj").click();
        until(&mut h, "back", |a| a.root.as_deref() == Some(main.as_path()));
        h.run_steps(5);
        assert!(h.state().side.front.term.is_some(), "the first terminal again");
        let ours = |h: &Harness<'_, App>| h.state().projects.iter().filter(|p| p.starts_with(&base)).cloned().collect::<Vec<_>>();
        assert_eq!(ours(&h), std::slice::from_ref(&main), "a worktree is no project of its own");
        h.state_mut().toggle_side();
        drop(h);
        // Opened by itself, a worktree is remembered as its project.
        let h = window(&side);
        assert_eq!(ours(&h), std::slice::from_ref(&main), "opened by itself, a worktree is remembered as its project");
        drop(h);
        std::fs::remove_dir_all(base).unwrap();
    }

    /// Two folders that use each other: the cord against the flow is quiet, and says which file it is for.
    #[test]
    fn back_up() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-back-{}", std::process::id()));
        for d in [".git", "lib", "demos"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("lib/engine.js"), "export const engine = 1;\n").unwrap();
        for d in ["one", "two", "three"] {
            std::fs::write(dir.join(format!("demos/{d}.js")), format!("import {{ engine }} from '../lib/engine.js';\nexport const {d} = engine;\n")).unwrap();
        }
        std::fs::write(dir.join("lib/main.js"), "import { one } from '../demos/one.js';\nimport { two } from '../demos/two.js';\nexport const main = one + two;\n").unwrap();
        let mut h = window(&dir);
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        h.run_steps(150);
        let s = &h.state().scene;
        let back: Vec<_> = s.cords.values().filter(|c| s.back(c)).collect();
        assert_eq!(back.len(), 1);
        assert_eq!((s.nodes[back[0].to].id.as_str(), back[0].users.clone()), ("lib/", vec!["lib/main.js".to_string()]));
        let ahead = s.cords.values().find(|c| !s.back(c)).unwrap();
        assert_eq!(ahead.users.len(), 3);
        shot(&mut h, "back-up");
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Devices go where they are dragged, on the grid, one or several, and stay there.
    #[test]
    fn arranges() {
        use crate::layout::GRID;
        use egui::Modifiers as M;
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-arrange-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        for (i, c) in "abcdef".char_indices() {
            let uses: String = "abcdef"[..i].chars().take(2).map(|u| format!("import {{ {u} }} from './{u}.js';\n")).collect();
            std::fs::write(dir.join(format!("{c}.js")), format!("{uses}export const {c} = 1;\n")).unwrap();
        }
        let mut h = window(&dir);
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        h.run_steps(150);
        let homes = |h: &Harness<'_, App>| -> BTreeMap<String, Rect> { h.state().scene.nodes.iter().filter(|n| n.alive()).map(|n| (n.id.clone(), n.home)).collect() };
        let on_grid = |h: &Harness<'_, App>| {
            for (id, r) in homes(h) {
                assert!([r.min.x, r.min.y, r.max.x, r.max.y].iter().all(|v| v % GRID == 0.0), "{id} at {r:?}");
            }
        };
        let apart = |h: &Harness<'_, App>| {
            let all: Vec<Rect> = homes(h).into_values().collect();
            assert!(all.iter().enumerate().all(|(i, a)| all[..i].iter().all(|b| !a.intersects(b.expand(GRID * 0.9)))), "{all:?}");
        };
        let screen = |h: &Harness<'_, App>, w: Pos2| View { screen: Rect::from_min_size(Pos2::ZERO, SIZE), cam: h.state().cam }.pos(w);
        fn drag(h: &mut Harness<'_, App>, a: Pos2, b: Pos2, modifiers: egui::Modifiers) {
            h.event(egui::Event::ModifiersChanged(modifiers));
            h.event(egui::Event::PointerMoved(a));
            h.step();
            h.event(egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: true, modifiers });
            h.step();
            for k in 1..=8 {
                h.event(egui::Event::PointerMoved(a + (b - a) * (k as f32 / 8.0)));
                h.step();
            }
        }
        fn drop_it(h: &mut Harness<'_, App>, pos: Pos2) {
            h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: M::NONE });
            h.event(egui::Event::ModifiersChanged(M::NONE));
            h.step();
            h.run_steps(60);
        }
        on_grid(&h);
        apart(&h);
        let start = homes(&h);
        let (cam, z) = (h.state().cam, h.state().cam.zoom());

        // One, by a bit more than three steps and a bit less than two.
        let a = screen(&h, start["f.js"].center());
        let b = a + vec2(3.2 * GRID, 1.8 * GRID) * z;
        drag(&mut h, a, b, M::NONE);
        shot(&mut h, "arrange-drag");
        drop_it(&mut h, b);
        let one = homes(&h);
        assert_eq!(one["f.js"].min - start["f.js"].min, vec2(3.0, 2.0) * GRID);
        assert!(start.iter().filter(|s| s.0 != "f.js").all(|(k, r)| one[k] == *r), "the others stay");
        assert!(h.state().arranged() && h.state().cam == cam, "the view stays");

        // Several, with a frame around all but the first row.
        let low = one.values().map(|r| r.top()).fold(f32::MAX, f32::min);
        let rest: Vec<Rect> = one.values().copied().filter(|r| r.top() > low).collect();
        let around = rest.iter().copied().reduce(|a, b| a.union(b)).unwrap().expand(6.0);
        let (p, q) = (screen(&h, around.min), screen(&h, around.max));
        drag(&mut h, p, q, M::CTRL);
        shot(&mut h, "arrange-frame");
        drop_it(&mut h, q);
        assert_eq!(h.state().pointed.len(), rest.len());
        // One more with shift, and off again.
        let first = screen(&h, one.values().find(|r| r.top() == low).unwrap().center());
        for n in [rest.len() + 1, rest.len()] {
            h.event(egui::Event::PointerMoved(first));
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton { pos: first, button: egui::PointerButton::Primary, pressed, modifiers: M::SHIFT });
                h.event(egui::Event::ModifiersChanged(M::SHIFT));
                h.step();
            }
            h.run_steps(40);
            assert_eq!(h.state().pointed.len(), n);
        }
        h.event(egui::Event::ModifiersChanged(M::NONE));
        let a = screen(&h, rest[0].center());
        let b = a + vec2(-2.0 * GRID, 4.0 * GRID) * z;
        drag(&mut h, a, b, M::NONE);
        drop_it(&mut h, b);
        let many = homes(&h);
        assert!(one.iter().all(|(k, r)| many[k].min - r.min == if r.top() > low { vec2(-2.0, 4.0) * GRID } else { Vec2::ZERO }), "{one:?} {many:?}");
        shot(&mut h, "arrange-several");

        // On top of another, it ends up beside it.
        h.key_press(Key::Escape);
        h.run_steps(30);
        let (a, b) = (screen(&h, many["e.js"].center()), screen(&h, many["c.js"].center()));
        drag(&mut h, a, b, M::NONE);
        drop_it(&mut h, b);
        on_grid(&h);
        apart(&h);
        assert_ne!(homes(&h)["e.js"].min, many["e.js"].min);

        // A new file finds a place, and nobody makes room for it.
        let was = homes(&h);
        std::fs::write(dir.join("g.js"), "import { a } from './a.js';\nexport const g = a;\n").unwrap();
        until(&mut h, "the new file", |a| a.scene.get("g.js").is_some());
        h.run_steps(120);
        on_grid(&h);
        apart(&h);
        assert!(was.iter().all(|(k, r)| homes(&h)[k].min == r.min));
        shot(&mut h, "arrange-new");

        // Back, one by one, and all the way.
        h.key_press_modifiers(M::COMMAND, Key::Z);
        h.run_steps(90);
        assert!(many.iter().all(|(k, r)| homes(&h)[k].min == r.min));
        h.key_press(Key::R);
        h.run_steps(90);
        assert!(!h.state().arranged());
        h.key_press_modifiers(M::COMMAND, Key::Z);
        h.run_steps(90);
        assert!(h.state().arranged() && many.iter().all(|(k, r)| homes(&h)[k].min == r.min));

        // The button does what R does, beside the terminal too.
        h.state_mut().toggle_side();
        h.run_steps(30);
        h.get_by_label("Reset layout").click();
        h.run_steps(90);
        assert!(!h.state().arranged());
        h.key_press_modifiers(M::COMMAND, Key::Z);
        h.run_steps(90);
        assert!(h.state().arranged());
        h.state_mut().toggle_side();
        h.run_steps(30);
        // With shift, every level, and back in one step.
        let spots = h.state().hand.levels[""].clone();
        h.state_mut().hand.levels.insert("elsewhere".into(), spots);
        h.get_by_label("Reset layout").click_modifiers(M::SHIFT);
        h.run_steps(90);
        assert!(h.state().hand.levels.is_empty() && !h.state().arranged());
        h.key_press_modifiers(M::COMMAND, Key::Z);
        h.run_steps(90);
        assert_eq!(h.state().hand.levels.keys().collect::<Vec<_>>(), ["", "elsewhere"]);
        assert!(many.iter().all(|(k, r)| homes(&h)[k].min == r.min));
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A folder that a level both uses and is used by stands next to it once, by what it does most.
    /// With Follow on, the view goes to what an agent starts work on, and to files as they change; not while a file is open.
    #[test]
    fn follows_work() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-follow-{}", std::process::id()));
        for d in ["src/ui", "lib", ".git"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("src/ui/list.js"), "export const list = [];\n").unwrap();
        std::fs::write(dir.join("src/ui/menu.js"), "export const menu = [];\n").unwrap();
        std::fs::write(dir.join("src/main.js"), "import { list } from './ui/list.js';\nlist;\n").unwrap();
        std::fs::write(dir.join("lib/a.js"), "export const a = 1;\n").unwrap();
        std::fs::write(dir.join("lib/b.js"), "export const b = 1;\n").unwrap();
        let mut h = window(&dir);
        h.state_mut().follow = true;
        until(&mut h, "bake", |a| a.graph.nodes.len() == 5 && a.baking.is_none());
        h.run_steps(120);
        let view = Rect::from_min_size(Pos2::ZERO, SIZE);
        let in_view = |a: &App, id: &str| a.scene.get(id).is_some_and(|n| view.contains_rect(View { screen: view, cam: a.cam }.rect(n.rect)));
        let top = h.state().level.clone();

        // An agent starts on a file a level down: the view goes there.
        let s = h.state().shared.clone();
        s.apply(&json!({ "do": "mark", "path": "src/ui/list.js", "state": "working", "text": "sorting" }));
        until(&mut h, "there", |a| a.level == "src/ui");
        h.run_steps(120);
        assert!(in_view(h.state(), "src/ui/list.js"));
        // The same mark again is nothing new.
        h.state_mut().goto(&top, view, 0.0);
        h.run_steps(60);
        s.apply(&json!({ "do": "mark", "path": "src/ui/list.js", "state": "working", "text": "still sorting" }));
        h.run_steps(60);
        assert_eq!(h.state().level, top, "only what is new is followed");

        // A plan with a note for a file that exists is work on it too.
        s.apply(&json!({ "do": "plan", "nodes": [{ "path": "lib/a.js", "note": "Exports two" }] }));
        until(&mut h, "planned", |a| a.level == "lib");
        h.run_steps(120);
        assert!(in_view(h.state(), "lib/a.js"));

        // Reading a file: the view stays.
        let i = h.state().scene.index["lib/b.js"];
        h.state_mut().open_node(i, view);
        h.run_steps(60);
        s.apply(&json!({ "do": "mark", "path": "src/ui/menu.js", "state": "working", "text": "a menu" }));
        h.run_steps(60);
        assert_eq!((h.state().level.as_str(), h.state().open), ("lib", Some(i)), "an open file keeps the view");

        // Off, it stays too.
        h.key_press(Key::Escape);
        h.run_steps(30);
        h.key_press(Key::L);
        h.run_steps(5);
        assert!(!h.state().follow);
        s.apply(&json!({ "do": "mark", "path": "src/main.js", "state": "working", "text": "mounting" }));
        h.run_steps(60);
        assert_eq!(h.state().level, "lib");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// An agent at work in another worktree, from a terminal of its own: with Follow on, the patch goes to that worktree
    /// and to the files as they are written. Back in your own, more saves there leave you where you are.
    #[test]
    fn follows_work_in_a_worktree() {
        let base = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-wtwork-{}", std::process::id()));
        let main = base.join("proj");
        for d in ["src", "lib"] {
            std::fs::create_dir_all(main.join(d)).unwrap();
        }
        std::fs::write(main.join("src/a.js"), "import { b } from '../lib/b.js';\nb;\n").unwrap();
        std::fs::write(main.join("lib/b.js"), "export const b = 1;\n").unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().map(|o| o.status.success());
            assert!(ok.unwrap_or(false), "git {args:?}");
        };
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["add", "."]);
        git(&main, &["commit", "-qm", "one"]);
        git(&main, &["worktree", "add", "-q", "-b", "agent", "../proj-agent"]);
        let side = base.join("proj-agent");

        let mut h = window(&main);
        h.state_mut().follow = true;
        until(&mut h, "bake", |a| a.graph.nodes.len() == 2 && a.baking.is_none());
        until(&mut h, "both worktrees watched", |a| a.worktree_list().len() == 2);
        std::thread::sleep(Duration::from_millis(500));

        // The agent writes in its own worktree.
        std::fs::write(side.join("lib/c.js"), "export const c = 2;\n").unwrap();
        std::fs::write(side.join("lib/b.js"), "import { c } from './c.js';\nexport const b = c;\n").unwrap();
        until(&mut h, "over there", |a| a.root.as_deref() == Some(side.as_path()) && a.scene.get("lib/c.js").is_some_and(|n| n.alive()));
        h.run_steps(120);
        let a = h.state();
        assert_eq!(a.level, "lib");
        assert!(a.log.iter().any(|l| l.1 == "work in" && l.2 == "proj-agent"), "it says where it went: {:?}", a.log);
        shot(&mut h, "worktree-work");

        // Back home by hand; the agent saves again, and you stay.
        let ctx = h.ctx.clone();
        h.state_mut().open_worktree(main.clone(), &ctx);
        until(&mut h, "home", |a| a.root.as_deref() == Some(main.as_path()) && a.baking.is_none());
        std::fs::write(side.join("lib/c.js"), "export const c = 3;\n").unwrap();
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(2500) {
            std::thread::sleep(Duration::from_millis(10));
            h.step();
        }
        assert_eq!(h.state().root.as_deref(), Some(main.as_path()), "only the start of work takes you there");
        drop(h);
        std::fs::remove_dir_all(&base).ok();
    }

    /// Emitters is a level of its own: every file that emits or listens, out of its folder, wired by events alone.
    #[test]
    fn api_view() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-api-{}", std::process::id()));
        for d in ["app/api/checkout", "app/api/login", "app/api/health", "src/ui", ".git"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let write = |p: &str, s: &str| std::fs::write(dir.join(p), s).unwrap();
        write("app/api/checkout/route.ts", "import Stripe from 'stripe';\n\nconst stripe = new Stripe(process.env.STRIPE_KEY!);\n\nexport async function POST(req: Request) {\n  const items = await req.json();\n  const session = await stripe.checkout.sessions.create({ line_items: items, mode: 'payment' });\n  return Response.json({ url: session.url });\n}\n");
        write("app/api/login/route.ts", "import NextAuth from 'next-auth';\n\nconst auth = NextAuth({ providers: [] });\n\nexport async function POST(req: Request) {\n  return auth.handlers.POST(req);\n}\n");
        write("app/api/health/route.ts", "export function GET() {\n  return new Response('ok');\n}\n");
        write("src/cart.ts", "export async function pay(items: string[]) {\n  const r = await fetch('/api/checkout', { method: 'POST', body: JSON.stringify(items) });\n  location.href = (await r.json()).url;\n}\n");
        write("src/ui/buy.ts", "import { pay } from '../cart';\n\nexport function buy(el: HTMLElement, items: string[]) {\n  el.onclick = () => pay(items);\n}\n");
        write("src/ui/login.ts", "export async function login(name: string, word: string) {\n  await fetch('/api/login', { method: 'POST', body: JSON.stringify({ name, word }) });\n}\n");
        write("src/weather.ts", "export async function forecast(lat: number, lon: number) {\n  const r = await fetch(`https://api.open-meteo.com/v1/forecast?latitude=${lat}&longitude=${lon}`);\n  return r.json();\n}\n");
        let mut h = window(&dir);
        until(&mut h, "bake", |a| a.graph.nodes.len() == 7 && a.baking.is_none());
        let a = h.state();
        let api = |from: &str, to: &str| a.graph.edges.get(&(from.into(), to.into(), Wire::Api)).map(|e| e.names.clone());
        assert_eq!(api("app/api/checkout/route.ts", "src/cart.ts"), Some(vec!["POST /api/checkout".to_string()]));
        assert_eq!(api("app/api/login/route.ts", "src/ui/login.ts"), Some(vec!["POST /api/login".to_string()]));
        assert_eq!(events::ends(&a.graph, APIS).len(), 6, "the routes, their callers and the weather; not the button");
        h.run_steps(120);
        shot(&mut h, "api-files");

        h.get_by_label("API").click();
        h.run_steps(150);
        let a = h.state();
        assert_eq!((a.level.as_str(), a.filter()), (APIS, Filter::Api));
        let shown: BTreeSet<String> = a.scene.nodes.iter().filter(|n| n.alive()).map(|n| a.real(&n.id)).collect();
        let want: BTreeSet<String> =
            ["Stripe", "Auth.js", "api.open-meteo.com", "app/api/checkout/route.ts", "app/api/login/route.ts", "app/api/health/route.ts", "src/cart.ts", "src/ui/login.ts", "src/weather.ts"].map(String::from).into();
        assert_eq!(shown, want);
        let cord = |from: &str, to: &str| a.scene.cords.values().any(|c| c.dying.is_none() && c.kind == Wire::Api && a.scene.nodes[c.from].id == from && a.scene.nodes[c.to].id == to);
        assert!(cord(&events::service("Stripe"), &events::device_in(APIS, "app/api/checkout/route.ts")), "payments, to the file that takes them");
        assert!(cord(&events::device_in(APIS, "app/api/checkout/route.ts"), &events::device_in(APIS, "src/cart.ts")), "and on to the file that asks for them");
        assert!(cord(&events::service("api.open-meteo.com"), &events::device_in(APIS, "src/weather.ts")));
        assert_eq!(a.trail().last().map(String::as_str), Some(APIS));
        let lit = a.lit(None).unwrap_or_default();
        assert!(a.scene.nodes.iter().enumerate().filter(|n| n.1.alive()).all(|n| lit.contains(&n.0)), "every device on the level is lit, the health route no file calls too");
        shot(&mut h, "api-level");

        let i = h.state().scene.index[&events::device_in(APIS, "app/api/checkout/route.ts")];
        let view = Rect::from_min_size(Pos2::ZERO, SIZE);
        h.state_mut().select(i, view);
        h.run_steps(40);
        for label in ["Serves  1", "POST /api/checkout", "Called by  1", "Services  1", "Stripe · payments"] {
            assert!(h.query_all_by_label(label).next().is_some(), "the panel says {label}");
        }
        assert!(h.query_by_label("Calls  1").is_none(), "Stripe is a service, not a route it calls");
        shot(&mut h, "api-panel");
        h.get_by_label("All").click();
        h.run_steps(120);
        assert_ne!(h.state().level, APIS, "All goes back");
    }

    #[test]
    fn emitters_view() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-events-{}", std::process::id()));
        for d in ["src/net", "src/ui/list", "src/ui/chart", "lib", ".git"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("src/bus.js"), "export const bus = new EventTarget();\n").unwrap();
        std::fs::write(dir.join("src/net/loader.js"), "import { bus } from '../bus.js';\nexport function load() { bus.emit('loaded', []); }\n").unwrap();
        std::fs::write(dir.join("src/ui/list/list.js"), "import { bus } from '../../bus.js';\nbus.on('loaded', (items) => items);\n").unwrap();
        std::fs::write(dir.join("src/ui/chart/chart.js"), "import { bus } from '../../bus.js';\nbus.on('loaded', (items) => items.length);\n").unwrap();
        std::fs::write(dir.join("lib/quiet.js"), "export const quiet = 1;\n").unwrap();
        let mut h = window(&dir);
        until(&mut h, "bake", |a| a.graph.nodes.len() == 5 && a.baking.is_none());
        h.run_steps(120);

        h.get_by_label("Emitters").click();
        h.run_steps(120);
        let a = h.state();
        assert_eq!((a.level.as_str(), a.filter()), (EVENTS, Filter::Emitters));
        let files: BTreeSet<String> = a.scene.nodes.iter().filter(|n| n.alive()).map(|n| a.real(&n.id)).collect();
        let want: BTreeSet<String> = ["src/net/loader.js", "src/ui/list/list.js", "src/ui/chart/chart.js"].map(String::from).into();
        assert_eq!(files, want, "only who emits and who listens, from every folder");
        let loader = events::device_in(EVENTS, "src/net/loader.js");
        let heard = |a: &App, to: &str| a.scene.cords.values().any(|c| c.dying.is_none() && c.kind == Wire::Event && a.scene.nodes[c.from].id == loader && a.scene.nodes[c.to].id == events::device_in(EVENTS, to));
        assert!(heard(a, "src/ui/list/list.js") && heard(a, "src/ui/chart/chart.js"), "the emitter wired to both listeners");
        assert!(a.scene.cords.values().all(|c| c.kind == Wire::Event), "events alone");
        let top = |a: &App, f: &str| a.scene.get(&events::device_in(EVENTS, f)).unwrap().home.top();
        assert!(top(a, "src/net/loader.js") < top(a, "src/ui/list/list.js"), "the emitter above its listeners");
        assert_eq!(a.trail().last().map(String::as_str), Some(EVENTS));
        assert_eq!(h.get_all_by_label("Emitters").count(), 2, "the filter, and the breadcrumb");
        shot(&mut h, "emitters-0");

        // Its panel names the files as they are, and the way to one in its folder.
        let i = h.state().scene.index[&loader];
        let view = Rect::from_min_size(Pos2::ZERO, SIZE);
        h.state_mut().select(i, view);
        h.run_steps(30);
        h.get_by_label("src/ui/list/list.js");
        shot(&mut h, "emitters-1-panel");
        h.get_by_label("src/net/").click();
        h.run_steps(90);
        let a = h.state();
        assert_eq!((a.level.as_str(), a.filter), ("src/net", Filter::All), "out to the file's folder");
        assert!(a.selected.is_some_and(|i| a.scene.nodes[i].id == "src/net/loader.js"));

        // And All, Esc or U go back where it came from.
        h.get_by_label("Emitters").click();
        h.run_steps(30);
        h.key_press(Key::Escape);
        h.run_steps(30);
        assert_eq!((h.state().level.as_str(), h.state().filter), ("src/net", Filter::All));
        h.get_by_label("Emitters").click();
        h.run_steps(30);
        h.get_by_label("All").click();
        h.run_steps(30);
        assert_eq!(h.state().level, "src/net");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Up from the top level is the map: regions for folders, buildings for files, moved at the window's edge.
    #[test]
    fn map() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-map-{}", std::process::id()));
        for d in ["src/deep", "docs", ".git"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("src/a.js"), format!("export function a() {{}}\n{}", "// a\n".repeat(300))).unwrap();
        std::fs::write(dir.join("src/b.js"), "import { a } from './a.js';\na();\n").unwrap();
        std::fs::write(dir.join("src/deep/c.js"), "export const c = 1;\n").unwrap();
        std::fs::write(dir.join("docs/d.js"), "export const d = 1;\n").unwrap();
        std::fs::write(dir.join("main.js"), "import { c } from './src/deep/c.js';\nc;\n").unwrap();
        let mut h = window(&dir);
        until(&mut h, "bake", |a| a.graph.nodes.len() == 5 && a.baking.is_none());
        h.run_steps(150);
        let view = Rect::from_min_size(Pos2::ZERO, SIZE);
        let level = h.state().level.clone();
        h.key_press(Key::U);
        h.run_steps(120);
        let a = h.state();
        let m = a.map.as_ref().expect("up from the top is the map");
        assert!(a.scene.nodes.is_empty(), "the level is left");
        assert_eq!(m.land.buildings.len(), 5);
        h.get_by_label("Map");
        shot(&mut h, "map-0");

        let at = |h: &Harness<'_, App>, path: &str| {
            let a = h.state();
            View { screen: view, cam: a.cam }.pos(a.map.as_ref().unwrap().land.rect_of(path).unwrap().min + vec2(6.0, 8.0))
        };

        // A building picked shows what it imports and what imports it.
        let p = at(&h, "src/b.js") + vec2(4.0, 4.0);
        click(&mut h, p, 1);
        assert!(h.state().map.as_ref().unwrap().picked.is_some(), "b.js is picked");
        shot(&mut h, "map-1-picked");

        // Close in, the pointer at the right edge moves the view, and stops at the end of the map.
        h.state_mut().cam.span = 1.0 / 4.0;
        let x = h.state().cam.center.x;
        h.event(egui::Event::PointerMoved(pos2(SIZE.x - 3.0, SIZE.y * 0.5)));
        h.run_steps(20);
        let moved = h.state().cam.center.x;
        assert!(moved > x + 20.0, "edge scroll: {x} to {moved}");
        h.event(egui::Event::PointerMoved(view.center()));
        h.run_steps(5);
        let still = h.state().cam.center;
        h.run_steps(5);
        assert_eq!(h.state().cam.center, still, "away from the edge it stays");

        // Down into a region.
        h.key_press(Key::F);
        h.run_steps(90);
        let p = at(&h, "src/deep");
        click(&mut h, p, 2);
        let a = h.state();
        assert!(a.map.is_none());
        assert_eq!(a.level, "src/deep");
        assert!(a.scene.get("src/deep/c.js").is_some());

        // Up and up again is the map, and Esc goes back down where it was.
        for _ in 0..4 {
            if h.state().map.is_some() {
                break;
            }
            h.key_press(Key::U);
            h.run_steps(30);
        }
        assert!(h.state().map.is_some());
        h.key_press(Key::Escape);
        h.run_steps(90);
        assert_eq!((h.state().map.is_none(), h.state().level.as_str()), (true, level.as_str()));

        // Lost on the map: the button goes back down too.
        h.key_press(Key::U);
        h.run_steps(60);
        assert!(h.state().map.is_some());
        h.state_mut().cam.center += vec2(5000.0, 5000.0);
        h.run_steps(5);
        shot(&mut h, "map-lost");
        let back = h.get_by_label(&format!("Back to {}", h.state().project_name())).rect().center();
        click(&mut h, back, 1);
        h.run_steps(90);
        assert_eq!((h.state().map.is_none(), h.state().level.as_str()), (true, level.as_str()));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `MENTAT_MAP=/project MENTAT_PNG=/dir cargo test map_view`: a real project's map, as a picture.
    #[test]
    fn map_view() {
        let Ok(dir) = std::env::var("MENTAT_MAP") else { return };
        let mut h = window(Path::new(&dir));
        until(&mut h, "bake", |a| !a.graph.nodes.is_empty() && a.baking.is_none());
        h.run_steps(60);
        let view = Rect::from_min_size(Pos2::ZERO, SIZE);
        let t = Instant::now();
        h.state_mut().open_map(view);
        println!("map: {:?}", t.elapsed());
        h.run_steps(240);
        let m = h.state().map.as_ref().unwrap();
        println!("{} regions, {} buildings, {:?}", m.land.regions.len(), m.land.buildings.len(), m.land.bounds.size());
        shot(&mut h, "map-view");
        let t = Instant::now();
        h.run_steps(60);
        println!("60 frames: {:?}", t.elapsed());
    }

    /// `MENTAT_FILE=/project:path/in/it MENTAT_PNG=/dir cargo test file_view`: a real file's level, as a picture.
    #[test]
    fn file_view() {
        let Ok(spec) = std::env::var("MENTAT_FILE") else { return };
        let (dir, file) = spec.split_once(':').unwrap();
        let mut h = window(Path::new(dir));
        until(&mut h, "bake", |a| a.graph.nodes.contains_key(file));
        h.run_steps(60);
        let view = Rect::from_min_size(Pos2::ZERO, SIZE);
        let t = Instant::now();
        h.state_mut().goto(file, view, 0.0);
        println!("into {file}: {:?}", t.elapsed());
        h.run_steps(240);
        let a = h.state();
        println!("{}: {} devices, {} cords", a.level, a.scene.nodes.iter().filter(|n| n.alive()).count(), a.scene.cords.len());
        let name = file.replace('/', "-");
        shot(&mut h, &format!("file-{name}"));
        let t = Instant::now();
        h.run_steps(60);
        println!("60 frames: {:?}", t.elapsed());
    }

    /// A file with functions is a level of its own: functions as devices, calls as cords, and up again.
    #[test]
    fn functions() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-functions-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("src/gpu.js"), "export function gpu() {\n  return 1;\n}\nexport function spare() {}\n").unwrap();
        let body = "  // work\n".repeat(8);
        std::fs::write(
            dir.join("src/draw.js"),
            format!("import {{ gpu }} from './gpu.js';\n\nexport function draw() {{\n{body}  return blur(gpu());\n}}\n\nfunction blur(x) {{\n{body}  return x;\n}}\n\nexport function paint() {{ draw(); }}\n"),
        )
        .unwrap();
        std::fs::write(dir.join("src/main.js"), "import { paint } from './draw.js';\nfunction main() { paint(); }\nmain();\n").unwrap();
        let mut h = window(&dir);
        until(&mut h, "bake", |a| a.scene.get("src/draw.js").is_some());
        h.run_steps(150);
        let view = Rect::from_min_size(Pos2::ZERO, SIZE);
        let at = |h: &Harness<'_, App>, id: &str| {
            let a = h.state();
            View { screen: view, cam: a.cam }.pos(a.scene.get(id).unwrap_or_else(|| panic!("no {id}")).rect.center())
        };
        let level = h.state().level.clone();

        // Into the file: one device per function, and cords for the calls.
        let p = at(&h, "src/draw.js");
        click(&mut h, p, 2);
        let a = h.state();
        assert_eq!(a.level, "src/draw.js");
        let ids: BTreeSet<&str> = a.scene.nodes.iter().filter(|n| n.alive()).map(|n| n.id.as_str()).collect();
        for id in ["src/draw.js/draw", "src/draw.js/blur", "src/draw.js/paint", "src/gpu.js/gpu", "src/main.js/main"] {
            assert!(ids.contains(id), "{id} in {ids:?}");
        }
        assert!(!ids.contains("src/gpu.js/spare"), "nothing to do with it");
        let cord = |a: &App, from: &str, to: &str| a.scene.cords.values().any(|c| c.dying.is_none() && a.scene.nodes[c.from].id == from && a.scene.nodes[c.to].id == to);
        assert!(cord(a, "src/draw.js/blur", "src/draw.js/draw") && cord(a, "src/gpu.js/gpu", "src/draw.js/draw") && cord(a, "src/draw.js/paint", "src/main.js/main"));
        assert_eq!(a.trail().last().map(String::as_str), Some("src/draw.js"));
        shot(&mut h, "functions-0");

        // A function opens as its own lines, counted as in the file.
        let p = at(&h, "src/draw.js/blur");
        click(&mut h, p, 2);
        let a = h.state();
        let i = a.open.expect("blur is open");
        let f = a.scene.nodes[i].facts.as_ref().unwrap();
        assert_eq!((f.start, f.lines[0].text.as_str()), (14, "function blur(x) {"));
        assert_eq!(a.function_of(i), Some(("src/draw.js".into(), 14)));
        shot(&mut h, "functions-1-open");

        // Up, back to the folder, with the file where it was.
        h.key_press(Key::Escape);
        h.run_steps(30);
        h.key_press(Key::U);
        h.run_steps(120);
        let a = h.state();
        assert_eq!(a.level, level);
        assert!(a.calls.is_none() && a.scene.get("src/draw.js").is_some_and(|n| n.alive()));

        // The panel's Code reads the whole file, without going in.
        let i = a.scene.index["src/draw.js"];
        h.state_mut().selected = Some(i);
        h.run_steps(30);
        h.get_by_label("Code").click();
        h.run_steps(90);
        let a = h.state();
        assert_eq!((a.level.as_str(), a.open), (level.as_str(), Some(i)));
    }

    /// One file fills the window, scrolls as code, and Esc or Close takes it back to how it was.
    #[test]
    fn focus() {
        use egui::Modifiers as M;
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-focus-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("long.js"), format!("import {{ b }} from './b.js';\n{}export const a = b;\n", "// a line of the long file\n".repeat(200))).unwrap();
        for c in ["b", "c", "d"] {
            std::fs::write(dir.join(format!("{c}.js")), format!("export const {c} = 1;\n")).unwrap();
        }
        let mut h = window(&dir);
        until(&mut h, "bake", |a| a.scene.get("long.js").is_some());
        h.run_steps(150);
        let view = Rect::from_min_size(Pos2::ZERO, SIZE);
        let long = h.state().scene.nodes.iter().position(|n| n.id == "long.js").unwrap();
        let before = h.state().cam;

        // From a selected file, with the key: it opens and fills the window.
        h.state_mut().selected = Some(long);
        h.run_steps(60);
        let at = h.state().cam;
        h.key_press_modifiers(M::COMMAND | M::SHIFT, Key::F12);
        h.run_steps(90);
        let a = h.state();
        assert!(a.focus.is_some() && a.open == Some(long), "in focus");
        let r = View { screen: view, cam: a.cam }.rect(a.scene.nodes[long].rect);
        let room = canvas(view).shrink2(vec2(MARGIN, 14.0));
        assert!((r.width() - room.width()).abs() < 2.0 && (r.height() - room.height()).abs() < 30.0, "{r:?} fills {room:?}");
        assert!(!h.query_all_by_label("Close").collect::<Vec<_>>().is_empty(), "a way out");
        shot(&mut h, "focus-0");

        // Anywhere in it, a scroll reads on.
        let span = h.state().cam.span;
        h.event(egui::Event::PointerMoved(view.center()));
        for _ in 0..10 {
            roll(&h, -40.0);
            h.step();
        }
        h.run_steps(10);
        assert!(h.state().scene.nodes[long].scroll.y > 0.0, "the code scrolled");
        assert_eq!(h.state().cam.span, span, "and the view stayed");
        shot(&mut h, "focus-1-scrolled");

        // Esc: back to the patch, as it was.
        h.key_press(Key::Escape);
        h.run_steps(90);
        let a = h.state();
        assert!(a.focus.is_none() && a.open.is_none(), "out of focus, and the file closed again");
        assert!((a.cam.center - at.center).length() < 1.0 && (a.cam.span - at.span).abs() < 0.01, "{:?} back to {at:?}", a.cam);
        let r = a.scene.nodes[long].rect;
        assert_eq!(r, a.scene.nodes[long].home, "the box is its own size again");

        // From an open file, with the panel's link; Close leaves it open.
        h.key_press(Key::Escape);
        h.run_steps(60);
        h.state_mut().selected = Some(long);
        h.key_press(Key::Enter);
        h.run_steps(90);
        assert_eq!(h.state().open, Some(long));
        h.get_by_label("Focus").click();
        h.run_steps(90);
        assert!(h.state().focus.is_some());
        h.get_by_label("Close").click();
        h.run_steps(90);
        let a = h.state();
        assert!(a.focus.is_none() && a.open == Some(long), "out of focus, still open");
        // And Esc from there closes the file, back to the patch.
        h.key_press(Key::Escape);
        h.run_steps(90);
        assert!(h.state().open.is_none());
        let a = h.state();
        assert!((a.cam.span - before.span).abs() / before.span < 0.2, "near where it started: {:?} {before:?}", a.cam);
    }

    /// The map in the corner comes when the view shows only part of the level, and moves the view.
    #[test]
    fn minimap() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-land-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        for i in 0..24 {
            let uses = if i > 0 { format!("import {{ f{} }} from './f{}.js';\n", i / 2, i / 2) } else { String::new() };
            std::fs::write(dir.join(format!("f{i}.js")), format!("{uses}export const f{i} = 1;\n")).unwrap();
        }
        let mut h = window(&dir);
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        h.run_steps(150);
        let view = Rect::from_min_size(Pos2::ZERO, SIZE);
        assert_eq!(h.state().mini, 0.0, "everything is in view");
        shot(&mut h, "map-0-fitted");

        // In close: the map comes.
        h.event(egui::Event::PointerMoved(view.center()));
        for _ in 0..40 {
            roll(&h, 40.0);
            h.step();
        }
        h.run_steps(60);
        assert_eq!(h.state().mini, 1.0, "part of the level is out of view");
        shot(&mut h, "map-1-zoomed");
        let (map, _) = h.state().map_area(view).unwrap();
        let span = h.state().cam.span;

        // A click in one corner of the map takes the view there.
        let corner = map.left_top() + vec2(10.0, 10.0);
        h.event(egui::Event::PointerMoved(corner));
        h.step();
        h.event(egui::Event::PointerButton { pos: corner, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
        h.step();
        h.event(egui::Event::PointerButton { pos: corner, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
        h.run_steps(90);
        let a = h.state();
        let all = a.scene.nodes.iter().filter(|n| n.alive()).map(|n| n.rect).reduce(Rect::union).unwrap();
        let seen = a.seen(view);
        assert!(seen.contains(all.left_top() + vec2(40.0, 40.0)), "{seen:?} shows the top left of {all:?}");
        assert_eq!(a.cam.span, span, "a click keeps the zoom");
        shot(&mut h, "map-2-clicked");

        // A drag pulls the view along, as far as the map's frame moved.
        let was = h.state().cam.center;
        let (from, by) = (map.center(), vec2(40.0, 20.0));
        h.event(egui::Event::PointerMoved(from));
        h.step();
        h.event(egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
        h.step();
        for k in 1..=8 {
            h.event(egui::Event::PointerMoved(from + by * (k as f32 / 8.0)));
            h.step();
        }
        h.event(egui::Event::PointerButton { pos: from + by, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
        h.run_steps(5);
        let moved = h.state().cam.center - was;
        assert!(moved.x > 0.0 && moved.y > 0.0, "the view went with the drag: {moved:?}");
        shot(&mut h, "map-3-dragged");

        // Out again: it goes.
        h.key_press(Key::F);
        h.run_steps(90);
        assert_eq!(h.state().mini, 0.0, "everything is in view again");
    }

    #[test]
    fn one_folder_is_one_device() {
        let dir = std::env::temp_dir().join(format!("mentat-once-{}", std::process::id()));
        for d in ["src/core", "examples"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("src/core/gpu.js"), "export const gpu = 1;").unwrap();
        let mut main = String::new();
        for i in 0..40 {
            std::fs::write(dir.join(format!("examples/e{i}.js")), format!("import {{ gpu }} from '../src/core/gpu.js';\nexport const e{i} = gpu;")).unwrap();
            if i < 30 {
                main += &format!("import {{ e{i} }} from '../examples/e{i}.js';\n");
            }
        }
        std::fs::write(dir.join("src/main.js"), main).unwrap();
        let mut h = window(&dir);
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        h.state_mut().goto("src", Rect::from_min_size(Pos2::ZERO, SIZE), 1.0);
        h.run_steps(120);
        let scene = &h.state().scene;
        let there: Vec<_> = scene.nodes.iter().filter(|n| n.alive()).map(|n| (n.path(), n.place)).collect();
        assert_eq!(there.iter().filter(|n| n.0.starts_with("examples")).collect::<Vec<_>>(), [&("examples", Place::Below)], "{there:?}");
        // And its cords go both ways.
        let i = scene.device_of("examples/e0.js").unwrap();
        let cords = |f: fn(&crate::scene::Cord) -> usize| scene.cords.values().filter(|c| c.dying.is_none() && f(c) == i).count();
        assert_eq!((cords(|c| c.from), cords(|c| c.to)), (1, 1));
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Text goes where its device goes, in steps as small as the hand makes them.
    #[test]
    fn text_moves_with_its_device() {
        let dir = std::env::temp_dir().join(format!("mentat-smooth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.js"), "const aaaaaaaa = 1;\n".repeat(12)).unwrap();
        let mut h = window(&dir);
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        h.run_steps(200);
        let cam = h.state().cam;
        let centre = h.state().scene.nodes[0].rect;
        h.state_mut().cam.span = cam.span * 0.5;
        h.state_mut().fitted = false;
        h.run_steps(60);
        let cam = h.state().cam;
        // Where the light of each line of code is, in pixels: every one has to move as the hand does.
        let lines = |h: &mut Harness<'_, App>| -> Vec<[f64; 2]> {
            let v = View { screen: Rect::from_min_size(Pos2::ZERO, SIZE), cam: h.state().cam };
            let (r, z) = (v.rect(centre), v.cam.zoom());
            let img = h.render().unwrap();
            let line = |k: usize| {
                let top = r.top() + (head(z) + BODY_PAD + k as f32 * LINE) * z;
                let (mut sum, mut at) = (0.0f64, [0.0f64; 2]);
                for y in (top * 2.0) as u32..((top + LINE * z) * 2.0) as u32 {
                    for x in ((r.left() + 19.0 * z) * 2.0) as u32..((r.right() - 8.0 * z) * 2.0) as u32 {
                        let l = (img.get_pixel(x, y)[0] as f64 - 34.0).max(0.0);
                        (sum, at) = (sum + l, [at[0] + l * x as f64, at[1] + l * y as f64]);
                    }
                }
                at.map(|a| a / sum)
            };
            (0..12).map(line).collect()
        };
        let mut was: Option<Vec<[f64; 2]>> = None;
        for k in 1..=12 {
            // 0.15 points a frame is 0.3 pixels.
            h.state_mut().cam.center = cam.center - vec2(0.15, 0.15) * k as f32 * cam.span;
            h.state_mut().fitted = false;
            h.step();
            let at = lines(&mut h);
            for (l, (at, w)) in at.iter().zip(was.iter().flatten()).enumerate() {
                let d = [at[0] - w[0], at[1] - w[1]];
                // Blending shifts the light a little; a jump to the next pixel is 1.
                assert!(d.iter().all(|d| (-0.05..0.65).contains(d)), "frame {k}, line {l}: {d:?}");
            }
            was = Some(at);
        }
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Zoom out of one sketch and double-click another while the scroll still rolls on.
    #[test]
    fn next_sketch_while_scrolling() {
        let dir = sketches("roll");
        let mut h = window(&dir.join("examples/s00"));
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        h.run_steps(150);
        h.event(egui::Event::PointerMoved(pos2(40.0, 600.0)));
        for _ in 0..60 {
            if h.state().level == "examples/s00" {
                roll(&h, -60.0);
                h.step();
            }
        }
        assert_eq!(h.state().level, "examples");
        h.run_steps(90);
        let a = h.state();
        let last = a.scene.nodes.iter().rposition(|n| n.folder.is_some()).unwrap();
        let (id, at) = (a.scene.nodes[last].path().to_string(), a.scene.nodes[last].rect.center());
        let at = View { screen: Rect::from_min_size(Pos2::ZERO, SIZE), cam: a.cam }.pos(at);
        for _ in 0..2 {
            for pressed in [true, false] {
                h.event(egui::Event::PointerMoved(at));
                h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
                roll(&h, -0.5);
                h.step();
            }
        }
        h.run_steps(60);
        assert_eq!(h.state().level, id);
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What the system counts against this process, GPU memory included, in MB.
    #[cfg(target_os = "macos")]
    fn footprint() -> u64 {
        unsafe extern "C" {
            fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
        }
        // rusage_info_v0: a 16 byte uuid, then eight counters of which the last but two is the footprint.
        let mut info = [0u64; 64];
        unsafe { proc_pid_rusage(std::process::id() as i32, 0, info.as_mut_ptr()) };
        info[9] >> 20
    }

    #[cfg(not(target_os = "macos"))]
    fn footprint() -> u64 {
        0
    }

    /// Whatever someone does, in whatever order, it keeps running. `MENTAT_MONKEY=20000` goes on for longer.
    #[test]
    fn monkey() {
        use egui::Modifiers as M;
        let dir = sketches("monkey");
        let gpu = egui_kittest::wgpu::create_render_state(egui_kittest::wgpu::default_wgpu_setup(), Default::default());
        let (at, renderer) = (dir.clone(), egui_kittest::wgpu::WgpuTestRenderer::from_render_state(gpu.clone()));
        let mut h = Harness::builder().with_size(SIZE).with_step_dt(1.0 / 60.0).renderer(renderer).build_eframe(move |cc| App::new(cc, Some(at), None, None));
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        let steps: usize = std::env::var("MENTAT_MONKEY").ok().and_then(|n| n.parse().ok()).unwrap_or(2500);
        let seed = std::env::var("MENTAT_SEED").ok().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
        let mut seed = 0x2545f4914f6cdd1du64 ^ (seed * 0x9e3779b9);
        let mut dice = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let keys = [
            (M::NONE, Key::Escape), (M::NONE, Key::Enter), (M::NONE, Key::U), (M::NONE, Key::F), (M::NONE, Key::C), (M::NONE, Key::A), (M::NONE, Key::L), (M::NONE, Key::ArrowDown),
            (M::NONE, Key::PageDown), (M::NONE, Key::F2), (M::SHIFT, Key::F2), (M::COMMAND, Key::F), (M::COMMAND, Key::G), (M::COMMAND, Key::B),
            (M::COMMAND, Key::E), (M::COMMAND, Key::L), (M::COMMAND, Key::F12), (M::COMMAND | M::SHIFT, Key::F12), (M::ALT, Key::F7), (M::COMMAND | M::SHIFT, Key::F),
            (M::COMMAND | M::SHIFT, Key::O), (M::COMMAND | M::ALT, Key::ArrowLeft), (M::COMMAND | M::ALT, Key::ArrowRight),
        ];
        let mut visited = BTreeSet::new();
        for k in 0..steps {
            // Mostly on a device, since that's where things happen.
            let a = h.state();
            let alive: Vec<Pos2> = a.scene.nodes.iter().filter(|n| n.alive()).map(|n| n.rect.center()).collect();
            let v = View { screen: Rect::from_min_size(Pos2::ZERO, SIZE), cam: a.cam };
            let at = if dice(4) > 0 && !alive.is_empty() { v.pos(alive[dice(alive.len())]) } else { pos2(dice(1480) as f32, dice(920) as f32) };
            let click = |h: &Harness<'_, App>, pressed| h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: M::NONE });
            match dice(12) {
                0..=3 => {
                    h.event(egui::Event::PointerMoved(at));
                    let rolling = dice(2) == 0;
                    for _ in 0..=dice(2) {
                        for pressed in [true, false] {
                            click(&h, pressed);
                            if rolling {
                                roll(&h, dice(9) as f32 - 4.0);
                            }
                            h.step();
                        }
                    }
                }
                4..=6 => {
                    h.event(egui::Event::PointerMoved(at));
                    roll(&h, dice(300) as f32 - 150.0);
                }
                7..=9 => {
                    let (m, key) = keys[dice(keys.len())];
                    h.key_press_modifiers(m, key);
                }
                10 => h.event(egui::Event::Text(["a", "gpu", "s1", "7", "line"][dice(5)].into())),
                _ => match dice(6) {
                    0 => _ = std::fs::remove_dir_all(dir.join(format!("examples/s{:02}", dice(30)))),
                    1 => _ = std::fs::write(dir.join(format!("examples/new{}.js", dice(9))), "import '../gpu.js';\nimport './no.js';"),
                    2 => _ = std::fs::write(dir.join("gpu.js"), format!("export const gpu = {k};\n{}", "// more\n".repeat(dice(90)))),
                    3 => h.state().shared.apply(&json!({ "do": "focus", "paths": [format!("examples/s{:02}/a.js", dice(30))], "line": dice(70) })).to_string().clear(),
                    4 => h.state().shared.apply(&json!({ "do": "plan", "nodes": [{ "path": format!("examples/s{:02}/plan.js", dice(30)), "uses": ["gpu.js"] }] })).to_string().clear(),
                    _ => h.state().shared.apply(&json!({ "do": "clear" })).to_string().clear(),
                },
            }
            for _ in 0..=dice(5) {
                h.step();
            }
            visited.insert(h.state().level.clone());
            // Uploads stay in memory until something is submitted, which a window does every frame and a harness only
            // when it draws. Six long runs without this took 60 GB and the machine with them.
            gpu.queue.submit([]);
            gpu.device.poll(eframe::wgpu::PollType::wait_indefinitely()).unwrap();
            if k % 500 == 0 {
                println!("{k}: {} MB", footprint());
            }
            assert!(footprint() < 2000, "{} MB after {k} actions", footprint());
        }
        assert!(visited.len() > 5, "it went places: {visited:?}");
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `MENTAT_VIEW=/some/project/sketch MENTAT_PNG=/tmp cargo test view` renders a real project, from
    /// that folder up to the top.
    #[test]
    fn view() {
        let Ok(dir) = std::env::var("MENTAT_VIEW") else { return };
        let mut h = window(Path::new(&dir));
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        h.run_steps(220);
        let mut k = 0;
        loop {
            shot(&mut h, &format!("view-{k}"));
            if k == 0 {
                h.key_press(Key::C);
                h.run_steps(5);
                shot(&mut h, "view-0-splines");
                h.key_press(Key::C);
                let t = Instant::now();
                h.run_steps(60);
                println!("60 frames: {:?}", t.elapsed());
                let a = h.state();
                let busiest = (0..a.scene.nodes.len()).filter(|&i| a.scene.nodes[i].alive()).max_by_key(|&i| a.neighbours(i).len()).unwrap();
                let on = View { screen: Rect::from_min_size(Pos2::ZERO, SIZE), cam: a.cam }.pos(a.scene.nodes[busiest].rect.center());
                h.event(egui::Event::PointerMoved(on));
                h.run_steps(60);
                shot(&mut h, "view-0-hover");
                h.event(egui::Event::PointerMoved(pos2(40.0, 600.0)));
                h.run_steps(60);
                for (keys, key, text, name) in [(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::F, "createBindGroup", "text"), (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::O, "hwg", "files")] {
                    h.key_press_modifiers(keys, key);
                    h.run_steps(3);
                    let t = Instant::now();
                    h.event(egui::Event::Text(text.into()));
                    h.run_steps(3);
                    println!("{text}: {:?} for three frames", t.elapsed());
                    shot(&mut h, &format!("view-0-find-{name}"));
                    h.key_press(Key::Escape);
                    h.run_steps(2);
                }
                let most = |a: &App| (0..a.scene.nodes.len()).max_by_key(|&i| a.neighbours(i).len());
                let i = most(h.state());
                h.state_mut().selected = i;
                h.run_steps(60);
                shot(&mut h, "view-0-selected");
                h.key_press(Key::Escape);
                h.run_steps(60);
            }
            let s = h.state();
            println!("{:?}: {} devices, {} cords, of {} files", s.level, s.scene.nodes.len(), s.scene.cords.len(), s.graph.nodes.len());
            if s.tree.up(&s.level).is_none() {
                break;
            }
            h.key_press(Key::U);
            h.run_steps(6);
            shot(&mut h, &format!("view-{k}-leaving"));
            h.run_steps(150);
            k += 1;
        }
    }
}
