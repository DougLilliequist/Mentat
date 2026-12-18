//! Finding and going places from the keyboard, on IntelliJ's shortcuts:
//! a bar inside the open file, and a list for everything wider.

use super::*;
use crate::find::{self, Hit};
use eframe::egui::{Frame as Boxed, Modifiers, TextEdit};

/// The bar in the open file.
#[derive(Default)]
pub struct Bar {
    pub query: String,
    whole: bool,
    pub hits: Vec<Hit>,
    pub at: usize,
    /// What the hits were made from.
    made: (usize, String),
    grab: bool,
    pub typing: bool,
}

#[derive(Clone, PartialEq)]
pub enum Ask {
    Files,
    Recent,
    /// Text in every file of a folder, "" being the project.
    Text(String),
    /// Whole words, for finding usages.
    Usages,
    Symbols,
    Line,
}

struct Row {
    /// Goes after the text, muted.
    place: String,
    text: String,
    /// Bytes of `text` to bring out.
    mark: Option<(usize, usize)>,
    path: String,
    hit: Option<Hit>,
}

/// The list in the middle.
pub struct List {
    ask: Ask,
    query: String,
    rows: Vec<Row>,
    at: usize,
    /// Rows scrolled past.
    top: usize,
    stale: bool,
    grab: bool,
}

#[derive(Default)]
pub struct Search {
    pub bar: Option<Bar>,
    pub list: Option<List>,
    /// The word last clicked in the open file, which is what ⌘B and ⌥F7 are about.
    pub caret: Option<Hit>,
    visits: Vec<(String, usize)>,
    visit: usize,
    /// On the way somewhere, which is one visit however many steps it takes.
    jumping: bool,
    last_text: String,
    /// Shift on its own: when it went down, and when it was last tapped.
    shift: (Option<f64>, f64),
}

const ROWS: usize = 14;
const ROW: f32 = 24.0;

impl App {
    /// The open file's path, unless nothing is open.
    fn reading_path(&self) -> Option<String> {
        self.open.map(|i| self.scene.nodes[i].id.clone())
    }

    fn top_line(&self) -> usize {
        self.open.map_or(0, |i| (self.scene.nodes[i].scroll.y / LINE).round() as usize)
    }

    /// Brings a line of the open file into view, and the hit on it if the line is long.
    pub(super) fn scroll_to(&mut self, line: usize, hit: Option<Hit>) {
        let Some(i) = self.open else { return };
        let n = &mut self.scene.nodes[i];
        let Some(f) = n.facts.clone() else { return };
        let room = vec2(WIDTH - 24.0, n.target.height() - HEAD - BODY_PAD * 2.0);
        let y = line as f32 * LINE;
        if y < n.scroll.y + LINE * 2.0 || y > n.scroll.y + room.y - LINE * 4.0 {
            n.scroll.y = (y - room.y * 0.35).clamp(0.0, (f.lines.len() as f32 * LINE - room.y).max(0.0));
        }
        if let Some(h) = hit
            && let Some(l) = f.lines.get(h.line)
        {
            let x = |b: usize| l.text[..b.min(l.text.len())].chars().count() as f32 * FONT * 0.6;
            if x(h.end) > n.scroll.x + room.x || x(h.start) < n.scroll.x {
                n.scroll.x = (x(h.end) - room.x * 0.7).max(0.0);
            }
        }
    }

    /// Opens a file wherever it is, at a place in it.
    pub(super) fn go_to(&mut self, path: &str, hit: Option<Hit>, view: Rect, now: f64) {
        // Coming back lands where the person left, not where they arrived.
        if let Some(open) = self.reading_path() {
            let line = self.search.caret.map_or(self.top_line(), |h| h.line);
            let s = &mut self.search;
            if let Some(v) = s.visits.get_mut(s.visit).filter(|v| v.0 == open) {
                v.1 = line;
            }
        }
        if self.reading_path().as_deref() != Some(path) {
            self.reveal(path, view, now);
            match self.selected {
                Some(i) if self.scene.nodes[i].facts.is_some() => {
                    self.search.jumping = true;
                    self.open_node(i, view);
                    self.search.jumping = false;
                }
                _ => return,
            }
        }
        if let Some(h) = hit {
            self.scroll_to(h.line, Some(h));
            self.search.caret = Some(h);
        }
        self.remember();
    }

    /// Notes where the person is, for going back.
    fn remember(&mut self) {
        let Some(path) = self.reading_path() else { return };
        let here = (path, self.search.caret.map_or(self.top_line(), |h| h.line));
        let s = &mut self.search;
        if s.visits.get(s.visit) != Some(&here) {
            s.visits.truncate(s.visit + 1);
            s.visits.push(here);
            s.visit = s.visits.len() - 1;
        }
    }

    /// A file was opened: what was about the last one is over.
    pub(super) fn opened(&mut self) {
        self.search.caret = None;
        if let Some(b) = &mut self.search.bar {
            b.made = Default::default();
        }
        if !self.search.jumping {
            self.remember();
        }
    }

    fn travel(&mut self, by: isize, view: Rect, now: f64) {
        let to = self.search.visit as isize + by;
        let Some((path, line)) = usize::try_from(to).ok().and_then(|t| self.search.visits.get(t)).cloned() else { return };
        let visits = std::mem::take(&mut self.search.visits);
        self.go_to(&path, Some(Hit { line, start: 0, end: 0 }), view, now);
        self.search.caret = None;
        (self.search.visits, self.search.visit) = (visits, to as usize);
    }

    fn ask(&mut self, ask: Ask) {
        let word = self.caret_word();
        let query = match &ask {
            Ask::Text(_) => word.unwrap_or_else(|| self.search.last_text.clone()),
            Ask::Usages => match word {
                Some(w) => w,
                None => return,
            },
            Ask::Symbols | Ask::Line if self.open.is_none() => return,
            _ => String::new(),
        };
        self.search.list = Some(List { ask, query, rows: vec![], at: 0, top: 0, stale: true, grab: true });
    }

    fn caret_word(&self) -> Option<String> {
        let (h, i) = (self.search.caret?, self.open?);
        let l = self.scene.nodes[i].facts.as_ref()?.lines.get(h.line)?;
        l.text.get(h.start..h.end).filter(|w| !w.is_empty()).map(String::from)
    }

    /// ⌘B: to the declaration, or from a declaration to what uses it.
    pub(super) fn go_to_declaration(&mut self, view: Rect, now: f64) {
        let (Some(h), Some(path), Some(_), Some(i)) = (self.search.caret, self.reading_path(), self.caret_word(), self.open) else { return };
        // In a function, lines count from the top of its file.
        let (path, h) = match self.function_of(i) {
            Some((file, start)) => (file, Hit { line: h.line + start, ..h }),
            None => (path, h),
        };
        match find::declaration(&self.graph, &path, h) {
            Some(d) if d.path == path && d.hit == h => self.ask(Ask::Usages),
            // To the function it is in, when that is on this level.
            Some(d) => match self.function_at(&d.path, d.hit.line) {
                Some((id, first)) => self.go_to(&id, Some(Hit { line: d.hit.line - first, ..d.hit }), view, now),
                None => self.go_to(&d.path, Some(d.hit), view, now),
            },
            None => {}
        }
    }

    fn next_error(&mut self, by: isize, view: Rect, now: f64) {
        if self.open.is_none() {
            let first = self.graph.nodes.iter().find(|n| !n.1.problems.is_empty()).map(|n| (n.0.clone(), n.1.problems[0].line));
            if let Some((path, line)) = first {
                self.go_to(&path, Some(Hit { line: line.max(1) - 1, start: 0, end: 0 }), view, now);
            }
            return;
        }
        let mut lines: Vec<usize> = self.open.iter().flat_map(|&i| &self.scene.nodes[i].problems).map(|q| q.line.max(1) - 1).collect();
        lines.sort();
        let here = self.search.caret.map(|h| h.line);
        let next = match (by > 0, here) {
            (_, None) => lines.first(),
            (true, Some(h)) => lines.iter().find(|l| **l > h).or(lines.first()),
            (false, Some(h)) => lines.iter().rev().find(|l| **l < h).or(lines.last()),
        };
        if let Some(&line) = next {
            let hit = Hit { line, start: 0, end: 0 };
            self.search.caret = Some(hit);
            self.scroll_to(line, Some(hit));
        }
    }

    fn step_hit(&mut self, by: isize) {
        let Some(b) = &mut self.search.bar else { return };
        if b.hits.is_empty() {
            return;
        }
        b.at = (b.at as isize + by).rem_euclid(b.hits.len() as isize) as usize;
        let h = b.hits[b.at];
        self.search.caret = Some(h);
        self.scroll_to(h.line, Some(h));
    }

    /// Where a click in the open file landed.
    pub(super) fn place_caret(&mut self, w: Pos2) -> bool {
        self.search.caret = None;
        let Some(n) = self.open.map(|i| &self.scene.nodes[i]) else { return false };
        let Some(f) = &n.facts else { return false };
        let hd = super::head(self.cam.zoom());
        let at = w - n.rect.min - vec2(20.0, hd + BODY_PAD) + n.scroll;
        if at.x < 0.0 || w.y < n.rect.top() + hd + BODY_PAD {
            return false;
        }
        let line = (at.y / LINE) as usize;
        let Some(l) = f.lines.get(line) else { return false };
        let Some((start, end)) = find::word_at(&l.text, (at.x / (FONT * 0.6)) as usize) else { return false };
        self.search.caret = Some(Hit { line, start, end });
        true
    }

    /// IntelliJ's keys. True when typing belongs to a text field, and single letters aren't commands.
    pub(super) fn search_keys(&mut self, ctx: &egui::Context, view: Rect, now: f64) -> bool {
        let key = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let (cmd, alt, shift) = (Modifiers::COMMAND, Modifiers::ALT, Modifiers::SHIFT);

        // Shift twice, with nothing else in between.
        let (down, alone) = ctx.input(|i| {
            let other = i.events.iter().any(|e| matches!(e, egui::Event::Key { key, .. } if !matches!(key, Key::ShiftLeft | Key::ShiftRight)) || matches!(e, egui::Event::Text(_) | egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. }));
            (i.modifiers.shift, !self.side.focused && !other && !i.modifiers.command && !i.modifiers.alt && !i.modifiers.ctrl)
        });
        let s = &mut self.search;
        let mut twice = false;
        match (down, s.shift.0) {
            _ if !alone => s.shift = (None, f64::MIN),
            (true, None) => s.shift.0 = Some(now),
            (false, Some(t)) => {
                twice = now - s.shift.1 < 0.45;
                s.shift = (None, if now - t < 0.3 && !twice { now } else { f64::MIN });
            }
            _ => {}
        }

        // Longer combinations first: shorter ones would match them too.
        if key(cmd | shift, Key::F) {
            self.ask(Ask::Text(String::new()));
        } else if key(cmd | shift, Key::O) || key(cmd | shift, Key::N) || twice {
            self.ask(Ask::Files);
        } else if key(cmd | shift, Key::G) || key(shift, Key::F3) {
            self.step_hit(-1);
        } else if key(cmd, Key::G) || key(Modifiers::NONE, Key::F3) {
            self.step_hit(1);
        } else if key(cmd, Key::F) {
            self.find_here(view);
        } else if key(cmd, Key::E) {
            self.ask(Ask::Recent);
        } else if key(cmd | shift, Key::F12) {
            // IntelliJ's "hide all tool windows": the editor fills the window.
            self.toggle_focus(view);
        } else if key(cmd, Key::F12) {
            self.ask(Ask::Symbols);
        } else if key(cmd, Key::L) {
            self.ask(Ask::Line);
        } else if key(cmd, Key::B) {
            self.go_to_declaration(view, now);
        } else if key(alt, Key::F7) {
            self.ask(Ask::Usages);
        } else if key(shift, Key::F2) {
            self.next_error(-1, view, now);
        } else if key(Modifiers::NONE, Key::F2) {
            self.next_error(1, view, now);
        } else if key(cmd | alt, Key::ArrowLeft) || key(cmd, Key::OpenBracket) {
            self.travel(-1, view, now);
        } else if key(cmd | alt, Key::ArrowRight) || key(cmd, Key::CloseBracket) {
            self.travel(1, view, now);
        }

        if self.open.is_none() {
            self.search.bar = None;
        }
        if let Some(l) = &mut self.search.list {
            if key(Modifiers::NONE, Key::Escape) {
                self.search.list = None;
                return true;
            }
            let last = l.rows.len().saturating_sub(1);
            for (k, by) in [(Key::ArrowDown, 1), (Key::ArrowUp, -1), (Key::PageDown, ROWS as isize), (Key::PageUp, -(ROWS as isize))] {
                if key(Modifiers::NONE, k) {
                    l.at = (l.at as isize + by).clamp(0, last as isize) as usize;
                }
            }
            if key(Modifiers::NONE, Key::Enter) {
                self.take_row(view, now);
            }
            return true;
        }
        if let Some(b) = &self.search.bar {
            if key(Modifiers::NONE, Key::Escape) {
                self.search.bar = None;
                return true;
            }
            if b.typing {
                if key(shift, Key::Enter) {
                    self.step_hit(-1);
                } else if key(Modifiers::NONE, Key::Enter) {
                    self.step_hit(1);
                }
                return true;
            }
        }
        // Reading keys.
        if let Some(i) = self.open {
            let n = &mut self.scene.nodes[i];
            let room = n.target.height() - HEAD - BODY_PAD * 2.0;
            let all = n.facts.as_ref().map_or(0, |f| f.lines.len()) as f32 * LINE;
            let page = room - LINE * 3.0;
            let far = f32::MAX / 4.0;
            for (m, k, by) in [
                (cmd, Key::ArrowDown, far),
                (cmd, Key::ArrowUp, -far),
                (Modifiers::NONE, Key::End, far),
                (Modifiers::NONE, Key::Home, -far),
                (Modifiers::NONE, Key::ArrowDown, LINE),
                (Modifiers::NONE, Key::ArrowUp, -LINE),
                (Modifiers::NONE, Key::PageDown, page),
                (Modifiers::NONE, Key::PageUp, -page),
            ] {
                if key(m, k) {
                    n.scroll.y = (n.scroll.y + by).clamp(0.0, (all - room).max(0.0));
                }
            }
        }
        false
    }

    /// ⌘F looks inside whatever is at hand: the open file, the selected file or folder, or this level.
    fn find_here(&mut self, view: Rect) {
        if self.open.is_none() {
            match self.selected.map(|i| (i, &self.scene.nodes[i])) {
                Some((i, n)) if n.facts.is_some() => self.open_node(i, view),
                Some((_, n)) => return self.ask(Ask::Text(n.path().to_string())),
                None => return self.ask(Ask::Text(self.level.clone())),
            }
        }
        let query = self.caret_word().or(self.search.bar.take().map(|b| b.query)).unwrap_or_else(|| self.search.last_text.clone());
        self.search.bar = Some(Bar { query, grab: true, typing: true, ..Default::default() });
    }

    fn fill_list(&mut self) {
        let Some(l) = &self.search.list else { return };
        let file = |path: &String| Row { place: parent(path).into(), text: file_name(path).into(), mark: None, path: path.clone(), hit: None };
        let g = &self.graph;
        let text = |folder: &str, whole: bool| {
            let trimmed = |f: find::Found| {
                let line = &g.nodes[&f.path].facts.lines[f.hit.line].text;
                // Indentation says nothing here, and a minified line says too much.
                let lead = line.len() - line.trim_start().len();
                let mut from = if f.hit.start > lead + 60 { f.hit.start - 30 } else { lead.min(f.hit.start) };
                let mut to = (from + 160).max(f.hit.end).min(line.len());
                while !line.is_char_boundary(from) {
                    from -= 1;
                }
                while !line.is_char_boundary(to) {
                    to += 1;
                }
                Row {
                    place: format!("{}:{}", file_name(&f.path), f.hit.line + 1),
                    text: line[from..to].into(),
                    mark: Some((f.hit.start - from, f.hit.end - from)),
                    path: f.path,
                    hit: Some(f.hit),
                }
            };
            find::in_files(g, folder, &l.query, whole).into_iter().map(trimmed).collect::<Vec<_>>()
        };
        let rows = match &l.ask {
            Ask::Files => {
                // `name:120` goes to the line, as in IntelliJ.
                let (name, line) = l.query.rsplit_once(':').map_or((l.query.as_str(), None), |(n, at)| (n, at.parse::<usize>().ok()));
                let hit = line.map(|n| Hit { line: n.max(1) - 1, start: 0, end: 0 });
                find::files(g, name).iter().map(|p| Row { hit, ..file(p) }).collect()
            }
            Ask::Recent => {
                let here = self.reading_path();
                let mut seen = BTreeSet::new();
                let visits = self.search.visits.iter().rev().map(|v| &v.0);
                let like = l.query.to_lowercase();
                visits.filter(|p| Some(*p) != here.as_ref() && g.nodes.contains_key(*p) && p.to_lowercase().contains(&like) && seen.insert(*p)).map(file).collect()
            }
            Ask::Text(folder) if l.query.len() > 1 => text(folder, false),
            Ask::Usages if !l.query.is_empty() => text("", true),
            Ask::Symbols => {
                // The file can be gone from under the list, and only planned or on its way out.
                let open = self.open.map(|i| &self.scene.nodes[i]).and_then(|n| Some((&n.id, n.facts.as_ref()?)));
                let like = l.query.to_lowercase();
                let row = |id: &str, f: &crate::lang::Facts, h: Hit| {
                    let line = &f.lines[h.line].text;
                    let lead = (line.len() - line.trim_start().len()).min(h.start);
                    let text = line[lead..].trim_end().trim_end_matches('{');
                    Row { place: (h.line + 1).to_string(), text: text.into(), mark: Some((h.start - lead, h.end - lead)), path: id.into(), hit: Some(h) }
                };
                open.iter()
                    .flat_map(|&(id, f)| find::symbols(f).into_iter().map(move |h| row(id, f, h)))
                    .filter(|r| r.mark.is_some_and(|(a, b)| r.text[a..b].to_lowercase().contains(&like)))
                    .collect()
            }
            _ => vec![],
        };
        let l = self.search.list.as_mut().unwrap();
        (l.rows, l.at, l.top, l.stale) = (rows, 0, 0, false);
    }

    fn take_row(&mut self, view: Rect, now: f64) {
        let Some(mut l) = self.search.list.take() else { return };
        if matches!(l.ask, Ask::Text(_)) {
            self.search.last_text = l.query.clone();
        }
        if l.ask == Ask::Line {
            if let (Ok(n), Some(path)) = (l.query.trim().parse::<usize>(), self.reading_path()) {
                let last = self.open.and_then(|i| self.scene.nodes[i].facts.as_ref()).map_or(1, |f| f.lines.len());
                self.go_to(&path, Some(Hit { line: n.clamp(1, last.max(1)) - 1, start: 0, end: 0 }), view, now);
            }
            return;
        }
        if l.at < l.rows.len() {
            let r = l.rows.swap_remove(l.at);
            self.go_to(&r.path, r.hit, view, now);
            if matches!(l.ask, Ask::Text(_) | Ask::Usages) {
                // ⌘G goes on from here.
                let whole = l.ask == Ask::Usages;
                self.search.bar = Some(Bar { query: l.query, whole, ..Default::default() });
            }
        }
    }

    pub(super) fn search_ui(&mut self, ui: &mut egui::Ui, view: Rect, p: &Palette, now: f64) {
        self.bar_ui(ui, view, p);
        self.list_ui(ui, view, p, now);
    }

    fn bar_ui(&mut self, ui: &mut egui::Ui, view: Rect, p: &Palette) {
        let (Some(i), Some(b)) = (self.open, &mut self.search.bar) else { return };
        let n = &self.scene.nodes[i];
        let Some(f) = n.facts.clone() else { return };
        let r = View { screen: view, cam: self.cam }.rect(n.rect);
        // Inside the block, at the top right of its code.
        let z = self.cam.zoom();
        let wide = 330.0f32.min(r.width() - 24.0).max(200.0);
        let top = (r.top() + super::head(z) * z + 8.0).clamp(view.top() + HEADER + 32.0, (view.bottom() - FOOTER - 60.0).max(view.top()));
        let at = pos2((r.right().min(view.right()) - wide - 14.0).max(view.left() + 8.0), top);

        let made = (Arc::as_ptr(&f) as usize, b.query.clone());
        let mut jump = false;
        if b.made != made {
            b.hits = find::in_file(&f, &b.query, b.whole);
            // From where the person already is, rather than from the top.
            let from = self.search.caret.map_or((n.scroll.y / LINE) as usize, |h| h.line);
            let first = self.search.caret.and_then(|c| b.hits.iter().position(|h| *h == c));
            b.at = first.or_else(|| b.hits.iter().position(|h| h.line >= from)).unwrap_or(0);
            jump = !b.hits.is_empty();
            b.made = made;
        }
        let mut step = 0;
        let mut shut = false;
        egui::Area::new(ui.id().with("find")).fixed_pos(at).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
            Boxed::new().fill(p.bg).stroke(Stroke::new(1.0, p.edge)).corner_radius(0).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_width(wide - 20.0);
                ui.horizontal(|ui| {
                    let edit = TextEdit::singleline(&mut b.query).font(mono(12.0)).hint_text("Find in file").frame(Boxed::NONE).desired_width(wide - 150.0);
                    let res = ui.add(edit);
                    if std::mem::take(&mut b.grab) {
                        res.request_focus();
                        select_all(ui.ctx(), res.id, b.query.chars().count());
                    }
                    if res.changed() {
                        b.whole = false;
                    }
                    b.typing = res.has_focus();
                    let count = match b.hits.len() {
                        0 if b.query.is_empty() => String::new(),
                        0 => "none".into(),
                        n => format!("{}/{n}", b.at + 1),
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut small = |t: &str| {
                            let text = egui::RichText::new(t).font(mono(12.0)).color(p.mute);
                            ui.add(egui::Label::new(text).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                        };
                        shut = small("×");
                        step += small("↓") as isize;
                        step -= small("↑") as isize;
                        ui.label(egui::RichText::new(count).font(mono(11.0)).color(if b.hits.is_empty() && !b.query.is_empty() { p.bad } else { p.mute }));
                    });
                });
            });
        });
        if b.made.1 != b.query {
            // Once: the next frame searches for what was just typed.
            // ast-grep-ignore: no-repaint
            ui.ctx().request_repaint();
        }
        if !b.query.is_empty() {
            self.search.last_text = b.query.clone();
        }
        if shut {
            self.search.bar = None;
        } else if jump {
            self.step_hit(0);
        } else if step != 0 {
            self.step_hit(step);
        }
    }

    fn list_ui(&mut self, ui: &mut egui::Ui, view: Rect, p: &Palette, now: f64) {
        if self.search.list.as_ref().is_some_and(|l| l.stale) {
            self.fill_list();
        }
        let Some(l) = &mut self.search.list else { return };
        let wide = 680.0f32.min(view.width() - 80.0);
        let at = pos2(view.center().x - wide * 0.5, view.top() + HEADER + 46.0);
        let hint = match &l.ask {
            Ask::Files => "Go to file".to_string(),
            Ask::Recent => "Recent files".into(),
            Ask::Text(f) if f.is_empty() => "Find in all files".into(),
            Ask::Text(f) => format!("Find in {f}"),
            Ask::Usages => "Find usages".into(),
            Ask::Symbols => "Go to a declaration in this file".into(),
            Ask::Line => "Go to line".into(),
        };
        let mut take = false;
        egui::Area::new(ui.id().with("list")).fixed_pos(at).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
            Boxed::new().fill(p.bg).stroke(Stroke::new(1.0, p.edge)).corner_radius(0).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.set_width(wide - 16.0);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.horizontal(|ui| {
                    ui.set_height(30.0);
                    ui.add_space(8.0);
                    let res = ui.add(TextEdit::singleline(&mut l.query).font(mono(13.0)).hint_text(hint.as_str()).frame(Boxed::NONE).desired_width(wide - 250.0));
                    if std::mem::take(&mut l.grab) {
                        select_all(ui.ctx(), res.id, l.query.chars().count());
                    }
                    res.request_focus();
                    l.stale |= res.changed();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(8.0);
                        let many = if l.rows.len() >= find::MOST { "+" } else { "" };
                        let count = if l.ask == Ask::Line { String::new() } else { format!("{}{many}", l.rows.len()) };
                        let what = if l.query.is_empty() { count } else { format!("{hint}   {count}") };
                        ui.label(egui::RichText::new(what).font(mono(11.0)).color(p.mute));
                    });
                });
                let (_, scroll) = ui.input(|i| (i.time, i.smooth_scroll_delta().y));
                l.top = l.top.clamp((l.at + 1).saturating_sub(ROWS), l.at);
                if scroll != 0.0 && !l.rows.is_empty() {
                    let by = -(scroll / 6.0).clamp(-3.0, 3.0).round() as isize;
                    l.at = (l.at as isize + by).clamp(0, l.rows.len() as isize - 1) as usize;
                }
                for k in l.top..(l.top + ROWS).min(l.rows.len()) {
                    let row = &l.rows[k];
                    let (r, res) = ui.allocate_exact_size(vec2(wide - 16.0, ROW), Sense::click());
                    let on = k == l.at;
                    if on || res.hovered() {
                        ui.painter().rect_filled(r, CornerRadius::ZERO, if on { p.head } else { p.frame });
                    }
                    let place = ui.painter().text(pos2(r.right() - 8.0, r.center().y), Align2::RIGHT_CENTER, &row.place, mono(11.0), p.mute);
                    let mut job = LayoutJob::default();
                    let (a, b) = row.mark.unwrap_or((0, 0));
                    let quiet = if row.mark.is_some() { mix(p.mute, p.fg, 0.3) } else { p.fg };
                    for (part, color) in [(&row.text[..a], quiet), (&row.text[a..b], p.fg), (&row.text[b..], quiet)] {
                        let mut f = TextFormat::simple(mono(12.0), color);
                        if row.mark.is_some() && color == p.fg && l.ask != Ask::Symbols {
                            f.background = mix(p.bg, p.fg, 0.22);
                        }
                        job.append(part, 0.0, f);
                    }
                    let g = ui.painter().layout_job(job);
                    let room = Rect::from_min_max(pos2(r.left() + 8.0, r.top()), pos2(place.left() - 12.0, r.bottom()));
                    ui.painter().with_clip_rect(room.intersect(ui.clip_rect())).galley(pos2(room.left(), r.center().y - g.size().y * 0.5), g, p.fg);
                    if res.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        l.at = k;
                        take = true;
                    }
                }
            });
        });
        if l.stale {
            // Once: the next frame searches for what was just typed.
            // ast-grep-ignore: no-repaint
            ui.ctx().request_repaint();
        }
        if take {
            self.take_row(view, now);
        }
    }

    /// Hits on a line of the open file: where, and whether it's the one the person is at.
    pub(super) fn marks_on(&self, line: usize) -> impl Iterator<Item = (Hit, bool)> + '_ {
        let b = self.search.bar.as_ref();
        let hits = b.map_or(&[][..], |b| &b.hits);
        let from = hits.partition_point(|h| h.line < line);
        let here = b.and_then(|b| b.hits.get(b.at)).copied();
        let caret = self.search.caret.filter(|c| c.line == line && Some(*c) != here && c.end > c.start);
        hits[from..].iter().take_while(move |h| h.line == line).map(move |h| (*h, Some(*h) == here)).chain(caret.map(|c| (c, true)))
    }
}

fn select_all(ctx: &egui::Context, id: egui::Id, chars: usize) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(chars))));
    state.store(ctx, id);
}
