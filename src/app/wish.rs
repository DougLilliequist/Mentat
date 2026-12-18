//! Components the person asks for on the patch: a box where they right-clicked, a few words in it, and the
//! agent they are with. The box becomes the file the agent makes of it, or goes to where that belongs.

use super::*;
use crate::layout::{GRID, free_spot, snap};
use crate::scene::{GROW, WIDTH};
use std::path::Path;
use eframe::egui::{Frame as Boxed, KeyboardShortcut, Modifiers, TextEdit};

/// Width of the box on screen while it's written in.
const WIDE: f32 = 340.0;
/// An agent shows what it got well within this.
const PATIENCE: f64 = 4.0;
/// An agent that has just started is ready for a box once its screen stood still this long: not while it draws, nor
/// before it takes pastes as pastes.
const STILL: f64 = 1.0;
/// Still this long without taking pastes as pastes: an agent that never will. It is for the person to send.
const GIVE_UP: f64 = 5.0;

#[derive(Default)]
pub struct Wishes {
    list: Vec<Wish>,
    last: u64,
    /// One is being written in, so keys aren't shortcuts.
    pub typing: bool,
    /// The agent uses the tool, so there is no need to guess which new file is whose.
    told: bool,
    /// While boxes wait for an agent in the terminal: its screen, since when it looks like that, and since when the agent is there.
    still: Option<(u64, f64, f64)>,
}

struct Wish {
    id: u64,
    level: String,
    text: String,
    /// What it's about or goes next to.
    with: Vec<String>,
    /// Where it stands and as how big it's shown, on the patch.
    at: Pos2,
    rect: Rect,
    stage: Stage,
    note: String,
    grab: bool,
    /// Sent by itself to an agent that had just started, without arriving: how often, and the screen it met.
    /// A dialog before the prompt (trust this folder?) takes no paste; it is tried again once the screen is another.
    tries: u8,
    missed: Option<u64>,
}

enum Stage {
    Writing,
    /// In the prompt, and Enter follows once it shows up there.
    Sending { since: f64, seen: usize, pane: Option<PathBuf>, auto: bool },
    /// Somebody's, or anybody's. With the files there were by then.
    Waiting { who: Option<String>, had: Arc<Graph> },
    /// On the way to the device it belongs to.
    Leaving { to: Option<String> },
}

impl Wish {
    fn tag(&self) -> String {
        format!("component {}", self.id)
    }

    fn size(&self, paint: &Painter) -> Vec2 {
        let text = Ink::wrapped(paint, self.text.clone(), 8.0, sans, Color32::PLACEHOLDER, WIDTH - 24.0);
        // Room for what can be done while nobody has it.
        let ways = if self.unclaimed() { ACTIONS } else { 0.0 };
        vec2(WIDTH, ((HEAD + 12.0 + text.size_now().y.min(90.0) + 12.0 + ways) / GRID).ceil() * GRID)
    }

    /// Up for an agent, but no agent has it.
    fn unclaimed(&self) -> bool {
        matches!(self.stage, Stage::Waiting { who: None, .. })
    }

    /// What an agent is told: the words, where they were put, and how to answer.
    fn prompt(&self, root: Option<&Path>) -> String {
        let dir = root.map(|r| r.join(&self.level)).unwrap_or_default();
        let next = if self.with.is_empty() { String::new() } else { format!(", with {}", self.with.join(", ")) };
        format!(
            "{} [I put this on the Mentat patch in {}{next}. First decide where it belongs in the project, and say so with the mentat tool `component`, id {}, if you have it. Then build it. This is {}]",
            self.text,
            dir.display(),
            self.id,
            self.tag()
        )
    }
}

/// Height of the line of actions on a box nobody has, world units.
const ACTIONS: f32 = 14.0;

/// What can be done with a box nobody has.
#[derive(Clone, Copy)]
enum Way {
    /// For an agent somewhere else.
    Copy,
    /// To start one.
    Terminal,
}

impl App {
    /// A new box at a spot on the patch, about a device or about the ones that are picked.
    pub(super) fn wish(&mut self, at: Pos2, on: Option<usize>) {
        if self.root.is_none() || self.baking.is_some() || self.open.is_some() {
            return;
        }
        let about: Vec<usize> = match on {
            Some(i) if !self.pointed.contains(&i) => vec![i],
            _ if !self.pointed.is_empty() => self.pointed.iter().copied().collect(),
            _ => self.selected.into_iter().collect(),
        };
        let at = match on {
            Some(i) => self.room(self.scene.nodes[i].home.left_bottom() + vec2(0.0, GRID * 2.0), vec2(WIDTH, GRID * 4.0), None),
            None => snap(at),
        };
        self.wishes.last += 1;
        self.wishes.list.push(Wish {
            id: self.wishes.last,
            level: self.level.clone(),
            text: String::new(),
            with: about.into_iter().map(|i| self.scene.nodes[i].id.clone()).collect(),
            at,
            rect: Rect::from_min_size(at, Vec2::ZERO),
            stage: Stage::Writing,
            note: String::new(),
            grab: true,
            tries: 0,
            missed: None,
        });
        (self.wishes.typing, self.side.focused) = (true, false);
    }

    /// The free spot nearest to one, beside all devices but `but`.
    fn room(&self, want: Pos2, size: Vec2, but: Option<usize>) -> Pos2 {
        let taken: Vec<Rect> = self.scene.nodes.iter().enumerate().filter(|(i, n)| n.alive() && Some(*i) != but).map(|n| n.1.home).collect();
        free_spot(want, size, &taken)
    }

    fn send(&mut self, k: usize, now: f64, auto: bool) {
        let w = &mut self.wishes.list[k];
        let text: String = w.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).collect();
        if text.is_empty() {
            return;
        }
        w.text = text.clone();
        let (id, tag) = (w.id, w.tag());
        {
            // Any agent can find it, also one that isn't in our terminal.
            let mut s = self.shared.lock();
            s.wishes.retain(|w| w.id != id);
            s.wishes.push(link::Wish { id, text, dir: w.level.clone(), with: w.with.clone() });
        }
        // Words for an agent must never end up in a shell or an editor. It waits for the first agent to start there,
        // or for one elsewhere that finds it with `look`.
        let (Some(_), Some(t)) = (self.side.agent(), self.side.running()) else {
            w.note = "no agent yet".into();
            w.stage = Stage::Waiting { who: None, had: self.whole.clone() };
            return;
        };
        let say = w.prompt(self.root.as_deref());
        let seen = t.count(&tag);
        t.insert(&say);
        w.note.clear();
        w.stage = Stage::Sending { since: now, seen, pane: self.side.of.clone(), auto };
    }

    fn forget(&mut self, k: usize) {
        let w = self.wishes.list.remove(k);
        self.shared.lock().wishes.retain(|s| s.id != w.id);
    }

    /// Sends what waits to an agent that has just started, once it is ready for it. Asks for a frame only for its
    /// next deadline: what the agent prints wakes the window by itself.
    fn offer(&mut self, now: f64, ctx: &egui::Context) {
        // Still nobody else's (an agent elsewhere answers with `component`, and then it is gone from here), and not
        // sent by itself twice, nor again to the screen it missed.
        let waiting: Vec<usize> = {
            let s = self.shared.lock();
            let up = |w: &Wish| w.unclaimed() && w.tries < 2 && s.wishes.iter().any(|x| x.id == w.id);
            (0..self.wishes.list.len()).filter(|&k| up(&self.wishes.list[k])).collect()
        };
        let (Some(who), Some(t), false) = (self.side.agent(), self.side.running(), waiting.is_empty()) else {
            self.wishes.still = None;
            return;
        };
        let (pastes, screen) = t.screen_state();
        let who = who.to_string();
        let up: Vec<usize> = waiting.into_iter().filter(|&k| self.wishes.list[k].missed != Some(screen)).collect();
        let (since, first) = match self.wishes.still {
            Some((s, since, first)) if s == screen => (since, first),
            Some((_, _, first)) => (now, first),
            None => (now, now),
        };
        self.wishes.still = Some((screen, since, first));
        let sending = self.wishes.list.iter().any(|w| matches!(w.stage, Stage::Sending { .. }));
        if sending || up.is_empty() {
            // One at a time: Enter sends all that is in the prompt.
        } else if pastes && now - since >= STILL {
            self.wishes.still = None;
            self.send(up[0], now, true);
        } else if !pastes && now - first >= GIVE_UP {
            // It never will take a paste as a paste: for the person to send, with a click, as before. Once.
            for k in up {
                let w = &mut self.wishes.list[k];
                (w.tries, w.note) = (2, format!("click to send to {who}"));
            }
        } else {
            let next = if pastes { since + STILL } else { first + GIVE_UP };
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((next - now).max(0.0)));
        }
    }

    /// Presses Enter for what has arrived in the prompt.
    fn hand_over(&mut self, now: f64, ctx: &egui::Context) {
        self.offer(now, ctx);
        for w in &mut self.wishes.list {
            let Stage::Sending { since, seen, pane, auto } = &w.stage else { continue };
            let (agent, tag) = (self.side.agent(), w.tag());
            let same = agent.is_some() && self.side.of == *pane;
            let term = self.side.running().filter(|_| same);
            if let Some(t) = term.filter(|t| t.count(&tag) > *seen) {
                // It's in the prompt of the agent it was meant for, and nothing else is open there.
                t.enter();
                w.stage = Stage::Waiting { who: agent.map(String::from), had: self.whole.clone() };
            } else if *auto && now - since > PATIENCE {
                // Nobody chose this moment, so nothing opens: it waits for the screen to change, once more.
                w.tries += 1;
                w.missed = self.side.running().map(|t| t.screen_state().1);
                w.note = if w.tries < 2 { "waits for the prompt".into() } else { format!("click to send to {}", agent.unwrap_or("the agent")) };
                w.stage = Stage::Waiting { who: None, had: self.whole.clone() };
            } else if term.is_none() || now - since > PATIENCE {
                w.note = "It didn't arrive in the prompt. Look at the terminal".into();
                w.stage = Stage::Writing;
            }
        }
    }

    /// An agent without the tool still makes a file. The first new one is it, if only one box is waiting.
    pub(super) fn new_file(&mut self, path: &str) {
        let mut waiting = self.wishes.list.iter().filter(|w| matches!(w.stage, Stage::Waiting { who: Some(_), .. }));
        let mut s = self.shared.lock();
        if let (Some(w), None, false) = (waiting.next(), waiting.next(), self.wishes.told || s.plan.contains_key(path)) {
            let id = w.id;
            s.wishes.retain(|w| w.id != id);
            s.placed.push(link::Placed { id, path: Some(path.into()), note: String::new(), guessed: true });
        }
    }

    /// Takes the boxes of this level to where the agent says they belong.
    pub(super) fn land(&mut self, now: f64) {
        if self.open.is_some() || self.baking.is_some() {
            return;
        }
        let here: Vec<u64> = self.wishes.list.iter().filter(|w| w.level == self.level).map(|w| w.id).collect();
        let placed: Vec<link::Placed> = {
            let mut s = self.shared.lock();
            if s.plan_version != self.plan_seen {
                return;
            }
            let known = &self.wishes.list;
            s.placed.retain(|p| known.iter().any(|w| w.id == p.id));
            let (go, stay) = std::mem::take(&mut s.placed).into_iter().partition(|p| here.contains(&p.id));
            s.placed = stay;
            go
        };
        for p in placed {
            self.wishes.told |= !p.guessed;
            let k = self.wishes.list.iter().position(|w| w.id == p.id).unwrap();
            let w = &self.wishes.list[k];
            let path = p.path.unwrap_or_default();
            let what = [path.as_str(), p.note.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ");
            if !what.is_empty() {
                self.log.push((now, "placed", what));
            }
            let before = match &w.stage {
                Stage::Waiting { had, .. } => had.nodes.contains_key(&path),
                _ => self.whole.nodes.contains_key(&path),
            };
            // A file of its own, right here: the box turns into it.
            let own = self.scene.index.contains_key(&path) && parent(&path) == self.level && !before;
            if own && let Some(i) = self.scene.device_of(&path) {
                let (want, rect) = (w.at, w.rect);
                let at = self.room(want, self.scene.nodes[i].home.size(), Some(i));
                self.settle(i, at, now);
                let n = &mut self.scene.nodes[i];
                (n.rect, n.born) = (rect, now - GROW);
                self.wishes.list.remove(k);
            } else {
                self.wishes.list[k].stage = Stage::Leaving { to: Some(path).filter(|p| !p.is_empty()) };
            }
        }
    }

    /// Draws the boxes of this level and takes what's typed in them. True while one moves.
    pub(super) fn show_wishes(&mut self, ui: &mut egui::Ui, view: Rect, p: &Palette, (now, dt): (f64, f32)) -> bool {
        self.hand_over(now, ui.ctx());
        self.wishes.typing = false;
        if self.wishes.list.is_empty() {
            return false;
        }
        let v = View { screen: view, cam: self.cam };
        let paint = ui.painter().with_clip_rect(view);
        let listener = self.side.agent().map(String::from).filter(|_| self.listener().is_some());
        let (mut busy, mut send, mut drop, mut open_side) = (false, None, vec![], false);
        let root = self.root.clone();
        for k in 0..self.wishes.list.len() {
            let w = &mut self.wishes.list[k];
            if w.level != self.level || self.open.is_some() {
                continue;
            }
            if let Stage::Writing = w.stage {
                let at = v.pos(w.at).clamp(view.min + vec2(8.0, HEADER), (view.max - vec2(WIDE + 8.0, FOOTER + 130.0)).max(view.min));
                let (mut shut, mut enter) = (false, false);
                let shown = egui::Area::new(ui.id().with(("wish", w.id))).fixed_pos(at).order(egui::Order::Middle).show(ui.ctx(), |ui| {
                    Boxed::new().fill(p.body).stroke(Stroke::new(1.0, p.fg)).corner_radius(0).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                        ui.set_width(WIDE - 24.0);
                        let about = if w.with.is_empty() { w.tag() } else { format!("{} with {}", w.tag(), w.with.join(", ")) };
                        ui.add(egui::Label::new(egui::RichText::new(about).font(mono(11.0)).color(p.mute)).truncate());
                        ui.add_space(4.0);
                        let edit = TextEdit::multiline(&mut w.text)
                            .id(ui.id().with("text"))
                            .font(sans(15.0))
                            .hint_text("What should this be?")
                            .frame(Boxed::NONE)
                            .margin(egui::Margin::ZERO)
                            .desired_rows(2)
                            .desired_width(WIDE - 24.0)
                            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
                        let res = ui.add(edit);
                        if std::mem::take(&mut w.grab) {
                            res.request_focus();
                        }
                        if res.has_focus() {
                            enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                        }
                        if res.changed() {
                            w.note.clear();
                        }
                        self.wishes.typing |= res.has_focus();
                        let blank = w.text.trim().is_empty();
                        shut = res.lost_focus() && blank;
                        let foot = match &listener {
                            _ if !w.note.is_empty() => w.note.clone(),
                            Some(who) => format!("Enter sends it to {who}"),
                            None => "No agent in the terminal: Enter keeps it for the first to start".into(),
                        };
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new(foot).font(mono(11.0)).color(p.mute));
                    });
                });
                let r = shown.response.rect;
                w.rect = Rect::from_min_max(v.world(r.min), v.world(r.max));
                if shut {
                    drop.push(k);
                } else if enter {
                    send = Some(k);
                }
                continue;
            }

            // On its way to a device it shrinks onto it.
            let size = w.size(&paint);
            let target = match &w.stage {
                Stage::Leaving { to } => {
                    let to = to.as_deref().and_then(|t| self.scene.device_of(t)).map_or(w.rect.center(), |i| self.scene.nodes[i].rect.center());
                    Rect::from_center_size(to, Vec2::ZERO)
                }
                _ => Rect::from_min_size(w.at, size),
            };
            let ease = 1.0 - (-dt * 8.0).exp();
            let off = (w.rect.min - target.min).length() + (w.rect.max - target.max).length();
            if off < 0.3 || matches!(w.stage, Stage::Leaving { .. }) && w.rect.width() < WIDTH * 0.04 {
                w.rect = target;
                if let Stage::Leaving { to } = &w.stage {
                    if let Some(i) = to.as_deref().and_then(|t| self.scene.device_of(t)) {
                        self.scene.nodes[i].touched = now;
                    }
                    drop.push(k);
                    busy = true;
                    continue;
                }
            } else {
                w.rect = Rect::from_min_max(w.rect.min + (target.min - w.rect.min) * ease, w.rect.max + (target.max - w.rect.max) * ease);
                busy = true;
            }
            let r = v.rect(w.rect);
            if !r.intersects(view) {
                continue;
            }
            paint.rect_filled(r, CornerRadius::ZERO, p.body);
            let corners = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
            paint.extend(egui::Shape::dashed_line(&corners, Stroke::new(1.4, p.fg), 6.0, 4.0));
            let s = r.width() / WIDTH;
            let paint = paint.with_clip_rect(r.intersect(view));
            let crisp = self.motion.crisp();
            let pad = vec2(12.0, 7.0) * s;
            let mut ways: Vec<(Rect, Way)> = vec![];
            if s * 6.0 > 4.0 {
                let state = match &w.stage {
                    Stage::Waiting { who: Some(who), .. } => format!("sent to {who}"),
                    Stage::Waiting { who: None, .. } => w.note.clone(),
                    _ => String::new(),
                };
                Ink::line(&paint, w.tag(), 6.0 * s, mono, p.mute).draw(&paint, r.min + pad, crisp);
                let state = Ink::line(&paint, state, 6.0 * s, mono, p.mute);
                let room = vec2(r.width() - pad.x - state.size_now().x, pad.y);
                state.draw(&paint, r.min + room, crisp);
                Ink::wrapped(&paint, w.text.clone(), 8.0 * s, sans, p.fg, r.width() - pad.x * 2.0).draw(&paint, r.min + vec2(pad.x, HEAD * s), crisp);
                if w.unclaimed() {
                    let mut x = r.min.x + pad.x;
                    let all = [("Copy prompt", Way::Copy), ("Open the terminal", Way::Terminal)];
                    for (name, way) in all.into_iter().filter(|(_, way)| !matches!(way, Way::Terminal) || !self.side.on) {
                        let size = Ink::line(&paint, name, 6.0 * s, mono, p.mute).size_now();
                        let rect = Rect::from_min_size(pos2(x, r.max.y - pad.y - size.y), size);
                        let on = ui.rect_contains_pointer(rect.expand(3.0));
                        let c = if on { p.fg } else { p.mute };
                        Ink::line(&paint, name, 6.0 * s, mono, c).draw(&paint, rect.min, crisp);
                        paint.line_segment([rect.left_bottom() + vec2(0.0, 1.0), rect.right_bottom() + vec2(0.0, 1.0)], Stroke::new(1.0, c));
                        ways.push((rect.expand(3.0), way));
                        x = rect.max.x + 16.0 * s;
                    }
                }
            }
            if let Stage::Sending { .. } = w.stage {
                // The screen of the terminal is looked at until it's there.
                busy = true;
            }
            if let Stage::Waiting { .. } = w.stage {
                let res = ui.interact(r.intersect(view), ui.id().with(("waiting", w.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                if res.hovered() {
                    let cross = Rect::from_min_size(r.right_bottom() - vec2(22.0, 22.0), Vec2::splat(22.0));
                    let on = ui.rect_contains_pointer(cross);
                    let c = cross.shrink(7.0);
                    for (a, b) in [(c.left_top(), c.right_bottom()), (c.right_top(), c.left_bottom())] {
                        paint.line_segment([a, b], Stroke::new(1.5, if on { p.fg } else { p.mute }));
                    }
                    let way = ways.iter().find(|(rect, _)| ui.rect_contains_pointer(*rect)).map(|w| w.1);
                    if res.clicked() && on {
                        drop.push(k);
                    } else if res.clicked() && let Some(way) = way {
                        match way {
                            Way::Copy => {
                                ui.ctx().copy_text(w.prompt(root.as_deref()));
                                w.note = "prompt copied".into();
                            }
                            Way::Terminal => open_side = true,
                        }
                        busy = true;
                    } else if res.clicked() && w.unclaimed() {
                        // Nobody has it yet, so it can still be changed, or sent.
                        (w.stage, w.grab) = (Stage::Writing, true);
                        w.note.clear();
                        busy = true;
                    }
                }
            }
        }
        if let Some(k) = send {
            self.send(k, now, false);
            let want = self.wishes.list[k].at;
            if !matches!(self.wishes.list[k].stage, Stage::Writing) {
                let size = self.wishes.list[k].size(&paint);
                self.wishes.list[k].at = self.room(want, size, None);
            } else {
                self.wishes.list[k].grab = true;
            }
            busy = true;
        }
        for k in drop.into_iter().rev() {
            self.forget(k);
            busy = true;
        }
        if open_side {
            self.toggle_side();
        }
        busy
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Event;
    use egui_kittest::Harness;
    use std::time::{Duration, Instant};

    /// A right click, a few words, and what the agent does with them.
    #[test]
    fn components() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-wish-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("fx")).unwrap();
        for (f, t) in [("a.js", "export const a = 1;\n"), ("b.js", "import { a } from './a.js';\nexport const b = a;\n"), ("fx/glow.js", "import { b } from '../b.js';\nexport const glow = b;\n")] {
            std::fs::write(dir.join(f), t).unwrap();
        }
        let root = dir.clone();
        let size = vec2(1480.0, 920.0);
        // Echoes what's typed, as a prompt would, and says what it was given on Enter.
        let script = "printf '\\033[?2004h'; while read -r l; do echo \"GOT<$l>\"; done".to_string();
        let mut h: Harness<'_, App> =
            Harness::builder().with_size(size).with_pixels_per_point(2.0).with_step_dt(1.0 / 60.0).wgpu().build_eframe(move |cc| App::new(cc, Some(root), None, Some(Some(script))));
        fn until(h: &mut Harness<'_, App>, what: &str, ok: impl Fn(&App) -> bool) {
            let start = Instant::now();
            while !ok(h.state()) {
                assert!(start.elapsed() < Duration::from_secs(15), "never saw: {what}\n{}", h.state().side.screen());
                std::thread::sleep(Duration::from_millis(5));
                h.step();
            }
        }
        fn shot(h: &mut Harness<'_, App>, name: &str) {
            if let Ok(d) = std::env::var("MENTAT_PNG") {
                h.render().unwrap().save(format!("{d}/{name}.png")).unwrap();
            }
        }
        fn click(h: &mut Harness<'_, App>, pos: Pos2, button: egui::PointerButton) {
            h.event(Event::PointerMoved(pos));
            h.step();
            for pressed in [true, false] {
                h.event(Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
                h.step();
            }
            h.run_steps(3);
        }
        fn say(h: &mut Harness<'_, App>, text: &str) {
            h.event(Event::Text(text.into()));
            h.step();
            h.key_press(Key::Enter);
            h.run_steps(3);
        }
        until(&mut h, "bake", |a| !a.scene.nodes.is_empty());
        h.run_steps(120);
        let screen = |h: &Harness<'_, App>, w: Pos2| {
            let a = h.state();
            View { screen: Rect::from_min_size(pos2(size.x - a.size.x, 0.0), a.size), cam: a.cam }.pos(w)
        };
        // Left of the last device, in sight and on nothing.
        let empty = |h: &Harness<'_, App>| {
            let (nodes, wishes) = (h.state().scene.nodes.iter().map(|n| n.rect), h.state().wishes.list.iter().map(|w| w.rect));
            let taken: Vec<Rect> = nodes.chain(wishes).map(|r| Rect::from_min_max(screen(h, r.min), screen(h, r.max)).expand(30.0)).collect();
            let spots = (0..400).map(|k| pos2(660.0 + (k % 20) as f32 * 20.0, 120.0 + (k / 20) as f32 * 30.0));
            spots.into_iter().find(|p| !taken.iter().any(|t| t.contains(*p))).unwrap()
        };
        let sent = |h: &Harness<'_, App>| h.state().side.screen().matches("GOT<").count();

        // In a shell nothing is typed, let alone run. An agent elsewhere can still find it.
        let at = empty(&h);
        click(&mut h, at, egui::PointerButton::Secondary);
        assert!(h.state().wishes.typing);
        say(&mut h, "touch x; t f r");
        h.run_steps(60);
        assert_eq!((sent(&h), h.state().side.screen().contains("touch")), (0, false));
        assert_eq!(h.state().shared.lock().wishes[0].text, "touch x; t f r", "letters are text here, not shortcuts");
        shot(&mut h, "wish-nobody");

        h.run_steps(60);
        let w = &h.state().wishes.list[0];
        assert!(w.unclaimed() && w.note == "no agent yet");

        // Its prompt can go to an agent somewhere else.
        let r = h.state().wishes.list[0].rect;
        let copy = screen(&h, r.left_bottom()) + vec2(30.0, -9.0);
        click(&mut h, copy, egui::PointerButton::Primary);
        let w = &h.state().wishes.list[0];
        assert!(w.unclaimed() && w.note == "prompt copied", "{}", w.note);

        // Nobody has it, so it can still be changed.
        let on = screen(&h, h.state().wishes.list[0].rect.center());
        click(&mut h, on, egui::PointerButton::Primary);
        assert!(h.state().wishes.typing, "nobody had it, so it can be changed");
        h.event(Event::Text(" blur".into()));
        h.step();
        shot(&mut h, "wish-writing");
        h.key_press(Key::Enter);
        h.run_steps(10);
        assert!(h.state().wishes.list[0].unclaimed());
        // A second one waits too.
        let at = empty(&h);
        click(&mut h, at, egui::PointerButton::Secondary);
        say(&mut h, "a second thing");
        h.run_steps(10);
        assert!(h.state().wishes.list.len() == 2 && h.state().wishes.list[1].unclaimed());

        // An agent comes to the front. Each goes out by itself, once, as a message of its own.
        h.state_mut().side.pretend = Some("claude".into());
        until(&mut h, "the messages", |a| a.side.screen().matches("GOT<").count() >= 2);
        h.run_steps(90);
        let screen_now = h.state().side.screen();
        assert_eq!(sent(&h), 2, "{screen_now}");
        let got: Vec<&str> = screen_now.lines().filter(|l| l.contains("GOT<")).collect();
        assert!(got.iter().any(|l| l.contains("touch x; t f r blur") && !l.contains("second")), "{screen_now}");
        assert!(got.iter().any(|l| l.contains("a second thing") && !l.contains("blur")), "{screen_now}");
        shot(&mut h, "wish-waiting");
        // The second is of no further use here.
        let second = h.state().wishes.list[1].id;
        h.state_mut().wishes.list.retain(|w| w.id != second);
        h.state().shared.lock().wishes.retain(|w| w.id != second);

        // It becomes a file of this folder, right where it was.
        let at = h.state().wishes.list[0].at;
        let s = h.state().shared.clone();
        let r = s.apply(&json!({ "do": "component", "id": 1, "path": "blur.js", "note": "softens", "uses": ["b.js"], "fresh": true }));
        assert!(r["error"].is_null(), "{r}");
        assert!(!s.apply(&json!({ "do": "component", "id": 1 }))["error"].is_null(), "only once");
        h.run_steps(4);
        shot(&mut h, "wish-turning");
        h.run_steps(90);
        let n = h.state().scene.get("blur.js").unwrap();
        assert!(n.ghost.is_some() && (n.home.min - at).length() < GRID * 4.0 && n.rect == n.home, "{:?} {at:?}", n.home);
        assert!(h.state().wishes.list.is_empty() && h.state().arranged());
        std::fs::write(dir.join("blur.js"), "import { b } from './b.js';\nexport const blur = b;\n").unwrap();
        until(&mut h, "the file", |a| a.scene.get("blur.js").is_some_and(|n| n.ghost.is_none()));
        assert_eq!(h.state().scene.get("blur.js").unwrap().home.min, n_home(&h));
        h.run_steps(90);
        shot(&mut h, "wish-done");

        // This one belongs in a folder, so it goes there.
        let at = empty(&h);
        click(&mut h, at, egui::PointerButton::Secondary);
        say(&mut h, "a bloom pass");
        until(&mut h, "the third message", |a| a.side.screen().matches("GOT<").count() == 3);
        h.run_steps(60);
        let before: Vec<Rect> = h.state().scene.nodes.iter().map(|n| n.home).collect();
        s.apply(&json!({ "do": "component", "id": 3, "path": "fx/bloom.js", "note": "goes with the other passes", "fresh": true }));
        h.run_steps(12);
        shot(&mut h, "wish-leaving");
        assert!(matches!(h.state().wishes.list[0].stage, Stage::Leaving { .. }));
        h.run_steps(120);
        assert!(h.state().wishes.list.is_empty());
        assert_eq!(before, h.state().scene.nodes.iter().map(|n| n.home).collect::<Vec<_>>(), "nothing else moves");

        // Empty, it goes away by itself.
        let at = empty(&h);
        click(&mut h, at, egui::PointerButton::Secondary);
        assert_eq!(h.state().wishes.list.len(), 1);
        h.key_press(Key::Escape);
        h.run_steps(3);
        assert!(h.state().wishes.list.is_empty() && h.state().level.is_empty());
        drop(h);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn n_home(h: &Harness<'_, App>) -> Pos2 {
        h.state().hand.levels[""]["blur.js"]
    }
}
