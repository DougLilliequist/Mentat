//! Focus: one file fills the patch's part of the window, with nothing else in it. Esc or Close goes back.
//! It is the open file grown, so finding, the caret and declarations work in it as they do there.

use super::*;

/// How it was before.
#[derive(Clone, Copy)]
pub struct Before {
    cam: Cam,
    /// The file was open already, and stays open after.
    was_open: bool,
}

/// Code as large as in an open file.
const ZOOM: f32 = 15.0 / FONT;

impl App {
    pub(super) fn focused(&self) -> Option<usize> {
        self.open.filter(|_| self.focus.is_some())
    }

    /// The box, as big as the patch's part of the window, from where the file stands.
    pub(super) fn filling(&self, i: usize, view: Rect) -> Rect {
        Rect::from_min_size(self.scene.nodes[i].home.min, self.space(view, false) / ZOOM)
    }

    fn focus_cam(&self, i: usize, view: Rect) -> Cam {
        self.show(self.filling(i, view), view, ZOOM, false)
    }

    /// Into focus on the open or selected file, or out of it.
    pub(super) fn toggle_focus(&mut self, view: Rect) {
        if self.focus.is_some() {
            return self.unfocus();
        }
        let Some(i) = self.open.or(self.selected).filter(|&i| self.scene.nodes[i].facts.is_some()) else { return };
        let focus = Before { cam: self.fly.unwrap_or(self.cam), was_open: self.open == Some(i) };
        if !focus.was_open {
            self.open_node(i, view);
        }
        self.focus = Some(focus);
        self.scene.nodes[i].target = self.filling(i, view);
        self.fly = Some(self.focus_cam(i, view));
        self.fitted = false;
    }

    pub(super) fn unfocus(&mut self) {
        let Some(f) = self.focus.take() else { return };
        if !f.was_open {
            (self.open, self.back) = (None, None);
        }
        self.fly = Some(f.cam);
    }

    /// The window changed size: the box follows.
    pub(super) fn refocus(&mut self, view: Rect) {
        if let Some(i) = self.focused() {
            self.fly = Some(self.focus_cam(i, view));
        }
    }

    /// Close, where the box's head names its language otherwise.
    pub(super) fn focus_ui(&mut self, ui: &mut egui::Ui, view: Rect, p: &Palette) {
        let Some(i) = self.focused() else { return };
        let r = View { screen: view, cam: self.cam }.rect(self.scene.nodes[i].rect);
        let head = Rect::from_min_size(r.min, vec2(r.width(), super::head(self.cam.zoom()) * self.cam.zoom()));
        if head.height() < 16.0 || !view.contains(head.right_center()) {
            return;
        }
        let paint = ui.painter();
        let at = pos2(head.right() - 16.0, head.center().y);
        let keys = paint.layout_no_wrap("Esc".into(), mono(11.0), Color32::PLACEHOLDER);
        let word = paint.layout_no_wrap("Close".into(), sans(13.0), Color32::PLACEHOLDER);
        let both = Align2::RIGHT_CENTER.anchor_size(at, vec2(word.size().x + 8.0 + keys.size().x, word.size().y));
        let res = ui.interact(both.expand2(vec2(8.0, 8.0)), ui.id().with("unfocus"), Sense::click());
        res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close"));
        // The head of a picked device is light, as its labels know.
        let (ink, faint) = if self.selected == Some(i) { (p.bg, mix(p.fg, p.bg, 0.6)) } else { (p.fg, p.mute) };
        let color = if res.hovered() { ink } else { faint };
        paint.galley_with_override_text_color(pos2(both.left(), both.center().y - word.size().y * 0.5), word, color);
        paint.galley_with_override_text_color(pos2(both.right() - keys.size().x, both.center().y - keys.size().y * 0.5), keys, faint);
        if res.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.unfocus();
        }
    }
}
