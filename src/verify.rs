//! `mentat --verify [dir]`: opens a real window, works it like a hand would, and reports what that cost.
//! Pointer, wheel and keys go in where the system's would. A thread does the work, so that a window at rest
//! really is at rest. Without a folder it makes a project of its own.

use crate::link::Shared;
use eframe::egui::{self, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, TouchPhase, pos2, vec2};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// What the window should stay under, in MB. A window of 1480x920 at 2x takes about 65 of graphics by itself. With the
/// glyph atlas of old, graphics went to 136 here, and to 263 after a day. three.js takes 310 to 350 in all: about 160 of
/// analysis, and two to four copies of a full atlas of 16 each.
const TOTAL: u64 = 400;
const GRAPHICS: u64 = 110;
/// The side of egui's glyph atlas, which grows with every size of text there was.
const ATLAS: usize = 2048;
/// How much going to the same places again may add.
const CREEP: u64 = 15;

/// Prints something twenty times a second, as an agent's spinner does.
pub const CHATTER: &str = "while :; do date; sleep 0.05; done";

#[derive(Default)]
pub struct Probe {
    /// Microseconds spent on working out the patch, and on the whole frame before it goes to the GPU.
    pub graph_us: AtomicU64,
    pub frame_us: AtomicU64,
    events: Mutex<Vec<Event>>,
    /// Frames of the window, and how many of those worked out the patch anew.
    pub frames: AtomicU64,
    pub graph: AtomicU64,
    /// Events that came from outside, which are kept out but still cost a frame.
    foreign: AtomicU64,
    pub seen: Mutex<Seen>,
    /// Work the patch out every frame, to compare with.
    pub afresh: AtomicBool,
    picture: Mutex<Option<Arc<egui::ColorImage>>>,
}

#[derive(Clone)]
pub struct Seen {
    pub baked: bool,
    pub files: usize,
    pub view: Rect,
    /// Where each device is on screen, and whether it is a folder.
    pub devices: Vec<(Rect, bool)>,
    pub atlas: [usize; 2],
}

impl Default for Seen {
    fn default() -> Self {
        Seen { baked: false, files: 0, view: Rect::ZERO, devices: vec![], atlas: [0; 2] }
    }
}

impl Probe {
    pub fn hook(&self, raw: &mut egui::RawInput) {
        let ours = std::mem::take(&mut *self.events.lock().unwrap());
        let mut theirs = std::mem::replace(&mut raw.events, ours);
        theirs.retain(|e| match e {
            Event::Screenshot { image, .. } => {
                *self.picture.lock().unwrap() = Some(image.clone());
                false
            }
            _ => true,
        });
        self.foreign.fetch_add(theirs.len() as u64, Relaxed);
        raw.focused = true;
    }
}

struct Hand {
    probe: Arc<Probe>,
    ctx: egui::Context,
    shared: Shared,
    failed: usize,
    pictures: usize,
}

fn ms(n: u64) {
    sleep(Duration::from_millis(n));
}

impl Hand {
    fn send(&self, events: impl IntoIterator<Item = Event>) {
        self.probe.events.lock().unwrap().extend(events);
        self.ctx.request_repaint();
        ms(8);
    }

    fn at(&self, p: Pos2) {
        self.send([Event::PointerMoved(p)]);
    }

    fn press(&self, pos: Pos2, button: PointerButton, pressed: bool) {
        self.send([Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }]);
    }

    fn click(&self, pos: Pos2, times: usize) {
        self.at(pos);
        (0..times).flat_map(|_| [true, false]).for_each(|on| self.press(pos, PointerButton::Primary, on));
    }

    fn key(&self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.send([Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
        }
    }

    fn roll(&self, y: f32, steps: usize) {
        for _ in 0..steps {
            self.send([Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, y), phase: TouchPhase::Move, modifiers: Modifiers::NONE }]);
        }
    }

    fn picture(&self) -> Option<Arc<egui::ColorImage>> {
        self.probe.picture.lock().unwrap().take();
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        self.ctx.request_repaint();
        (0..40).find_map(|_| {
            ms(50);
            // It comes with the frame after.
            self.ctx.request_repaint();
            self.probe.picture.lock().unwrap().take()
        })
    }

    /// Whether the patch that was kept looks like one that is made anew, to the pixel.
    fn same(&mut self, when: &str) {
        let kept = self.picture();
        self.probe.afresh.store(true, Relaxed);
        let new = self.picture();
        self.probe.afresh.store(false, Relaxed);
        let (Some(a), Some(b)) = (kept, new) else { return self.check(false, when, "no picture".into()) };
        // Only the patch: a terminal beside it has moved on.
        let (view, ppp) = (self.seen().view, self.ctx.pixels_per_point());
        let inside = |i: usize| view.contains((vec2((i % a.width()) as f32, (i / a.width()) as f32) / ppp).to_pos2());
        let off = if a.size == b.size { (0..a.pixels.len()).filter(|&i| a.pixels[i] != b.pixels[i] && inside(i)).count() } else { usize::MAX };
        // An empty window would be the same too.
        let drawn = a.pixels.iter().filter(|p| **p != a.pixels[0]).count();
        self.check(off == 0 && drawn > 10_000, when, format!("{off} of {} pixels differ, {drawn} drawn", a.pixels.len()));
        if let Ok(dir) = std::env::var("MENTAT_PNG") {
            for (p, name) in [(&a, "kept"), (&b, "new")] {
                let mut out = format!("P6 {} {} 255\n", p.width(), p.height()).into_bytes();
                out.extend(p.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]));
                let _ = std::fs::write(format!("{dir}/verify-{}-{name}.ppm", self.pictures), out);
            }
            self.pictures += 1;
        }
    }

    fn seen(&self) -> Seen {
        self.probe.seen.lock().unwrap().clone()
    }

    /// Somewhere in the patch with nothing under it.
    fn nowhere(&self) -> Pos2 {
        let s = self.seen();
        let spot = |i: u32| s.view.min + vec2(30.0 + (i % 12) as f32 * s.view.width() / 13.0, 90.0 + (i / 12) as f32 * 60.0);
        (0..150).map(spot).find(|p| s.devices.iter().all(|d| !d.0.expand(30.0).contains(*p))).unwrap_or(s.view.min + vec2(4.0, 90.0))
    }

    /// Frames and updates of the patch while `f` runs.
    fn cost(&self, f: impl FnOnce()) -> (u64, u64) {
        let now = || (self.probe.frames.load(Relaxed), self.probe.graph.load(Relaxed));
        let was = now();
        f();
        let is = now();
        (is.0 - was.0, is.1 - was.1)
    }

    /// Frames and updates over two seconds in which nobody does anything.
    fn rest(&self) -> (u64, u64) {
        let mut least = (u64::MAX, u64::MAX);
        for _ in 0..5 {
            let foreign = self.probe.foreign.load(Relaxed);
            least = least.min(self.cost(|| ms(2000)));
            if self.probe.foreign.load(Relaxed) == foreign {
                break;
            }
            // Someone moved the real pointer over the window.
        }
        least
    }

    /// Milliseconds until a tenth of a second goes by without a frame.
    fn settle(&self) -> u128 {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(6) && self.cost(|| ms(100)).1 > 0 {}
        start.elapsed().as_millis()
    }

    /// Waits, up to `limit` from `start`, until no frames are drawn; how long that took from `start`.
    fn until_still(&self, start: Instant, limit: Duration) -> u128 {
        while start.elapsed() < limit && self.cost(|| ms(100)).0 > 0 {}
        start.elapsed().as_millis()
    }

    fn check(&mut self, ok: bool, what: &str, got: String) {
        self.failed += !ok as usize;
        println!("{}  {what:<58} {got}", if ok { "ok  " } else { "FAIL" });
    }

    /// Into folders and files and out again, through every size of text on the way.
    fn tour(&self) {
        for k in 0..10 {
            let s = self.seen();
            let folders: Vec<_> = s.devices.iter().filter(|d| d.1 && s.view.contains_rect(d.0)).collect();
            let all: Vec<_> = s.devices.iter().filter(|d| s.view.contains(d.0.center())).collect();
            let Some(d) = folders.get(k % folders.len().max(1)).or(all.get(k % all.len().max(1))) else { break };
            self.at(d.0.center());
            self.roll(-5.0, 30);
            self.roll(5.0, 50);
            if k == 0 {
                // Slowly, through every size of text there is.
                self.at(d.0.left_top() + vec2(60.0, 12.0));
                self.roll(-2.0, 150);
                self.roll(1.5, 500);
            }
            ms(300);
            if let Some(d) = self.seen().devices.iter().find(|d| s.view.contains(d.0.center())) {
                self.click(d.0.center(), 2);
                ms(700);
                self.roll(-4.0, 10);
            }
            for _ in 0..3 {
                self.key(Key::Escape, Modifiers::NONE);
                ms(250);
            }
            self.key(Key::F, Modifiers::NONE);
            ms(500);
        }
        self.at(self.nowhere());
        self.settle();
    }
}

/// MB in all, and of that what the GPU works with.
fn memory() -> Option<(u64, u64)> {
    let out = std::process::Command::new("footprint").arg(std::process::id().to_string()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if std::env::var_os("MENTAT_FOOTPRINT").is_some() {
        text.lines().filter(|l| l.contains("MB")).take(12).for_each(|l| println!("      | {l}"));
    }
    let size = |n: &str, unit: &str| Some(n.parse::<f64>().ok()? * match unit { "GB" => 1024.0, "MB" => 1.0, "KB" => 1.0 / 1024.0, _ => 0.0 });
    let (mut total, mut gpu) = (0.0, 0.0);
    for l in text.lines() {
        if let Some((_, t)) = l.split_once("Footprint: ") {
            let mut w = t.split_whitespace();
            total = size(w.next()?, w.next()?)?;
        } else if ["(graphics)", "IOSurface", "IOAccelerator"].iter().any(|g| l.trim_end().ends_with(g)) {
            let mut w = l.split_whitespace();
            gpu += size(w.next()?, w.next()?).unwrap_or(0.0);
        }
    }
    (total > 0.0).then_some((total as u64, gpu as u64))
}

/// The folder with the most code files directly in it, and how many.
fn fullest(root: &Path, dir: &Path) -> Option<(String, usize)> {
    let (mut best, mut here) = (None, 0);
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let (p, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if !name.starts_with('.') && !["node_modules", "target", "dist", "build"].contains(&name.as_str()) {
                best = best.into_iter().chain(fullest(root, &p)).max_by_key(|b: &(String, usize)| b.1);
            }
        } else {
            here += p.extension().is_some_and(|x| ["js", "ts", "wgsl", "glsl", "py", "svelte", "rs"].iter().any(|k| x == *k)) as usize;
        }
    }
    let own = (here > 0).then(|| (dir.strip_prefix(root).unwrap_or(dir).to_string_lossy().into_owned(), here));
    best.into_iter().chain(own).max_by_key(|b| b.1)
}

/// Forty folders of forty files that use each other.
pub fn project() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mentat-verify-{}", std::process::id()));
    for i in 0..40 {
        let d = dir.join(format!("src/part{i:02}"));
        std::fs::create_dir_all(&d).expect("a folder in the temporary directory");
        for k in 0..40 {
            let mut t = String::new();
            if k > 0 {
                t += &format!("import {{ f{} }} from './file{:02}.js';\n", k - 1, k - 1);
            }
            if i > 0 && k % 8 == 0 {
                t += &format!("import {{ f{k} as up }} from '../part{:02}/file{k:02}.js';\n", i / 2);
            }
            for l in 0..60 {
                t += &format!("const value{l} = Math.sin({l} * {k}) + 'part {i}'.length;\n");
            }
            t += &format!("export const f{k} = () => value3;\n");
            std::fs::write(d.join(format!("file{k:02}.js")), t).expect("a file in the temporary directory");
        }
    }
    std::fs::create_dir_all(dir.join(".git")).expect("a folder in the temporary directory");
    dir
}

/// `own` is the project we made, which may be written to.
pub fn start(probe: Arc<Probe>, ctx: egui::Context, shared: Shared, root: PathBuf, own: Option<PathBuf>) {
    std::thread::spawn(move || {
        let mut h = Hand { probe, ctx, shared, failed: 0, pictures: 0 };
        h.run(root, own.as_deref());
        if let Some(d) = own {
            let _ = std::fs::remove_dir_all(d);
        }
        let _ = std::fs::remove_dir_all(crate::link::home());
        println!("\n{}", if h.failed == 0 { "all ok".into() } else { format!("{} failed", h.failed) });
        std::process::exit((h.failed > 0) as i32);
    });
}

impl Hand {
    fn run(&mut self, root: PathBuf, own: Option<&Path>) {
        println!("Keep the window in view and the pointer off it. This takes about two minutes.\n");
        let start = Instant::now();
        while !self.seen().baked {
            if start.elapsed() > Duration::from_secs(120) {
                return self.check(false, "the project is read", "not after two minutes".into());
            }
            ms(50);
        }
        let read = start.elapsed();
        self.at(self.nowhere());
        ms(1500);
        self.settle();
        let opened = memory();
        let s = self.seen();
        println!("      {} files read in {:.1} s; {} devices on this level\n", s.files, read.as_secs_f32(), s.devices.len());

        let quiet = |c: (u64, u64)| format!("{} frames, {} updates of the patch", c.0, c.1);
        let c = self.rest();
        self.check(c.0 <= 1, "at rest, nothing is drawn", quiet(c));

        let home = self.nowhere();
        let c = self.cost(|| (0..60).for_each(|i| self.at(home + vec2((i % 8) as f32, (i / 8) as f32))));
        self.check(c.0 > 0 && c.1 <= 2, "pointer moves over nothing: the patch stays as it is", quiet(c));

        self.same("the patch that was kept looks like a new one");

        let s = self.seen();
        let device = s.devices.iter().find(|d| s.view.shrink(80.0).contains(d.0.center())).map(|d| d.0.center());
        let Some(device) = device else { return self.check(false, "a device to point at", "none in view".into()) };
        let c = self.cost(|| {
            self.at(device);
            ms(700);
        });
        self.check(c.1 > 5, "pointer on a device: the patch responds", quiet(c));
        self.at(home);
        let t = self.settle();
        let c = self.rest();
        self.check(t < 1800 && c.0 <= 1, "pointer off it again: back to rest", format!("{t} ms, then {}", quiet(c)));

        let probe = self.probe.clone();
        let spent = || (probe.graph_us.load(Relaxed), probe.frame_us.load(Relaxed));
        let was = spent();
        let c = self.cost(|| self.roll(6.0, 30));
        let (graph, frame) = (spent().0 - was.0, spent().1 - was.1);
        let each = |us: u64, n: u64| us as f64 / n.max(1) as f64 / 1000.0;
        self.check(c.1 >= 10, "scroll: the patch moves", format!("{}; {:.2} ms each, {:.2} for the patch", quiet(c), each(frame, c.0), each(graph, c.1)));
        let t = self.settle();
        let c = self.rest();
        self.check(t < 1800 && c.0 <= 1, "scroll stops: back to rest", format!("{t} ms, then {}", quiet(c)));
        self.key(Key::F, Modifiers::NONE);
        ms(1500);

        let s = self.seen();
        let k = s.devices.iter().position(|d| s.view.shrink(80.0).contains(d.0.center())).unwrap_or_default();
        let (from, by) = (s.devices[k].0.center(), vec2(0.0, 60.0));
        self.at(from);
        ms(500);
        let was = spent();
        let c = self.cost(|| {
            self.press(from, PointerButton::Primary, true);
            (1..=30).for_each(|i| self.at(from + by * (i as f32 / 30.0)));
        });
        let frame = each(spent().1 - was.1, c.0);
        let moved = self.seen().devices[k].0.center() - from;
        self.check((moved - by).length() < 20.0 && frame < 8.0, "a device is dragged: it follows, under 8 ms a frame", format!("{:.0} of {:.0} points, {frame:.2} ms", moved.y, by.y));
        self.press(from + by, PointerButton::Primary, false);
        self.at(home);
        let t = self.settle();
        let c = self.rest();
        self.check(t < 1800 && c.0 <= 1, "and dropped: back to rest", format!("{t} ms, then {}", quiet(c)));
        self.same("and looks like a new one, off its rows");
        self.key(Key::R, Modifiers::NONE);
        ms(1500);

        self.at(home);
        [true, false].into_iter().for_each(|on| self.press(home, PointerButton::Secondary, on));
        ms(500);
        // The cursor in the box blinks, which costs frames.
        let c = self.cost(|| "a bloom pass".chars().for_each(|c| self.send([Event::Text(c.into())])));
        self.check(c.0 >= 10 && c.1 <= 1, "a component is written: the patch stays as it is", quiet(c));
        self.key(Key::Enter, Modifiers::NONE);
        ms(1000);
        let left = || self.shared.apply(&json!({ "do": "look" }))["components"].clone();
        let (there, c) = (left(), self.rest());
        self.check(there[0]["text"] == "a bloom pass" && c.0 <= 1, "it waits for an agent: at rest", format!("{}, {}", there[0]["text"], quiet(c)));
        self.shared.apply(&json!({ "do": "component", "id": there[0]["id"] }));
        self.ctx.request_repaint();
        // It shrinks away first.
        ms(1500);
        let t = self.settle();
        let c = self.rest();
        self.check(c.0 <= 1, "it is taken away: back to rest", format!("{t} ms, then {}", quiet(c)));

        if let Some(file) = own.map(|d| d.join("src/part00/file00.js")) {
            let c = self.cost(|| {
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                let _ = std::fs::write(&file, text + "// changed\n");
                ms(3000);
            });
            self.check(c.1 > 5, "a file changes: the patch shows it", quiet(c));
            // The line that says so stays for eight seconds.
            let c = self.cost(|| ms(6500));
            self.check(c.0 < 200, "and the note about it fades without hurry", quiet(c));
            // Its last steps, before the rest is measured.
            ms(2000);
            let c = self.rest();
            self.check(c.0 <= 1, "then back to rest", quiet(c));
        }

        self.shared.apply(&json!({ "do": "mark", "path": self.any_file(own), "state": "working", "text": "on it" }));
        self.ctx.request_repaint();
        // Follow takes the view there first.
        let start = Instant::now();
        ms(300);
        let t = self.until_still(start, Duration::from_secs(6));
        let c = self.rest();
        self.check(t < 3000 && c.0 <= 1, "an agent is at work on a file: the view goes there, then rests", format!("{t} ms, then {}", quiet(c)));
        self.shared.apply(&json!({ "do": "clear" }));
        self.ctx.request_repaint();
        ms(1500);

        self.key(Key::J, Modifiers::COMMAND);
        ms(2500);
        self.settle();
        let c = self.rest();
        self.same("and looks like a new one beside it");
        self.check(c.0 > 10 && c.1 <= 1, "the terminal prints: only the terminal is worked out", quiet(c));
        self.key(Key::F12, Modifiers::ALT);
        ms(1500);
        let c = self.rest();
        self.check(c.0 <= 1, "the terminal is closed: at rest again", quiet(c));

        let (full, files) = fullest(&root, &root).unwrap_or_default();
        self.shared.apply(&json!({ "do": "focus", "paths": [full] }));
        self.ctx.request_repaint();
        ms(2500);
        self.at(self.nowhere());
        self.settle();
        let (was, n) = (spent(), self.seen().devices.len());
        let c = self.cost(|| {
            self.roll(-3.0, 60);
            self.roll(3.0, 60);
        });
        let frame = each(spent().1 - was.1, c.0);
        self.check(n >= files / 2 && frame < 8.0, "scroll in the fullest folder: under 8 ms a frame", format!("{frame:.2} ms with {n} devices, in {full}"));
        let t = self.settle();
        let c = self.rest();
        self.check(t < 1800 && c.0 <= 1, "and back to rest there", format!("{t} ms, then {}", quiet(c)));
        self.shared.apply(&json!({ "do": "clear" }));
        self.key(Key::Escape, Modifiers::NONE);
        ms(1500);

        // Up and up is the map. It is still until the pointer is at the window's edge, and then only until
        // there is no more map that way.
        for _ in 0..8 {
            self.key(Key::U, Modifiers::NONE);
            ms(150);
        }
        self.at(self.nowhere());
        ms(1500);
        let c = self.rest();
        self.check(c.0 <= 1, "on the map: at rest", quiet(c));
        let view = self.seen().view;
        let was = spent();
        let c = self.cost(|| {
            self.at(pos2(view.right() - 3.0, view.center().y));
            ms(400);
        });
        let frame = each(spent().1 - was.1, c.0);
        self.check(c.0 >= 10 && frame < 8.0, "the pointer at its edge moves it, under 8 ms a frame", format!("{} frames, {frame:.2} ms", c.0));
        let t = self.until_still(Instant::now(), Duration::from_secs(8));
        let c = self.rest();
        self.check(t < 6000 && c.0 <= 1, "at the end of the map it stops, the pointer still there", format!("{t} ms, then {}", quiet(c)));
        self.at(self.nowhere());
        self.key(Key::Escape, Modifiers::NONE);
        ms(1500);

        if opened.is_some() {
            // By the second the glyph atlas has all it can hold.
            let tours: Vec<(u64, u64)> = (0..4)
                .map(|_| {
                    self.tour();
                    memory().unwrap_or_default()
                })
                .collect();
            let opened = opened.unwrap_or_default();
            let a = self.seen().atlas;
            println!("      opened: {} MB, {} of it graphics; glyphs {}x{}", opened.0, opened.1, a[0], a[1]);
            let all = |f: fn(&(u64, u64)) -> u64| tours.iter().map(f).collect::<Vec<_>>();
            let (total, gpu) = (all(|m| m.0), all(|m| m.1));
            self.check(total.iter().all(|m| *m <= TOTAL), &format!("memory after each of four tours, under {TOTAL} MB"), format!("{total:?}"));
            self.check(gpu.iter().all(|m| *m <= GRAPHICS), &format!("of it graphics, under {GRAPHICS} MB"), format!("{gpu:?}"));
            self.check(a[0] <= ATLAS && a[1] <= ATLAS, &format!("the glyph atlas, at most {ATLAS} square"), format!("{}x{}", a[0], a[1]));
            self.check(total[3] <= total[1] + CREEP, &format!("the last two add under {CREEP} MB"), format!("{} MB", total[3] as i64 - total[1] as i64));
        } else {
            println!("skip  memory: needs `footprint`, which only macOS has");
        }
    }

    fn any_file(&self, own: Option<&Path>) -> String {
        if own.is_some() { "src/part00/file00.js".into() } else { "package.json".into() }
    }
}

pub fn home_of_its_own() -> PathBuf {
    std::env::temp_dir().join(format!("mentat-verify-home-{}", std::process::id()))
}
