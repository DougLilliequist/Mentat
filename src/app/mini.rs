//! A map of the whole level in the bottom right corner, there while the view shows only part of it.
//! A click moves the view there, and a drag pulls the view around.

use super::*;

/// The most room the map takes.
const MAP: Vec2 = vec2(200.0, 132.0);
const PAD: f32 = 6.0;

impl App {
    /// Where the map sits, and the part of the patch it stands for.
    pub(super) fn map_area(&self, view: Rect) -> Option<(Rect, Rect)> {
        let all = self.scene.nodes.iter().filter(|n| n.alive()).map(|n| n.rect).reduce(Rect::union)?;
        let canvas = canvas(view);
        let scale = (MAP.x / all.width().max(1.0)).min(MAP.y / all.height().max(1.0));
        let size = (all.size() * scale + Vec2::splat(PAD * 2.0)).max(Vec2::splat(48.0));
        // Beside the panel when one is open, so the two never meet.
        let right = view.right() - MARGIN - if self.selected.is_some() { PANEL + MARGIN } else { 0.0 };
        let map = Rect::from_min_max(pos2(right - size.x, canvas.bottom() - 12.0 - size.y), pos2(right, canvas.bottom() - 12.0));
        // Beside a terminal there may be no room that the patch doesn't need more.
        let roomy = map.left() > view.left() + view.width() * 0.45 && map.top() > canvas.top() + canvas.height() * 0.35;
        roomy.then_some((map, all))
    }

    /// The part of the patch between header and footer.
    pub(super) fn seen(&self, view: Rect) -> Rect {
        let (v, c) = (View { screen: view, cam: self.cam }, canvas(view));
        Rect::from_min_max(v.world(c.min), v.world(c.max))
    }

    /// Returns whether it wants another frame.
    pub(super) fn minimap(&mut self, ui: &mut egui::Ui, view: Rect, p: &Palette, dt: f32) -> bool {
        let Some((map, all)) = self.map_area(view) else {
            self.mini = 0.0;
            return false;
        };
        let seen = self.seen(view);
        // Nothing to find on it while everything is in view, or a file is open to read.
        let want = if self.open.is_none() && self.baking.is_none() && !seen.contains_rect(all) { 1.0 } else { 0.0 };
        self.mini += (want - self.mini) * (1.0 - (-dt * 12.0).exp());
        let mut busy = (want - self.mini).abs() > 0.02;
        if !busy {
            self.mini = want;
        }
        if self.mini == 0.0 {
            return busy;
        }

        let inner = map.shrink(PAD);
        let scale = (inner.width() / all.width().max(1.0)).min(inner.height() / all.height().max(1.0));
        let at = |w: Pos2| inner.center() + (w - all.center()) * scale;
        let paint = ui.painter().with_clip_rect(map);
        paint.rect(map, CornerRadius::ZERO, p.bg, Stroke::new(1.0, p.edge), StrokeKind::Inside);

        // One mesh for all of them: a level of three.js has thousands.
        let lit = self.lit(None);
        let mut mesh = egui::Mesh::default();
        for (i, n) in self.scene.nodes.iter().enumerate().filter(|n| n.1.alive()) {
            let r = Rect::from_min_max(at(n.rect.min), at(n.rect.max));
            let r = Rect::from_center_size(r.center(), r.size().max(Vec2::splat(1.5)));
            let c = if self.selected == Some(i) || self.pointed.contains(&i) {
                p.fg
            } else if !n.problems.is_empty() {
                p.bad
            } else if lit.as_ref().is_some_and(|l| !l.contains(&i)) || n.ghost.is_some() {
                p.rule
            } else {
                p.cord
            };
            mesh.add_colored_rect(r, c);
        }
        paint.add(mesh);

        // Close in, the view would be a dot on the map.
        let frame = Rect::from_min_max(at(seen.min), at(seen.max));
        let frame = Rect::from_center_size(frame.center(), frame.size().max(Vec2::splat(6.0)));
        // The one see-through thing: on a map this small, dots over the devices read as noise.
        // ast-grep-ignore: no-blended-fades
        paint.rect_filled(frame, CornerRadius::ZERO, p.fg.gamma_multiply(0.14));
        paint.rect_stroke(frame, CornerRadius::ZERO, Stroke::new(1.0, p.fg), StrokeKind::Inside);
        self.dots.fill(ui.painter(), map, 1.0 - self.mini, p.bg);
        if self.mini < 0.5 {
            return busy;
        }

        let res = ui.interact(map, ui.id().with("map"), Sense::click_and_drag());
        res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Map"));
        // The view's middle is the canvas's, which header and footer move off the window's.
        let middle = |m: Pos2| all.center() + (m - inner.center()) / scale - (canvas(view).center() - view.center()) * self.cam.span;
        let pointer = res.interact_pointer_pos();
        if res.drag_started()
            && let Some(m) = pointer.filter(|m| !frame.contains(*m))
        {
            // Grabbed outside the frame: the frame comes to the pointer first.
            self.cam.center = middle(m);
        } else if res.dragged() {
            self.cam.center += res.drag_delta() / scale;
        }
        if res.dragged() || res.drag_started() {
            (self.fly, self.fitted, busy) = (None, false, true);
        } else if res.clicked()
            && let Some(m) = pointer
        {
            (self.fly, self.fitted, busy) = (Some(Cam { center: middle(m), span: self.cam.span }), false, true);
        }
        res.on_hover_cursor(if ui.input(|i| i.pointer.primary_down()) { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        busy
    }
}
