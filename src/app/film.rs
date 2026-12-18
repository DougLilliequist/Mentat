//! Films for showing Mentat: a real window, driven by a script, every frame to ffmpeg. Nothing on screen is captured.
//!
//! `MENTAT_FILM=/out/dir MENTAT_FILM_PROJECT=/a/copy/of/a/project cargo test --release film_ -- --test-threads=1`
//! The agent's film writes into the project, so give it a copy. Set `HOME` to the folder the copy is in: the footer then
//! shows `~/<name>`, and nothing of the real home folder's Mentat is read or written.

use super::*;
use egui::{Event, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const FPS: f32 = 30.0;
/// 1920 by 1080 pixels.
const SIZE: Vec2 = vec2(1280.0, 720.0);
const PPP: f32 = 1.5;
/// Scroll that zooms in on the patch.
const ZOOM_IN: f32 = 600.0;

struct Film {
    h: Harness<'static, App>,
    ff: Child,
    pointer: Pos2,
    frames: usize,
}

impl Film {
    fn new(name: &str, follow: bool) -> Option<(Film, PathBuf)> {
        let out = PathBuf::from(std::env::var("MENTAT_FILM").ok()?);
        let project = PathBuf::from(std::env::var("MENTAT_FILM_PROJECT").ok()?);
        let render = eframe::egui_wgpu::RendererOptions { predictable_texture_filtering: false, ..eframe::egui_wgpu::RendererOptions::PREDICTABLE };
        let dir = project.clone();
        let h = Harness::builder().with_size(SIZE).with_pixels_per_point(PPP).with_step_dt(1.0 / FPS).with_render_options(render).wgpu().build_eframe(
            move |cc| {
                let mut a = App::new(cc, Some(dir), None, None);
                a.follow = follow;
                a
            },
        );
        let (w, hgt) = ((SIZE.x * PPP) as u32, (SIZE.y * PPP) as u32);
        let ff = Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{w}x{hgt}"), "-r", &FPS.to_string(), "-i", "-"])
            .args(["-c:v", "libx264", "-preset", "slow", "-crf", "16", "-pix_fmt", "yuv420p", "-movflags", "+faststart"])
            .arg(out.join(format!("{name}.mp4")))
            .stdin(Stdio::piped())
            .spawn()
            .expect("ffmpeg");
        Some((Film { h, ff, pointer: pos2(SIZE.x * 0.62, SIZE.y * 0.62), frames: 0 }, project))
    }

    fn app(&self) -> &App {
        self.h.state()
    }

    fn frame(&mut self) {
        self.h.step();
        let img = self.h.render().expect("render");
        self.ff.stdin.as_mut().unwrap().write_all(img.as_raw()).unwrap();
        self.frames += 1;
    }

    fn hold(&mut self, secs: f32) {
        for _ in 0..(secs * FPS) as usize {
            self.frame();
        }
    }

    /// Frames until `ok`, with real time for the threads that read the files.
    fn until(&mut self, what: &str, ok: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !ok(self.app()) {
            assert!(start.elapsed() < Duration::from_secs(20), "never saw: {what}");
            std::thread::sleep(Duration::from_millis(10));
            self.frame();
        }
    }

    fn view(&self) -> Rect {
        let a = self.app();
        Rect::from_min_size(pos2(SIZE.x - a.size.x, 0.0), a.size)
    }

    /// Where a device is on screen, at a share of its size.
    fn device(&self, path: &str, at: Vec2) -> Pos2 {
        let a = self.app();
        let Some(n) = a.scene.get(path) else {
            let here: Vec<&str> = a.scene.nodes.iter().filter(|n| n.alive()).map(|n| n.id.as_str()).collect();
            panic!("no {path} on {:?}: {here:?}", a.level);
        };
        View { screen: self.view(), cam: a.cam }.pos(n.rect.min + n.rect.size() * at)
    }

    /// The pointer moves there, eased, as a hand would.
    fn glide(&mut self, to: Pos2, secs: f32) {
        let from = self.pointer;
        let n = (secs * FPS).max(1.0) as usize;
        for k in 1..=n {
            let t = k as f32 / n as f32;
            let e = t * t * (3.0 - 2.0 * t);
            self.pointer = from + (to - from) * e;
            self.h.event(Event::PointerMoved(self.pointer));
            self.frame();
        }
    }

    fn press(&mut self, times: usize) {
        for _ in 0..times {
            for pressed in [true, false] {
                self.h.event(Event::PointerButton { pos: self.pointer, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            }
            self.frame();
        }
    }

    fn key(&mut self, key: Key) {
        for pressed in [true, false] {
            self.h.event(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
        }
        self.frame();
    }

    /// Scroll at the pointer, spread over `secs`; up is negative.
    fn scroll(&mut self, total: f32, secs: f32) {
        let n = (secs * FPS).max(1.0) as usize;
        for _ in 0..n {
            let delta = vec2(0.0, total / n as f32);
            self.h.event(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, phase: egui::TouchPhase::Move, modifiers: Modifiers::NONE });
            self.frame();
        }
    }

    fn tell(&self, s: &str) {
        let a = self.app();
        println!("{:>5.1}s  {s}  (level {:?}, map {})", self.frames as f32 / FPS, a.level, a.map.is_some());
    }

    fn end(mut self) {
        drop(self.ff.stdin.take());
        assert!(self.ff.wait().unwrap().success());
    }
}

/// The tour: a project read, its folders, a file's code and its functions, and the map of all of it.
#[test]
fn film_tour() {
    let Some((mut f, _)) = Film::new("mentat-tour", false) else { return };
    f.until("the patch", |a| a.baking.is_none() && a.scene.nodes.iter().any(|n| n.alive()));
    f.hold(2.0);
    f.tell("top");

    // A folder's cords flow while it is pointed at.
    let src = f.device("src/", vec2(0.5, 0.3));
    f.glide(src, 1.2);
    f.hold(1.6);
    f.press(2);
    f.hold(1.6);
    f.tell("src");
    let core = f.device("src/core/", vec2(0.5, 0.3));
    f.glide(core, 1.0);
    f.hold(1.0);
    f.press(2);
    f.hold(1.8);
    f.tell("core");

    // A file: picked, its neighbours lit; closer, its code; then its functions.
    let r = f.device("src/core/Renderer.js", vec2(0.5, 0.25));
    f.glide(r, 1.0);
    f.hold(0.6);
    f.press(1);
    f.hold(1.6);
    let body = f.device("src/core/Renderer.js", vec2(0.5, 0.5));
    f.glide(body, 0.6);
    f.scroll(ZOOM_IN, 1.6);
    f.hold(1.2);
    f.tell("close");
    f.scroll(-700.0, 2.0);
    f.hold(1.0);
    f.press(2);
    f.hold(2.0);
    f.tell("functions");
    let render = f.device("src/core/Renderer.js/Renderer.render", vec2(0.5, 0.3));
    f.glide(render, 1.0);
    f.hold(2.0);

    // Up and out to the whole project, as one map.
    for _ in 0..6 {
        if f.app().map.is_some() {
            break;
        }
        f.key(Key::U);
        f.hold(0.9);
    }
    f.tell("map");
    f.hold(1.4);
    f.glide(pos2(SIZE.x * 0.55, SIZE.y * 0.5), 0.8);
    f.scroll(-500.0, 1.2);
    f.hold(0.6);
    f.glide(pos2(SIZE.x - 3.0, SIZE.y * 0.5), 0.8);
    f.hold(1.4);
    f.glide(pos2(SIZE.x * 0.5, SIZE.y * 0.5), 0.6);
    f.hold(0.6);
    // The way back.
    let back = f.h.get_by_label_contains("Back to").rect().center();
    f.glide(back, 1.0);
    f.hold(0.6);
    f.press(1);
    f.hold(2.4);
    f.tell("end");
    f.end();
}

/// An agent's turn, as its files show it: what it will change, what it changed, then the code with the lines marked.
#[test]
fn film_agent() {
    let Some((mut f, dir)) = Film::new("mentat-agent", true) else { return };
    f.until("the patch", |a| a.baking.is_none() && a.scene.nodes.iter().any(|n| n.alive()));
    f.hold(1.5);
    let shared = f.app().shared.clone();
    let say = |cmd: serde_json::Value| {
        let r = shared.apply(&cmd);
        assert!(r["error"].is_null(), "{r}");
    };

    // The plan: a file to change, and a new one.
    say(json!({ "do": "plan", "nodes": [
        { "path": "src/core/Renderer.js", "note": "Slow motion, and one frame at a time while paused, to debug an animation",
          "functions": ["updateClock", "update", "render", "stepFrame", "setTimeScale"], "uses": ["src/utils/TimeControl.js"] },
        { "path": "src/utils/TimeControl.js", "note": "Keeps the time scale and the frames left to step" },
    ]}));
    say(json!({ "do": "mark", "path": "src/core/Renderer.js", "state": "working", "text": "slow motion" }));
    f.tell("plan");
    f.hold(1.0);
    f.until("the view on the work", |a| a.level == "src/core");
    f.hold(1.0);
    let r = f.device("src/core/Renderer.js", vec2(0.5, 0.5));
    f.glide(r, 1.2);
    f.hold(3.0);
    f.tell("updating");

    // The agent writes, into the copy this film was given.
    // ast-grep-ignore: project-stays-untouched
    std::fs::write(
        dir.join("src/utils/TimeControl.js"),
        "// Slow motion, and single frames while the loop is paused.\nexport class TimeControl {\n    constructor() {\n        this.scale = 1;\n        this.left = 0;\n        this.stepping = false;\n    }\n\n    setScale(scale) {\n        this.scale = Math.max(0, scale);\n    }\n\n    step(frames = 1) {\n        this.left += frames;\n    }\n\n    // Whether a paused loop draws this frame; each step is one frame.\n    takeStep() {\n        this.stepping = this.left > 0;\n        if (this.stepping) this.left--;\n        return this.stepping;\n    }\n}\n",
    )
    .unwrap();
    f.hold(1.5);
    let path = dir.join("src/core/Renderer.js");
    let mut text = std::fs::read_to_string(&path).unwrap();
    let edits = [
        ("import { getPromise } from '@utils/utils';\n", "import { getPromise } from '@utils/utils';\nimport { TimeControl } from '@utils/TimeControl';\n"),
        ("        this.paused = false;\n\n        this.callBacks", "        this.paused = false;\n        this.timeControl = new TimeControl();\n\n        this.callBacks"),
        (
            "    updateClock(time = 0) {\n",
            "    // While paused, draws this many frames, then holds again.\n    stepFrame(frames = 1) {\n        this.timeControl.step(frames);\n    }\n\n    // 0.25 plays a quarter as fast; animations read deltaTime, so all of them slow down.\n    setTimeScale(scale) {\n        this.timeControl.setScale(scale);\n    }\n\n    updateClock(time = 0) {\n",
        ),
        ("        this.deltaTime = this.prevTime ? (time - this.prevTime) / 1000 : 0;\n", "        this.deltaTime = (this.prevTime ? (time - this.prevTime) / 1000 : 0) * this.timeControl.scale;\n"),
        ("            if (this.paused) return;\n", "            if (this.paused && !this.timeControl.stepping) return;\n"),
        ("\n        if (this.paused) return;\n", "\n        if (this.paused && !this.timeControl.takeStep()) return;\n"),
    ];
    for (from, to) in edits {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        text = text.replacen(from, to, 1);
    }
    // ast-grep-ignore: project-stays-untouched
    std::fs::write(&path, text).unwrap();
    f.until("the summary", |a| a.briefs.has("src/core/Renderer.js"));
    f.hold(4.0);
    f.tell("updated");
    let stepper = f.device("src/core/Renderer.js", vec2(0.5, 0.5));
    f.glide(stepper + vec2(0.0, 40.0), 1.0);
    f.hold(1.0);

    // The turn is over: everything goes back to its code, with the lines it changed marked.
    say(json!({ "do": "mark", "path": "src/core/Renderer.js", "state": "done", "text": "slow motion" }));
    let now = f.h.ctx.input(|i| i.time);
    f.h.state_mut().briefs.over_in(now, 1.0);
    f.hold(3.5);
    f.tell("revealed");
    let body = f.device("src/core/Renderer.js", vec2(0.5, 0.5));
    f.glide(body, 0.8);
    f.scroll(ZOOM_IN * 0.4, 1.4);
    f.hold(1.6);
    // About 25 points a line: down to the constructor's new line, then to the new methods.
    f.scroll(-400.0, 1.0);
    f.hold(1.6);
    f.scroll(-12_230.0, 2.4);
    f.hold(3.5);
    f.tell("end");
    f.end();
}
