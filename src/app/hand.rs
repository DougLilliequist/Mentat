//! Devices where the person puts them: picking several, dragging them over the grid, and going back.

use super::*;
use crate::layout::{GRID, free_shift, snap};
use crate::scene::Spots;

pub enum Drag {
    /// Devices and where they stood, held at a point of the patch.
    Move { held: Vec<(usize, Pos2)>, from: Pos2, by: Vec2 },
    /// A frame drawn around the ones to pick.
    Frame { from: Pos2, to: Pos2 },
}

/// The levels of one project that someone arranged.
#[derive(Default)]
pub struct Hand {
    pub levels: BTreeMap<String, Spots>,
    /// What each level was before a change, or `None` when nobody had touched it.
    /// One step is the places of one or more levels before a change: a reset of every level is undone at once.
    undo: Vec<Vec<(String, Option<Spots>)>>,
}

impl Hand {
    /// One step to undo; the oldest go past 50.
    fn remember(&mut self, step: Vec<(String, Option<Spots>)>) {
        self.undo.push(step);
        if self.undo.len() > 50 {
            self.undo.remove(0);
        }
    }

    fn name(root: &Path) -> String {
        format!("arranged-{}.json", link::id(root))
    }

    fn file(root: &Path) -> PathBuf {
        home().join(Self::name(root))
    }

    pub fn load(root: &Path) -> Self {
        if cfg!(test) {
            return Self::default();
        }
        let text = std::fs::read_to_string(Self::file(root)).unwrap_or_default();
        Hand { levels: Self::parse(&text), undo: vec![] }
    }

    fn parse(text: &str) -> BTreeMap<String, Spots> {
        let levels: BTreeMap<String, BTreeMap<String, [f32; 2]>> = serde_json::from_str(text).unwrap_or_default();
        levels.into_iter().map(|(l, s)| (l, s.into_iter().map(|(id, at)| (id, snap(at.into()))).collect())).collect()
    }

    fn text(&self) -> String {
        let levels: BTreeMap<&String, BTreeMap<&String, [f32; 2]>> =
            self.levels.iter().map(|(l, s)| (l, s.iter().map(|(id, p)| (id, [p.x, p.y])).collect())).collect();
        serde_json::to_string_pretty(&levels).unwrap_or_default()
    }

    fn save(&self, root: &Path) {
        if cfg!(test) {
            return;
        }
        let _ = std::fs::create_dir_all(home());
        super::write_whole(&Self::name(root), self.text());
    }
}

impl App {
    /// Lays the level out again, and writes down where newcomers went on one that is arranged.
    pub(super) fn sync(&mut self, now: f64, intro: Intro) {
        // A file's level shows functions, and the plan is of files.
        let plan = if self.calls.is_some() { BTreeMap::new() } else { self.plan() };
        let (graph, tree) = match &self.calls {
            Some(c) => (&*c.graph, &c.tree),
            None => (&*self.graph, &self.tree),
        };
        self.scene.sync(graph, tree, &plan, &self.level, self.hand.levels.get(&self.level), (now, intro));
        if let Some(spots) = self.hand.levels.get_mut(&self.level) {
            let known = spots.len();
            for n in self.scene.nodes.iter().filter(|n| n.alive()) {
                spots.entry(n.id.clone()).or_insert(n.home.min);
            }
            if let Some(root) = self.root.as_ref().filter(|_| spots.len() > known) {
                self.hand.save(root);
            }
        }
    }

    /// Whether a press there takes hold of the device: anywhere on it from afar, only its title over readable code.
    fn handle(&self, i: usize, at: Pos2) -> bool {
        self.open.is_none() && (FONT * self.cam.zoom() < READABLE || at.y < self.scene.nodes[i].rect.top() + super::head(self.cam.zoom()))
    }

    /// Returns false when the drag is about the view instead.
    pub(super) fn dragging(&mut self, r: &egui::Response, v: View, now: f64) -> bool {
        let (ctrl, press) = r.ctx.input(|i| (i.modifiers.ctrl, i.pointer.press_origin()));
        if r.drag_started()
            && let Some(from) = press.map(|p| v.world(p))
        {
            let on = self.node_at(from, now).filter(|&i| self.handle(i, from));
            self.drag = match on {
                _ if ctrl && self.open.is_none() => Some(Drag::Frame { from, to: from }),
                Some(i) => {
                    let held = if self.pointed.contains(&i) { self.pointed.iter().copied().collect() } else { vec![i] };
                    Some(Drag::Move { held: held.into_iter().map(|i| (i, self.scene.nodes[i].home.min)).collect(), from, by: Vec2::ZERO })
                }
                None => None,
            };
        }
        let Some(mut drag) = self.drag.take() else { return false };
        if let Some(at) = r.interact_pointer_pos().map(|p| v.world(p)) {
            match &mut drag {
                Drag::Frame { from, to } => {
                    *to = at;
                    let frame = Rect::from_two_pos(*from, at);
                    self.selected = None;
                    self.pointed = self.scene.nodes.iter().enumerate().filter(|(_, n)| n.alive() && n.rect.intersects(frame)).map(|n| n.0).collect();
                }
                Drag::Move { held, from, by } => {
                    let want = snap((at - *from).to_pos2()).to_vec2();
                    if want != *by {
                        if *by == Vec2::ZERO && !self.changing() {
                            self.before_change();
                        }
                        *by = want;
                        self.put(held, want);
                    }
                }
            }
        }
        if r.dragged() {
            self.drag = Some(drag);
        } else if let Drag::Move { held, by, .. } = drag
            && by != Vec2::ZERO
        {
            // Let go on top of another, they end up beside it.
            let moving: Vec<Rect> = held.iter().map(|h| self.scene.nodes[h.0].home).collect();
            let others: Vec<Rect> =
                self.scene.nodes.iter().enumerate().filter(|(i, n)| n.alive() && held.iter().all(|h| h.0 != *i)).map(|n| n.1.home).collect();
            self.put(&held, by + free_shift(&moving, &others));
            self.keep_places();
        }
        true
    }

    fn changing(&self) -> bool {
        matches!(self.drag, Some(Drag::Move { .. }))
    }

    /// Where the frame is being drawn.
    pub(super) fn framed(&self) -> Option<Rect> {
        match self.drag {
            Some(Drag::Frame { from, to }) => Some(Rect::from_two_pos(from, to)),
            _ => None,
        }
    }

    pub(super) fn holding(&self) -> bool {
        matches!(self.drag, Some(Drag::Move { by, .. }) if by != Vec2::ZERO)
    }

    fn put(&mut self, held: &[(usize, Pos2)], by: Vec2) {
        for &(i, at) in held {
            let n = &mut self.scene.nodes[i];
            n.home = Rect::from_min_size(at + by, n.home.size());
            (n.target, n.rect) = (n.home, n.home);
        }
        self.scene.rewire();
    }

    fn before_change(&mut self) {
        self.hand.remember(vec![(self.level.clone(), self.hand.levels.get(&self.level).cloned())]);
    }

    /// From the first move on the whole level stays as it is, or the rest would shuffle with every new file.
    fn keep_places(&mut self) {
        let spots = self.hand.levels.entry(self.level.clone()).or_default();
        for n in self.scene.nodes.iter().filter(|n| n.alive()) {
            spots.insert(n.id.clone(), n.home.min);
        }
        if let Some(root) = &self.root {
            self.hand.save(root);
        }
    }

    /// Puts one device somewhere, as if it was dragged there.
    pub(super) fn settle(&mut self, i: usize, at: Pos2, now: f64) {
        self.before_change();
        self.keep_places();
        let id = self.scene.nodes[i].id.clone();
        if let Some(s) = self.hand.levels.get_mut(&self.level) {
            s.insert(id, at);
        }
        if let Some(root) = &self.root {
            self.hand.save(root);
        }
        self.sync(now, Intro::Live);
    }

    pub(super) fn arranged(&self) -> bool {
        self.hand.levels.contains_key(&self.level)
    }

    fn set_places(&mut self, level: String, spots: Option<Spots>, view: Rect, now: f64) {
        match spots {
            Some(s) => _ = self.hand.levels.insert(level.clone(), s),
            None => _ = self.hand.levels.remove(&level),
        }
        if let Some(root) = &self.root {
            self.hand.save(root);
        }
        if level == self.level {
            self.sync(now, Intro::Live);
            if self.fitted {
                self.fly = Some(self.fit(view));
            }
        }
    }

    /// Back to how Mentat would do it.
    pub(super) fn tidy(&mut self, view: Rect, now: f64) {
        if self.arranged() {
            self.before_change();
            self.set_places(self.level.clone(), None, view, now);
        }
    }

    /// Every level of the project back to the layout, as one step to undo.
    pub(super) fn tidy_all(&mut self, view: Rect, now: f64) {
        let all: Vec<_> = std::mem::take(&mut self.hand.levels).into_iter().map(|(l, s)| (l, Some(s))).collect();
        if all.is_empty() {
            return;
        }
        self.hand.remember(all);
        self.set_places(self.level.clone(), None, view, now);
    }

    pub(super) fn undo_move(&mut self, view: Rect, now: f64) {
        for (level, spots) in self.hand.undo.pop().unwrap_or_default() {
            self.set_places(level, spots, view, now);
        }
    }

    /// The grid, while something is held over it.
    pub(super) fn grid_dots(&self, seen: Rect, z: f32, c: Color32) -> Vec<Box2> {
        let step = GRID * (8.0 / (GRID * z)).ceil().max(1.0);
        let (a, b) = ((seen.min / step).floor() * step, seen.max);
        let dot = Vec2::splat(1.5 / z);
        let (cols, rows) = (((b.x - a.x) / step) as usize + 1, ((b.y - a.y) / step) as usize + 1);
        (0..cols * rows).map(|k| Box2::new(Rect::from_center_size(a + vec2((k % cols) as f32, (k / cols) as f32) * step, dot), 1.0, c)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_survive_the_disk() {
        let mut h = Hand::default();
        h.levels.insert("src".into(), [("src/a.js".to_string(), pos2(40.0, -60.0))].into());
        assert_eq!(Hand::parse(&h.text()), h.levels);
        assert!(Hand::parse("not json").is_empty());
    }
}
