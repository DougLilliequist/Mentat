//! The optional terminal beside the patch: one for the project and one for each of its git worktrees, in a list. The patch shows the worktree whose terminal is in front. Closed, none of this runs: Mentat is a viewer first.

use super::*;
use crate::term::{AGENTS, Look, Term};
use crate::worktree::Worktree;
use eframe::egui::{Event, EventFilter, Modifiers};

/// The patch keeps at least this much.
const ROOM: f32 = 480.0;
/// Projects that stay linked out of sight, so going back to a worktree is instant.
const KEPT: usize = 5;
/// The list of worktrees, left of the terminal.
const LIST: f32 = 150.0;
const ROW: f32 = 34.0;

/// A terminal that started, or the reason it didn't.
#[derive(Default)]
pub struct Pane {
    pub term: Option<Term>,
    failed: Option<String>,
    /// What runs in front in it, if it is an agent: "claude", "codex". A shell, an editor or anything else is none.
    agent: Option<String>,
}

#[derive(Default)]
pub struct Side {
    pub on: bool,
    pub focused: bool,
    width: f32,
    /// What to run instead of a shell.
    command: Option<String>,
    /// The terminal in front, and the folder it belongs to, which also tells its prompt apart from another's.
    pub front: Pane,
    pub(super) of: Option<PathBuf>,
    /// The others, still running.
    kept: HashMap<PathBuf, Pane>,
    /// When the programs were last asked for.
    looked: Option<std::time::Instant>,
    was_focused: bool,
    resizing: bool,
    /// Tests have no agent to start: the program in front is called this.
    #[cfg(test)]
    pub pretend: Option<String>,
}

impl Side {
    pub fn new(command: Option<String>) -> Self {
        let s = settings();
        Side { on: command.is_some() || s["terminal"] == true, focused: command.is_some(), width: s["terminal_width"].as_f64().unwrap_or(640.0) as f32, command, ..Default::default() }
    }

    /// The agent in front, if one is.
    pub fn agent(&self) -> Option<&str> {
        self.front.agent.as_deref()
    }

    /// The terminal in front, while it runs.
    pub fn running(&self) -> Option<&Term> {
        self.front.term.as_ref().filter(|t| !t.over)
    }

    #[cfg(test)]
    pub fn screen(&self) -> String {
        self.front.term.as_ref().map(Term::text).unwrap_or_default()
    }

    #[cfg(test)]
    pub fn ended(&self) -> bool {
        self.front.term.as_ref().is_some_and(|t| t.over)
    }

    /// The program to run.
    fn program(&self) -> (String, Vec<String>) {
        let shell = std::env::var("SHELL").unwrap_or(if cfg!(windows) { "powershell.exe".into() } else { "/bin/sh".into() });
        match &self.command {
            Some(c) if cfg!(windows) => (shell, vec!["-Command".into(), c.clone()]),
            Some(c) => (shell, vec!["-c".into(), c.clone()]),
            None if cfg!(windows) => (shell, vec![]),
            None => (shell, vec!["-l".into()]),
        }
    }

    /// Puts the terminal of `dir` in front; the one that was there goes on running behind it.
    fn bring(&mut self, dir: Option<&PathBuf>) {
        if self.of.as_ref() == dir {
            return;
        }
        let pane = dir.and_then(|d| self.kept.remove(d)).unwrap_or_default();
        pane.term.iter().for_each(|t| t.hide(false));
        let was = std::mem::replace(&mut self.front, pane);
        if let Some(of) = std::mem::replace(&mut self.of, dir.cloned()) {
            was.term.iter().for_each(|t| t.hide(true));
            self.kept.insert(of, was);
        }
        self.looked = None;
    }

    /// Who is in front, here and in the worktrees `near`: asked at most twice a second, and only while frames are drawn anyway.
    fn look(&mut self, near: &[Worktree]) {
        if self.looked.is_some_and(|t| t.elapsed().as_secs_f32() < 0.5) {
            return;
        }
        self.looked = Some(std::time::Instant::now());
        let agent = |p: &Pane| p.term.as_ref().filter(|t| !t.over).and_then(Term::foreground).filter(|n| AGENTS.contains(&n.as_str()));
        self.front.agent = agent(&self.front);
        #[cfg(test)]
        if self.front.agent.is_none() {
            self.front.agent = self.pretend.clone();
        }
        for w in near {
            if let Some(p) = self.kept.get_mut(&w.path) {
                p.agent = agent(p);
            }
        }
    }
}

/// Everything about one linked project, for when another one takes its place on screen.
#[derive(Default)]
pub struct Desk {
    shared: Shared,
    server: Option<Server>,
    pub root: Option<PathBuf>,
    updates: Option<crate::project::Watch>,
    /// What came in meanwhile.
    pub fresh: Option<Arc<Graph>>,
    baking: Option<(usize, usize)>,
    thinking_from: Option<f64>,
    whole: Arc<Graph>,
    graph: Arc<Graph>,
    hidden: BTreeSet<String>,
    plan_seen: u64,
    tree: Tree,
    level: String,
    scene: Scene,
    cams: HashMap<String, Cam>,
    cam: Option<Cam>,
    unfitted: bool,
    back: Option<Cam>,
    focus: Option<super::focus::Before>,
    calls: Option<super::funcs::Calls>,
    map: Option<super::map::Map>,
    working: BTreeSet<String>,
    due: Vec<String>,
    events_from: String,
    selected: Option<usize>,
    open: Option<usize>,
    pointed: BTreeSet<usize>,
    log: Vec<(f64, &'static str, String)>,
    hand: hand::Hand,
    wishes: wish::Wishes,
    briefs: super::briefs::Briefs,
}

impl App {
    fn swap(&mut self, d: &mut Desk) {
        use std::mem::swap;
        swap(&mut self.shared, &mut d.shared);
        swap(&mut self.server, &mut d.server);
        swap(&mut self.root, &mut d.root);
        swap(&mut self.updates, &mut d.updates);
        swap(&mut self.fresh, &mut d.fresh);
        swap(&mut self.baking, &mut d.baking);
        swap(&mut self.thinking_from, &mut d.thinking_from);
        swap(&mut self.whole, &mut d.whole);
        swap(&mut self.graph, &mut d.graph);
        swap(&mut self.hidden, &mut d.hidden);
        swap(&mut self.plan_seen, &mut d.plan_seen);
        swap(&mut self.tree, &mut d.tree);
        swap(&mut self.level, &mut d.level);
        swap(&mut self.scene, &mut d.scene);
        swap(&mut self.cams, &mut d.cams);
        swap(&mut self.back, &mut d.back);
        swap(&mut self.focus, &mut d.focus);
        swap(&mut self.calls, &mut d.calls);
        swap(&mut self.map, &mut d.map);
        swap(&mut self.working, &mut d.working);
        swap(&mut self.due, &mut d.due);
        swap(&mut self.events_from, &mut d.events_from);
        swap(&mut self.selected, &mut d.selected);
        swap(&mut self.open, &mut d.open);
        swap(&mut self.pointed, &mut d.pointed);
        swap(&mut self.log, &mut d.log);
        swap(&mut self.hand, &mut d.hand);
        swap(&mut self.wishes, &mut d.wishes);
        swap(&mut self.briefs, &mut d.briefs);
        self.drag = None;
        let cam = d.cam.replace(self.fly.take().unwrap_or(self.cam));
        self.cam = cam.unwrap_or(Cam { center: Pos2::ZERO, span: 1.0 });
        let unfitted = std::mem::replace(&mut d.unfitted, !self.fitted);
        self.fitted = !unfitted;
        self.search = Default::default();
        (self.wheel, self.filter, self.motion) = (None, Filter::All, Motion::default());
        self.published.clear();
    }

    /// Puts another project on screen, or none. The one that was there stays linked for a while.
    pub(super) fn show_project(&mut self, root: Option<PathBuf>) -> bool {
        if self.root == root {
            return true;
        }
        self.cut = true;
        let known = self.parked.iter().position(|d| d.root == root && root.is_some());
        let mut d = known.map(|k| self.parked.remove(k)).unwrap_or_default();
        self.swap(&mut d);
        if d.root.is_some() {
            self.parked.insert(0, d);
            self.parked.truncate(KEPT);
        }
        known.is_some()
    }

    /// Projects out of sight go on being read, but only their latest state matters.
    pub(super) fn step_parked(&mut self) {
        for d in &mut self.parked {
            for u in d.updates.iter().flat_map(|r| r.try_iter()) {
                match u {
                    Update::Baking(a, b) => d.baking = d.baking.map(|_| (a, b)),
                    Update::Graph(g) => d.fresh = Some(g),
                }
            }
        }
    }

    pub(super) fn toggle_side(&mut self) {
        // Closed, the terminals go on running: an agent may be at work in one.
        self.side.on = !self.side.on;
        self.side.focused = self.side.on;
        if let Some(t) = &self.side.front.term {
            t.hide(!self.side.on);
        }
        save_setting(|s| s["terminal"] = json!(self.side.on));
    }

    /// Keys, size and divider. Runs before the patch reads any input, and returns what's left for it.
    pub(super) fn side_input(&mut self, ui: &mut egui::Ui, all: Rect) -> Rect {
        let ctx = ui.ctx().clone();
        // IntelliJ's shortcut for the terminal, and a way between the two that needs no function keys.
        if ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::F12)) {
            if self.side.on && !self.side.focused { self.side.focused = true } else { self.toggle_side() }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::J)) {
            if self.side.on { self.side.focused = !self.side.focused } else { self.toggle_side() }
        }
        if !self.side.on {
            return all;
        }
        let most = (all.width() - ROOM).max(240.0);
        let edge = all.left() + self.side.width.clamp(240.0, most);
        let grip = ui.interact(Rect::from_min_max(pos2(edge - 4.0, all.top()), pos2(edge + 4.0, all.bottom())), ui.id().with("divider"), Sense::drag()).on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
        if let Some(p) = grip.interact_pointer_pos().filter(|_| grip.dragged()) {
            self.side.width = (p.x - all.left()).clamp(240.0, most);
        }
        if grip.drag_stopped() {
            save_setting(|s| s["terminal_width"] = json!(self.side.width));
        }
        self.side.resizing = grip.hovered() || grip.dragged();
        let edge = (all.left() + self.side.width.clamp(240.0, most)).round();
        let rect = Rect::from_min_max(all.min, pos2(edge, all.bottom()));

        if let Some(p) = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten()) {
            self.side.focused = rect.contains(p) && !self.side.resizing;
        }
        // Files dropped on the terminal are written into it, as any terminal does; elsewhere a folder opens as a project.
        let over = ctx.input(|i| i.pointer.hover_pos()).map_or(self.side.focused, |p| rect.contains(p));
        if over && let Some(t) = self.side.running() {
            let dropped = ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files));
            if !dropped.is_empty() {
                t.insert(&crate::term::dropped(dropped.iter().map(|f| f.path())));
                self.side.focused = true;
            }
        }
        if self.search.list.is_some() || self.search.bar.as_ref().is_some_and(|b| b.typing) {
            self.side.focused = false;
        }
        let id = ui.id().with("terminal");
        if self.side.focused {
            ctx.memory_mut(|m| {
                m.request_focus(id);
                m.set_focus_lock_filter(id, EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true });
            });
            // All typing is for the terminal; what's left are the patch's ⌘ shortcuts.
            let mut keys = vec![];
            ctx.input_mut(|i| {
                i.events.retain(|e| {
                    let ours = match e {
                        Event::Key { key, modifiers: m, .. } => !m.command || m.ctrl || (!m.alt && matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::Backspace | Key::V)),
                        Event::Text(_) => !i.modifiers.command,
                        Event::Paste(_) | Event::Copy | Event::Cut | Event::Ime(_) => true,
                        _ => false,
                    };
                    if ours {
                        keys.push(e.clone());
                    }
                    !ours
                });
            });
            let again = keys.iter().any(|e| matches!(e, Event::Key { key: Key::Enter, pressed: true, .. }));
            match &mut self.side.front.term {
                Some(t) if !t.over => t.keys(keys, &ctx),
                _ if again => self.side.front = Pane::default(),
                _ => {}
            }
        } else if ctx.memory(|m| m.has_focus(id)) {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        Rect::from_min_max(pos2(edge, all.top()), all.max)
    }

    pub(super) fn side_ui(&mut self, ui: &mut egui::Ui, all: Rect, view: Rect, p: &Palette) {
        if !self.side.on {
            return;
        }
        let ctx = ui.ctx().clone();
        let rect = Rect::from_min_max(all.min, pos2(view.left(), all.bottom()));
        let look = Look { bg: p.bg, fg: p.fg, mute: p.mute, dark: self.shade };
        let root = self.root.clone();
        self.side.bring(root.as_ref());
        if self.side.front.term.is_none() && self.side.front.failed.is_none() {
            match Term::start(self.side.program(), root.clone(), &ctx) {
                Ok(t) => self.side.front.term = Some(t),
                Err(e) => self.side.front.failed = Some(e.to_string()),
            }
        }
        let trees = if rect.width() >= LIST + 260.0 { self.worktree_list() } else { vec![] };
        let listed = trees.len() > 1;
        self.side.look(&trees);
        // The ones out of sight too: what they asked for is answered, and an ended one is seen to have ended.
        for t in self.side.kept.values_mut().filter_map(|p| p.term.as_mut()) {
            t.step(&ctx, &look);
        }
        let at = if listed { Rect::from_min_max(pos2(rect.left() + LIST, rect.top()), rect.max) } else { rect };

        // Holds the keyboard focus.
        ui.interact(at, ui.id().with("terminal"), Sense::click());
        let hovered = ui.rect_contains_pointer(at) && !self.side.resizing;
        let paint = ui.painter().with_clip_rect(rect);
        paint.rect_filled(rect, CornerRadius::ZERO, p.bg);
        if let Some(t) = &mut self.side.front.term {
            t.step(&ctx, &look);
            t.mouse(ui, at, hovered);
            if self.side.focused != self.side.was_focused {
                t.focus(self.side.focused);
                self.side.was_focused = self.side.focused;
            }
            t.draw(ui, at, &mono(13.0), &look, self.side.focused && !t.over);
        }
        let note = match (&self.side.front.failed, &self.side.front.term) {
            (Some(e), _) => Some(format!("It didn't start: {e}. Enter tries again.")),
            (_, Some(t)) if t.over => Some("It ended. Enter starts it again.".into()),
            _ => None,
        };
        if let Some(n) = note {
            let r = Rect::from_min_max(pos2(at.left(), at.bottom() - FOOTER), at.max);
            paint.rect_filled(r, CornerRadius::ZERO, p.bg);
            paint.text(pos2(r.left() + crate::term::PAD, r.center().y), Align2::LEFT_CENTER, n, mono(11.0), p.mute);
        }
        if listed {
            self.worktree_rows(ui, Rect::from_min_max(rect.min, pos2(rect.left() + LIST, rect.bottom())), &trees, p);
        }
        ui.painter().vline(rect.right(), rect.y_range(), Stroke::new(1.0, if self.side.resizing || self.side.focused { mix(p.rule, p.fg, 0.35) } else { p.rule }));
    }

    /// The project and its worktrees, one row each: name, then the agent at work there, or else the branch.
    fn worktree_rows(&mut self, ui: &mut egui::Ui, rect: Rect, trees: &[Worktree], p: &Palette) {
        let paint = ui.painter().with_clip_rect(rect);
        paint.vline(rect.right(), rect.y_range(), Stroke::new(1.0, p.rule));
        let main = trees[0].path.clone();
        let mut go = None;
        for (k, w) in trees.iter().enumerate() {
            let r = Rect::from_min_size(rect.min + vec2(0.0, 10.0 + k as f32 * ROW), vec2(rect.width(), ROW));
            if r.top() > rect.bottom() {
                break;
            }
            let here = self.root.as_ref() == Some(&w.path);
            let res = ui.interact(r, ui.id().with(("tree", k)), Sense::click());
            let name = w.short(&main);
            res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, &name));
            let (ink, faint) = if here { (p.bg, mix(p.bg, p.fg, 0.45)) } else if res.hovered() { (p.fg, p.mute) } else { (mix(p.mute, p.fg, 0.5), p.mute) };
            if here {
                paint.rect_filled(r, CornerRadius::ZERO, p.fg);
            }
            let pane = if here { Some(&self.side.front) } else { self.side.kept.get(&w.path) };
            let agent = pane.and_then(|p| p.agent.as_deref());
            let running = here || pane.is_some_and(|p| p.term.as_ref().is_some_and(|t| !t.over));
            let below = agent.unwrap_or(w.branch_name());
            let x = r.left() + 14.0;
            paint.text(pos2(x, r.top() + 10.0), Align2::LEFT_CENTER, name, medium(12.0), ink);
            paint.text(pos2(x, r.top() + 24.0), Align2::LEFT_CENTER, below, mono(10.0), if agent.is_some() { ink } else { faint });
            // A square for one that just changed; a hollow one for a terminal that runs out of sight.
            let mark = Rect::from_center_size(pos2(r.left() + 6.0, r.top() + 10.0), Vec2::splat(4.0));
            if w.fresh {
                paint.rect_filled(mark, CornerRadius::ZERO, ink);
            } else if running && !here {
                paint.rect_stroke(mark, CornerRadius::ZERO, Stroke::new(1.0, faint), egui::StrokeKind::Inside);
            }
            if res.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui(|ui| _ = ui.label(w.tip())).clicked() && !here {
                go = Some(w.path.clone());
            }
        }
        if let Some(path) = go {
            self.open_worktree(path, ui.ctx());
        }
    }

    /// The worktrees of the project on screen, the main one first; none when it has only itself.
    pub(super) fn worktree_list(&self) -> Vec<Worktree> {
        let all = self.worktrees.as_ref().map(|w| w.list.lock().unwrap().clone()).unwrap_or_default();
        if self.root.as_ref().is_some_and(|r| all.iter().any(|w| w.path == *r)) { all } else { vec![] }
    }

    /// With Follow on, work that starts in another worktree of this project takes the patch there: an agent in a
    /// terminal of its own, in a worktree of its own, is still seen at work. Not while a file is open or something is
    /// dragged; then it waits. Only the start of work: going back to your own worktree, you stay there.
    pub(super) fn take_work(&mut self, view: Rect, now: f64, ctx: &egui::Context) {
        let news = self.worktrees.as_ref().map(|w| std::mem::take(&mut *w.work.lock().unwrap())).unwrap_or_default();
        for w in news.into_iter().filter(|w| self.root.as_ref() != Some(&w.tree)) {
            self.waiting = Some(w);
        }
        if !self.follow {
            self.waiting = None;
        }
        if self.open.is_some() || self.drag.is_some() || self.baking.is_some() {
            return;
        }
        let Some(w) = self.waiting.take().filter(|w| self.root.as_ref() != Some(&w.tree)) else { return };
        let level = crate::tree::common_dir(&w.files).to_string();
        let name = w.tree.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.open_project(w.tree, level, Some((view, now)), ctx);
        self.due = w.files;
        self.log.push((now, "work in", name));
    }

    /// Opens a worktree of this project on the same folder, if it has it.
    pub(super) fn open_worktree(&mut self, path: PathBuf, ctx: &egui::Context) {
        let level = if path.join(&self.level).is_dir() { self.level.clone() } else { String::new() };
        self.open_project(path, level, None, ctx);
    }

    /// Who hears about a device when it's put in context, if the terminal is there to take it.
    pub(super) fn listener(&self) -> Option<String> {
        self.side.running()?;
        Some(self.side.agent().unwrap_or("terminal").into())
    }

    /// Writes a file or folder into the prompt, and leaves it to the person to say what about it.
    pub(super) fn mention(&mut self, i: usize) {
        if self.listener().is_none() {
            return;
        }
        let Some(root) = &self.root else { return };
        let n = &self.scene.nodes[i];
        // A function is its lines of its file.
        let (on, start) = self.function_of(i).map_or((self.real(n.path()), None), |(f, s)| (f, Some(s)));
        let file = root.join(on);
        // As the agent would write it itself.
        let path = self.side.of.as_ref().and_then(|d| file.strip_prefix(d).ok()).unwrap_or(&file).to_string_lossy().into_owned();
        let path = if n.folder.is_some() { format!("{path}/") } else { path };
        let first = start.unwrap_or(0);
        let lines = n.facts.as_ref().map_or(0, |f| f.lines.len());
        let line = match (self.search.caret.filter(|_| self.open == Some(i)), start) {
            (Some(c), _) => format!("#L{}", first + c.line + 1),
            (None, Some(s)) => format!("#L{}-{}", s + 1, s + lines.max(1)),
            (None, None) => String::new(),
        };
        let spaced = path.contains(|c: char| c.is_whitespace() || "'\"$`\\&;()*?!|<>".contains(c));
        let text = match self.side.agent() {
            Some("claude") if spaced => format!("@\"{path}\"{line} "),
            Some("claude") => format!("@{path}{line} "),
            Some(_) => format!("{path}{} ", line.replace("#L", ":")),
            None if spaced => format!("'{}' ", path.replace('\'', "'\\''")),
            None => format!("{path} "),
        };
        if let Some(t) = &self.side.front.term {
            t.insert(&text);
            self.side.focused = true;
        }
    }

    #[cfg(test)]
    pub(super) fn at(&self, i: usize) -> Pos2 {
        let v = View { screen: Rect::from_min_size(pos2(1480.0 - self.size.x, 0.0), self.size), cam: self.cam };
        v.pos(self.scene.nodes[i].rect.center())
    }
}
