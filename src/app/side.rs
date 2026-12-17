//! The optional terminal beside the patch, and the patch keeping to whatever the agent selected in it
//! is working on. Closed, none of this runs: Mentat is a viewer first.

use super::*;
use crate::herdr::{self, Agent};
use crate::term::{Look, Term};
use eframe::egui::{Event, EventFilter, Modifiers};

/// The patch keeps at least this much.
const ROOM: f32 = 480.0;
/// Projects that stay linked out of sight, so going back to an agent is instant.
const KEPT: usize = 5;

#[derive(Default)]
pub struct Side {
    pub on: bool,
    pub focused: bool,
    width: f32,
    /// What to run instead of herdr or a shell.
    command: Option<String>,
    pub term: Option<Term>,
    failed: Option<String>,
    agents: Option<Receiver<Agent>>,
    pub agent: Option<Agent>,
    /// Where the person was looking, per pane.
    spots: HashMap<String, (PathBuf, String)>,
    /// They chose a project themselves, so leave it until they go to another agent.
    pinned: bool,
    was_focused: bool,
    resizing: bool,
}

impl Side {
    pub fn new(command: Option<String>) -> Self {
        let s = settings();
        Side { on: command.is_some() || s["terminal"] == true, focused: command.is_some(), width: s["terminal_width"].as_f64().unwrap_or(640.0) as f32, command, ..Default::default() }
    }

    #[cfg(test)]
    pub fn screen(&self) -> String {
        self.term.as_ref().map(Term::text).unwrap_or_default()
    }

    #[cfg(test)]
    pub fn ended(&self) -> bool {
        self.term.as_ref().is_some_and(|t| t.over)
    }

    /// The program to run, and whether it's herdr.
    fn program(&self) -> ((String, Vec<String>), bool) {
        let shell = std::env::var("SHELL").unwrap_or("/bin/sh".into());
        match (&self.command, herdr::program()) {
            (Some(c), _) => ((shell, vec!["-c".into(), c.clone()]), false),
            (None, Some(p)) => ((p.to_string_lossy().into_owned(), vec![]), true),
            (None, None) => ((shell, vec!["-l".into()]), false),
        }
    }
}

/// Everything about one linked project, for when another one takes its place on screen.
#[derive(Default)]
pub struct Desk {
    shared: Shared,
    server: Option<Server>,
    pub root: Option<PathBuf>,
    updates: Option<Receiver<Update>>,
    /// What came in meanwhile.
    pub fresh: Option<Arc<Graph>>,
    baking: Option<(usize, usize)>,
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
    selected: Option<usize>,
    open: Option<usize>,
    pointed: BTreeSet<usize>,
    log: Vec<(f64, &'static str, String)>,
    hand: hand::Hand,
    wishes: wish::Wishes,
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
        swap(&mut self.whole, &mut d.whole);
        swap(&mut self.graph, &mut d.graph);
        swap(&mut self.hidden, &mut d.hidden);
        swap(&mut self.plan_seen, &mut d.plan_seen);
        swap(&mut self.tree, &mut d.tree);
        swap(&mut self.level, &mut d.level);
        swap(&mut self.scene, &mut d.scene);
        swap(&mut self.cams, &mut d.cams);
        swap(&mut self.back, &mut d.back);
        swap(&mut self.selected, &mut d.selected);
        swap(&mut self.open, &mut d.open);
        swap(&mut self.pointed, &mut d.pointed);
        swap(&mut self.log, &mut d.log);
        swap(&mut self.hand, &mut d.hand);
        swap(&mut self.wishes, &mut d.wishes);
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
        self.side.on = !self.side.on;
        self.side.focused = self.side.on;
        if !self.side.on {
            // The agents themselves live on in herdr.
            (self.side.term, self.side.agents, self.side.agent, self.side.failed) = (None, None, None, None);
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
                        Event::Key { key, modifiers: m, .. } => !m.command || m.ctrl || (!m.alt && matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::Backspace)),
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
            match &mut self.side.term {
                Some(t) if !t.over => t.keys(keys, &ctx),
                _ if again => (self.side.term, self.side.failed) = (None, None),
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
        if self.side.term.is_none() && self.side.failed.is_none() {
            let (command, herdr) = self.side.program();
            match Term::start(command, self.root.clone(), &ctx) {
                Ok(t) => self.side.term = Some(t),
                Err(e) => self.side.failed = Some(e.to_string()),
            }
            if herdr && self.side.agents.is_none() {
                self.follow_agents(herdr::socket(), &ctx);
            }
        }
        // Holds the keyboard focus.
        ui.interact(rect, ui.id().with("terminal"), Sense::click());
        let hovered = ui.rect_contains_pointer(rect) && !self.side.resizing;
        let paint = ui.painter().with_clip_rect(rect);
        paint.rect_filled(rect, CornerRadius::ZERO, p.bg);
        if let Some(t) = &mut self.side.term {
            t.step(&ctx, &look);
            t.mouse(ui, rect, hovered);
            if self.side.focused != self.side.was_focused {
                t.focus(self.side.focused);
                self.side.was_focused = self.side.focused;
            }
            t.draw(ui, rect, &mono(13.0), &look, self.side.focused && !t.over);
        }
        let note = match (&self.side.failed, &self.side.term) {
            (Some(e), _) => Some(format!("It didn't start: {e}. Enter tries again.")),
            (_, Some(t)) if t.over => Some("It ended. Enter starts it again.".into()),
            _ => None,
        };
        if let Some(n) = note {
            let r = Rect::from_min_max(pos2(rect.left(), rect.bottom() - FOOTER), rect.max);
            paint.rect_filled(r, CornerRadius::ZERO, p.bg);
            paint.text(pos2(r.left() + crate::term::PAD, r.center().y), Align2::LEFT_CENTER, n, mono(11.0), p.mute);
        }
        ui.painter().vline(rect.right(), rect.y_range(), Stroke::new(1.0, if self.side.resizing || self.side.focused { mix(p.rule, p.fg, 0.35) } else { p.rule }));
    }

    pub(super) fn follow_agents(&mut self, socket: PathBuf, ctx: &egui::Context) {
        let wake = ctx.clone();
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        self.side.agents = Some(herdr::follow(socket, home, move || wake.request_repaint()));
    }

    /// The person chose this project, whatever the agent is doing.
    pub(super) fn pin(&mut self) {
        self.side.pinned = self.side.agents.is_some();
    }

    /// Keeps the patch on what the selected agent is working on.
    pub(super) fn keep_to_agent(&mut self, view: Rect, now: f64, ctx: &egui::Context) {
        let Some(a) = self.side.agents.as_ref().and_then(|r| r.try_iter().last()) else { return };
        if a.pane.is_empty() || self.side.agent.as_ref() == Some(&a) {
            return;
        }
        let before = self.side.agent.replace(a.clone());
        let other = before.as_ref().is_none_or(|b| b.pane != a.pane);
        if other {
            if let (Some(b), Some(root)) = (before, &self.root) {
                self.side.spots.insert(b.pane, (root.clone(), self.level.clone()));
            }
            self.side.pinned = false;
        }
        if self.side.pinned {
            return;
        }
        let Some(root) = a.work.project.clone() else {
            // An agent that hasn't touched any code has none to show. A shell says nothing either way.
            if other && a.name.is_some() {
                self.show_project(None);
            }
            return;
        };
        if !other && self.root.as_ref() == Some(&root) {
            return;
        }
        let spot = self.side.spots.get(&a.pane).filter(|s| s.0 == root).map(|s| s.1.clone());
        let level = spot.unwrap_or_else(|| {
            let at = a.work.at.as_deref().and_then(|p| p.strip_prefix(&root).ok()).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            if a.work.files.is_empty() && !Path::new(&at).extension().is_some_and(|_| Lang::of(Path::new(&at)).is_some()) { at } else { parent(&at).to_string() }
        });
        self.open_project(root, level, Some((view, now)), ctx);
    }

    /// Who hears about a device when it's put in context, if the terminal is there to take it.
    pub(super) fn listener(&self) -> Option<String> {
        self.side.term.as_ref().filter(|t| !t.over)?;
        Some(self.side.agent.as_ref().and_then(|a| a.name.clone()).unwrap_or("terminal".into()))
    }

    /// Writes a file or folder into the prompt, and leaves it to the person to say what about it.
    pub(super) fn mention(&mut self, i: usize) {
        if self.listener().is_none() {
            return;
        }
        let Some(root) = &self.root else { return };
        let n = &self.scene.nodes[i];
        let agent = self.side.agent.as_ref();
        let file = root.join(n.path());
        // As the agent would write it itself.
        let path = agent.and_then(|a| file.strip_prefix(a.dir.as_ref()?).ok()).unwrap_or(&file).to_string_lossy().into_owned();
        let path = if n.folder.is_some() { format!("{path}/") } else { path };
        let line = self.search.caret.filter(|_| self.open == Some(i)).map(|c| format!("#L{}", c.line + 1)).unwrap_or_default();
        let spaced = path.contains(|c: char| c.is_whitespace() || "'\"$`\\&;()*?!|<>".contains(c));
        let text = match agent.and_then(|a| a.name.as_deref()) {
            Some("claude") if spaced => format!("@\"{path}\"{line} "),
            Some("claude") => format!("@{path}{line} "),
            Some(_) => format!("{path}{} ", line.replace("#L", ":")),
            None if spaced => format!("'{}' ", path.replace('\'', "'\\''")),
            None => format!("{path} "),
        };
        if let Some(t) = &self.side.term {
            t.insert(&text);
            self.side.focused = true;
        }
    }

    #[cfg(test)]
    pub(super) fn at(&self, i: usize) -> Pos2 {
        let v = View { screen: Rect::from_min_size(pos2(1480.0 - self.size.x, 0.0), self.size), cam: self.cam };
        v.pos(self.scene.nodes[i].rect.center())
    }

    /// Files the selected agent is editing in this project, as the patch names them.
    pub(super) fn agent_files(&self) -> Vec<(String, String)> {
        let Some(a) = self.side.agent.as_ref().filter(|a| a.status == "working") else { return vec![] };
        let (Some(name), Some(root)) = (&a.name, &self.root) else { return vec![] };
        a.work.files.iter().filter_map(|f| f.strip_prefix(root).ok()).map(|f| (f.to_string_lossy().replace('\\', "/"), name.clone())).collect()
    }
}
