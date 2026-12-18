//! The map, above the top level: the whole project at once, as in an RTS (`crate::terrain`). Drag, scroll,
//! or hold the pointer at the window's edge to move over it. A click picks a building and shows what it
//! imports and what imports it; a double-click goes down into a region, or to a building's folder.

use super::*;
use crate::terrain::{Terrain, lay};

/// Points a second the view moves while the pointer is at the edge of the window.
const EDGE_SPEED: f32 = 900.0;
/// How near the edge that is.
const EDGE: f32 = 12.0;

pub struct Map {
    pub land: Terrain,
    hover: Option<Spot>,
    pub picked: Option<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Spot {
    Building(usize),
    Region(usize),
}

impl Map {
    fn spot(&self, w: Pos2) -> Option<Spot> {
        self.land.building_at(w).map(Spot::Building).or_else(|| self.land.region_at(w).map(Spot::Region))
    }

    fn path(&self, s: Spot) -> &str {
        match s {
            Spot::Building(i) => &self.land.buildings[i].path,
            Spot::Region(i) => &self.land.regions[i].path,
        }
    }
}

impl App {
    /// Out to the map, from where this level is on it.
    pub(super) fn open_map(&mut self, view: Rect) {
        if self.map.is_some() || self.root.is_none() {
            return;
        }
        match self.fitted || self.open.is_some() {
            true => self.cams.remove(&self.level),
            false => self.cams.insert(self.level.clone(), self.fly.unwrap_or(self.cam)),
        };
        self.leave_scene();
        let map = Map { land: lay(&self.graph), hover: None, picked: None };
        let here = map.land.rect_of(&self.level).unwrap_or(map.land.bounds);
        self.map = Some(map);
        // The level was the size of the window; it shrinks into its place.
        self.cam = self.show(here, view, 100.0, false);
        self.fit_all(view);
    }

    /// The project changed under the map.
    pub(super) fn relay_map(&mut self) {
        if let Some(m) = &mut self.map {
            (m.land, m.hover, m.picked) = (lay(&self.graph), None, None);
        }
    }

    /// Where `path` is on the map, on screen; for the way down from it.
    pub(super) fn map_door(&self, path: &str, view: Rect) -> Option<Rect> {
        let r = self.map.as_ref()?.land.rect_of(path)?;
        Some(View { screen: view, cam: self.cam }.rect(r))
    }

    /// Returns whether it wants another frame.
    pub(super) fn map_input(&mut self, ui: &mut egui::Ui, view: Rect, now: f64, dt: f32) -> bool {
        let ctx = ui.ctx().clone();
        let v = View { screen: view, cam: self.cam };
        let r = ui.interact(canvas(view), ui.id().with("map"), Sense::click_and_drag());
        let pointer = r.hover_pos();
        if self.search_keys(&ctx, view, now) || self.map.is_none() {
            return false;
        }
        let Some(m) = &mut self.map else { return false };
        m.hover = pointer.and_then(|p| m.spot(v.world(p)));
        let mut busy = false;

        if r.dragged() {
            self.cam.center -= r.drag_delta() * self.cam.span;
            (self.fly, self.fitted) = (None, false);
        }
        let (scroll, pinch) = ctx.input(|i| (i.smooth_scroll_delta(), i.zoom_delta()));
        if let Some(p) = pointer
            && (scroll.y != 0.0 || pinch != 1.0)
        {
            let factor = pinch * (scroll.y * 0.004).exp();
            let at = v.world(p);
            self.cam.span = (self.cam.span / factor).clamp(1.0 / 8.0, self.fit(view).span * 1.6);
            self.cam.center = at - (p - view.center()) * self.cam.span;
            (self.fly, self.fitted) = (None, false);
        }
        // At the edge of the window, as in an RTS. Not at an edge the terminal shares.
        let window = ctx.content_rect();
        let at_edge = ctx.input(|i| i.pointer.hover_pos()).filter(|p| view.contains(*p) && !r.dragged() && ctx.input(|i| i.focused));
        if let Some(p) = at_edge {
            let side = |near: bool, far: bool| if near { -1.0 } else if far { 1.0 } else { 0.0 };
            let way = vec2(side(p.x < window.left() + EDGE, p.x > window.right() - EDGE), side(p.y < window.top() + EDGE, p.y > window.bottom() - EDGE));
            if way != Vec2::ZERO {
                let was = self.cam.center;
                let bounds = self.map.as_ref().map_or(Rect::NOTHING, |m| m.land.bounds);
                let to = self.cam.center + way.normalized() * EDGE_SPEED * dt * self.cam.span;
                self.cam.center = to.clamp(bounds.min, bounds.max);
                (self.fly, self.fitted) = (None, false);
                // Until it reaches the end of the map.
                busy = self.cam.center != was;
            }
        }

        let Some(m) = &mut self.map else { return busy };
        let hover = m.hover;
        if r.double_clicked() {
            match hover {
                Some(Spot::Region(i)) => {
                    let dir = m.land.regions[i].path.clone();
                    self.goto(&dir, view, now);
                }
                Some(Spot::Building(i)) => {
                    let file = m.land.buildings[i].path.clone();
                    self.goto(parent(&file), view, now);
                    self.reveal(&file, view, now);
                }
                None => {}
            }
            return true;
        }
        if r.clicked() {
            m.picked = match hover {
                Some(Spot::Building(i)) => Some(i),
                _ => None,
            };
        }
        if hover.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let key = |k| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
        if key(Key::Escape) || key(Key::M) {
            if m.picked.take().is_none() {
                // Back down to the level it came from.
                let level = self.level.clone();
                self.goto(&level, view, now);
            }
            return true;
        }
        if key(Key::F) {
            self.fit_all(view);
        }
        if key(Key::T) {
            self.flip_theme(&ctx);
        }
        busy
    }

    pub(super) fn map_draw(&self, ui: &egui::Ui, view: Rect, p: &Palette) {
        let Some(m) = &self.map else { return };
        let v = View { screen: view, cam: self.cam };
        let z = self.cam.zoom();
        let seen = Rect::from_min_max(v.world(view.min), v.world(view.max));
        let mut frame = Frame::default();
        // Higher ground is lighter, a step for each folder deeper.
        for r in m.land.regions.iter().filter(|r| r.rect.intersects(seen)) {
            let ground = mix(p.bg, p.head, (0.25 + r.depth as f32 * 0.18).min(0.95));
            frame.back.push(Box2::new(r.rect, 1.0, ground).stroke(1.0, p.edge));
        }
        let picked = m.picked.map(|i| m.land.buildings[i].path.as_str());
        let hovered = match m.hover {
            Some(Spot::Building(i)) => Some(m.land.buildings[i].path.as_str()),
            _ => None,
        };
        // What the picked building imports, and what imports it.
        let near: BTreeSet<&str> = picked
            .map(|f| self.graph.edges.keys().filter(|k| k.2 == Wire::Import && (k.0 == f || k.1 == f)).map(|k| if k.0 == f { k.1.as_str() } else { k.0.as_str() }).collect())
            .unwrap_or_default();
        let lit = self.lit_files();
        for b in m.land.buildings.iter().filter(|b| b.rect.intersects(seen)) {
            let on = picked == Some(b.path.as_str());
            let dim = lit.as_ref().is_some_and(|l| !l.contains(b.path.as_str())) || (picked.is_some() && !on && !near.contains(b.path.as_str()));
            let fill = match () {
                _ if on => p.fg,
                _ if b.broken => p.bad_head,
                _ if dim => mix(p.bg, p.body, 0.6),
                _ => p.body,
            };
            let edge = if hovered == Some(b.path.as_str()) || on { p.fg } else if b.broken { p.bad } else { p.edge };
            frame.front.push(Box2::new(b.rect, 1.0, fill).stroke(1.0, edge));
        }
        if let Some(f) = picked {
            let at = |path: &str| m.land.rect_of(path).map(|r| r.center());
            for k in self.graph.edges.keys().filter(|k| k.2 == Wire::Import && (k.0 == f || k.1 == f)) {
                if let (Some(a), Some(b)) = (at(&k.0), at(&k.1)) {
                    frame.wires.push(Wire2::new(a, b, [0.0, 1.0], 1.0, CordStyle::Solid, p.fg, p.fg).piece(a, b, 0.0));
                }
            }
        }
        ui.painter().add(gpu::callback(view, frame, self.cam.center, z, ui.ctx().pixels_per_point(), self.motion.crisp()));

        // Names, where they fit.
        let paint = ui.painter();
        let crisp = self.motion.crisp();
        let project = self.root.as_ref().and_then(|r| r.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // Close in, a region's name sits in the band above what it holds. Far out that band is too thin, and
        // names go on plates in the middle, as on a map: the shallowest first, and none over another.
        let band = crate::terrain::TOP * z;
        let mut order: Vec<&crate::terrain::Region> = m.land.regions.iter().filter(|r| r.rect.intersects(seen)).collect();
        order.sort_by_key(|r| r.depth);
        let mut plates: Vec<Rect> = vec![];
        // A region that holds others has its plate on its top edge, as a tab; one of files only, in its middle.
        let holders: HashSet<&str> = m.land.regions.iter().filter(|r| r.depth > 0).map(|r| parent(&r.path)).collect();
        for r in order {
            let s = v.rect(r.rect);
            let name = if r.path.is_empty() { project.as_str() } else { file_name(&r.path) };
            let ink = if r.depth == 0 { p.mute } else { p.fg };
            if band >= 17.0 {
                if s.width() < 64.0 {
                    continue;
                }
                let size = (band - 5.0).min(12.0);
                let clip = paint.with_clip_rect(s.shrink(2.0).intersect(paint.clip_rect()));
                Ink::line(&clip, name, size, medium, ink).draw(&clip, s.min + vec2(7.0, (band - size) * 0.45), crisp);
                continue;
            }
            if r.depth == 0 {
                continue;
            }
            let ink = Ink::line(paint, name, 12.0, medium, p.fg);
            let size = ink.size_now() + vec2(12.0, 6.0);
            let plate = match holders.contains(r.path.as_str()) {
                true => Rect::from_min_size(s.min + vec2(8.0, -size.y * 0.5), size),
                false => Rect::from_center_size(s.center(), size),
            };
            if plate.width() > s.width() - 16.0 || plate.height() > s.height() - 8.0 || plates.iter().any(|q| q.intersects(plate.expand(3.0))) {
                continue;
            }
            paint.rect(plate, CornerRadius::ZERO, p.bg, Stroke::new(1.0, p.edge), StrokeKind::Inside);
            ink.draw(paint, plate.min + vec2(6.0, 3.0), crisp);
            plates.push(plate);
        }
        for b in m.land.buildings.iter().filter(|b| b.rect.intersects(seen)) {
            let s = v.rect(b.rect);
            let size = (5.0 * z).min(11.0);
            if size < 6.5 || s.width() < 46.0 {
                continue;
            }
            let on = picked == Some(b.path.as_str());
            let clip = paint.with_clip_rect(s.shrink(3.0).intersect(paint.clip_rect()));
            let ink = if on { p.bg } else if b.broken { p.bad } else { p.fg };
            Ink::line(&clip, file_name(&b.path), size, mono, ink).draw(&clip, s.min + vec2(4.0, 4.0) * z, crisp);
        }
    }

    /// For the footer.
    pub(super) fn map_hint(&self) -> Option<String> {
        let m = self.map.as_ref()?;
        Some(match m.hover {
            Some(s) if !m.path(s).is_empty() => format!("{}   double-click to go there", m.path(s)),
            _ => "drag, scroll, or hold the pointer at the edge to move   click a building for its imports   double-click to go down   Esc back".into(),
        })
    }

    /// Files the filter at the top picks, or `None` for all of them.
    fn lit_files(&self) -> Option<BTreeSet<&str>> {
        let pick = |f: &dyn Fn(&crate::resolve::NodeInfo) -> bool| Some(self.graph.nodes.iter().filter(|n| f(n.1)).map(|n| n.0.as_str()).collect());
        match self.filter {
            Filter::All => None,
            Filter::Broken => pick(&|n| !n.problems.is_empty()),
            Filter::Emitters => pick(&|n| !n.facts.emits.is_empty() || n.facts.posts || !n.facts.listens.is_empty()),
        }
    }
}
