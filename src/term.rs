//! A terminal in a rectangle: alacritty's emulator and pty, drawn and fed by us.

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term as Emulator, TermMode, viewport_to_point};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use eframe::egui::{self, Align2, Color32, CornerRadius, Event, FontId, Key, Modifiers, Painter, PointerButton, Pos2, Rect, Stroke, Vec2, pos2, vec2};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};

pub const PAD: f32 = 10.0;

#[derive(Clone)]
struct Ear {
    ctx: egui::Context,
    tx: Sender<TermEvent>,
    pty: Arc<OnceLock<EventLoopSender>>,
    /// Out of sight: what it prints waits for the next frame there is anyway.
    hidden: Arc<std::sync::atomic::AtomicBool>,
}

impl EventListener for Ear {
    fn send_event(&self, e: TermEvent) {
        match e {
            // Programs wait for these, so they don't wait for a frame.
            TermEvent::PtyWrite(s) => {
                if let Some(p) = self.pty.get() {
                    let _ = p.send(Msg::Input(s.into_bytes().into()));
                }
                return;
            }
            TermEvent::Wakeup => {}
            // Out of sight, a program doesn't write over what the person copied.
            TermEvent::ClipboardStore(..) if self.hidden.load(std::sync::atomic::Ordering::Relaxed) => {}
            // Only what `step` answers: the rest would pile up in a terminal out of sight.
            e @ (TermEvent::ClipboardStore(..) | TermEvent::ColorRequest(..) | TermEvent::TextAreaSizeRequest(_) | TermEvent::ChildExit(_) | TermEvent::Exit) => _ = self.tx.send(e),
            _ => {}
        }
        if self.hidden.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        // The program printed something.
        // ast-grep-ignore: no-repaint
        self.ctx.request_repaint();
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// What the terminal takes from the rest of the window.
#[derive(Clone, Copy)]
pub struct Look {
    pub bg: Color32,
    pub fg: Color32,
    pub mute: Color32,
    /// 0 light, 1 dark.
    pub dark: f32,
}

pub struct Term {
    emu: Arc<FairMutex<Emulator<Ear>>>,
    pty: EventLoopSender,
    events: Receiver<TermEvent>,
    size: Size,
    cell: Vec2,
    /// Wheel movement that didn't add up to a line yet.
    wheel: f32,
    held: Option<u8>,
    at: (usize, usize),
    preedit: String,
    /// The terminal's side of the pty, to ask what runs in front.
    #[cfg(unix)]
    tty: Option<std::fs::File>,
    hidden: Arc<std::sync::atomic::AtomicBool>,
    /// When the last paste brought text: a ⌘V without any is an image, for the program to read itself.
    pasted: Option<std::time::Instant>,
    /// The script a runner (`node`) runs in front, by its process group: read again only when the group changes.
    script: std::sync::Mutex<Option<(i32, String)>>,
    pub over: bool,
}

impl Term {
    /// Runs `command` (program, arguments) in `dir`.
    pub fn start(command: (String, Vec<String>), dir: Option<PathBuf>, ctx: &egui::Context) -> std::io::Result<Self> {
        let (tx, events) = channel();
        let ear = Ear { ctx: ctx.clone(), tx, pty: Arc::default(), hidden: Arc::default() };
        let size = Size { cols: 80, rows: 24 };
        let emu = Arc::new(FairMutex::new(Emulator::new(Config { scrolling_history: 5000, ..Default::default() }, &size, ear.clone())));
        let env = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "mentat")];
        let options = tty::Options {
            shell: Some(tty::Shell::new(command.0, command.1)),
            working_directory: dir,
            drain_on_exit: true,
            env: env.map(|(k, v)| (k.to_string(), v.to_string())).into(),
            #[cfg(windows)]
            escape_args: true,
        };
        let pty = tty::new(&options, window(size, vec2(8.0, 16.0)), 0)?;
        #[cfg(unix)]
        let tty = pty.file().try_clone().ok();
        let hidden = ear.hidden.clone();
        let run = EventLoop::new(emu.clone(), ear.clone(), pty, true, false)?;
        let pty = run.channel();
        let _ = ear.pty.set(pty.clone());
        run.spawn();
        Ok(Term { emu, pty, events, size, cell: vec2(8.0, 16.0), wheel: 0.0, held: None, at: (0, 0), preedit: String::new(), script: Default::default(),
            #[cfg(unix)]
            tty,
            hidden,
            pasted: None,
            over: false,
        })
    }

    /// Out of sight it doesn't wake the window; it goes on running.
    pub fn hide(&self, hidden: bool) {
        self.hidden.store(hidden, std::sync::atomic::Ordering::Relaxed);
    }

    /// The name of the program in front: the shell itself, or what it runs (`claude`, `vim`).
    #[cfg(unix)]
    pub fn foreground(&self) -> Option<String> {
        use std::os::fd::AsRawFd;
        let fd = self.tty.as_ref()?.as_raw_fd();
        // SAFETY: a plain query on a descriptor we own.
        let group = unsafe { libc::tcgetpgrp(fd) };
        if group <= 0 {
            return None;
        }
        let name = name_of(group)?;
        // An agent written for Node (Pi; Codex from npm) runs as `node <its script>`: the script names it.
        if !RUNNERS.contains(&name.as_str()) {
            return Some(name);
        }
        let mut known = self.script.lock().ok()?;
        if let Some((_, s)) = known.as_ref().filter(|k| k.0 == group) {
            return Some(s.clone());
        }
        // Kept only once the arguments name a script: read in the middle of an `exec`, they can still be empty or the
        // runner alone, and a "node" kept then would stay for as long as the program runs.
        match args_of(group).and_then(|a| script(&a)) {
            Some(s) => {
                *known = Some((group, s.clone()));
                Some(s)
            }
            None => Some(name),
        }
    }

    #[cfg(not(unix))]
    pub fn foreground(&self) -> Option<String> {
        None
    }

    fn send(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.pty.send(Msg::Input(bytes.into().into()));
    }

    fn mode(&self) -> TermMode {
        *self.emu.lock().mode()
    }

    /// Takes what the program asked of us. Call every frame.
    pub fn step(&mut self, ctx: &egui::Context, look: &Look) {
        while let Ok(e) = self.events.try_recv() {
            match e {
                TermEvent::ClipboardStore(_, text) => ctx.copy_text(text),
                TermEvent::ColorRequest(i, reply) => {
                    let c = match i {
                        256 => look.fg,
                        257 => look.bg,
                        258 => look.fg,
                        i => indexed(i.min(255) as u8, look),
                    };
                    self.send(reply(Rgb { r: c.r(), g: c.g(), b: c.b() }));
                }
                TermEvent::TextAreaSizeRequest(reply) => self.send(reply(window(self.size, self.cell))),
                TermEvent::ChildExit(_) | TermEvent::Exit => self.over = true,
                // Programs that ask to read the clipboard get no answer.
                _ => {}
            }
        }
    }

    /// Keyboard events, already taken out of the frame's input.
    pub fn keys(&mut self, events: Vec<Event>, ctx: &egui::Context) {
        let mode = self.mode();
        let mut out: Vec<u8> = vec![];
        for e in events {
            match e {
                Event::Text(t) => out.extend(t.as_bytes()),
                Event::Paste(t) => {
                    self.pasted = Some(std::time::Instant::now());
                    out.extend(paste(&files(&t).unwrap_or(t), mode));
                }
                // egui sends nothing for a ⌘V of an image. Ctrl+V is how agents (Claude Code, Codex) take one from the clipboard.
                Event::Key { key: Key::V, pressed: false, modifiers, .. } if modifiers.command && !modifiers.ctrl => {
                    if self.pasted.take().is_none_or(|t| t.elapsed().as_secs_f32() > 1.0) {
                        out.push(0x16);
                    }
                }
                Event::Key { key, pressed: true, modifiers, .. } => out.extend(encode(key, modifiers, mode).unwrap_or_default()),
                Event::Copy => {
                    let picked = self.emu.lock().selection_to_string().filter(|s| !s.is_empty());
                    if let Some(t) = picked {
                        ctx.copy_text(t);
                    }
                }
                Event::Ime(egui::ImeEvent::Preedit { text, .. }) => self.preedit = text,
                Event::Ime(egui::ImeEvent::Commit(t)) => {
                    self.preedit.clear();
                    out.extend(t.as_bytes());
                }
                _ => {}
            }
        }
        if !out.is_empty() {
            let mut emu = self.emu.lock();
            emu.scroll_display(Scroll::Bottom);
            emu.selection = None;
            drop(emu);
            self.send(out);
        }
    }

    /// Puts text where the cursor is, without entering it.
    pub fn insert(&self, text: &str) {
        self.send(paste(text, self.mode()));
    }

    pub fn focus(&self, on: bool) {
        if self.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.send(if on { "\x1b[I" } else { "\x1b[O" });
        }
    }

    /// The cell under a point, and whether it's on the left half of it.
    fn cell_at(&self, rect: Rect, p: Pos2) -> ((usize, usize), Side) {
        let d = (p - rect.min - Vec2::splat(PAD)) / self.cell;
        let at = ((d.x.max(0.0) as usize).min(self.size.cols - 1), (d.y.max(0.0) as usize).min(self.size.rows - 1));
        (at, if d.x.fract() < 0.5 { Side::Left } else { Side::Right })
    }

    pub fn mouse(&mut self, ui: &egui::Ui, rect: Rect, hovered: bool) {
        let mode = self.mode();
        let (events, scroll, shift) = ui.input(|i| (i.events.clone(), i.smooth_scroll_delta().y, i.modifiers.shift));
        // Shift keeps the mouse for selecting text, as in every terminal.
        let theirs = mode.intersects(TermMode::MOUSE_MODE) && !shift;
        for e in events {
            match e {
                Event::PointerButton { pos, button, pressed, modifiers } if (pressed && hovered) || (!pressed && self.held.is_some()) => {
                    let b = match button {
                        PointerButton::Primary => 0,
                        PointerButton::Middle => 1,
                        PointerButton::Secondary => 2,
                        _ => continue,
                    };
                    let (at, side) = self.cell_at(rect, pos);
                    self.held = pressed.then_some(b);
                    self.at = at;
                    if theirs {
                        self.report(b, at, pressed, modifiers, mode);
                    } else if pressed && b == 0 {
                        let many = ui.input(|i| (i.pointer.button_triple_clicked(PointerButton::Primary), i.pointer.button_double_clicked(PointerButton::Primary)));
                        let kind = if many.0 { SelectionType::Lines } else if many.1 { SelectionType::Semantic } else { SelectionType::Simple };
                        let mut emu = self.emu.lock();
                        let p = viewport_to_point(emu.grid().display_offset(), Point::new(at.1, Column(at.0)));
                        emu.selection = Some(Selection::new(kind, p, side));
                    }
                }
                Event::PointerMoved(pos) if hovered || self.held.is_some() => {
                    let (at, side) = self.cell_at(rect, pos);
                    if !theirs && self.held == Some(0) {
                        let mut emu = self.emu.lock();
                        let p = viewport_to_point(emu.grid().display_offset(), Point::new(at.1, Column(at.0)));
                        if let Some(s) = &mut emu.selection {
                            s.update(p, side);
                        }
                    } else if theirs && at != self.at && (mode.contains(TermMode::MOUSE_MOTION) || (mode.contains(TermMode::MOUSE_DRAG) && self.held.is_some())) {
                        self.report(32 + self.held.unwrap_or(3), at, true, Modifiers::NONE, mode);
                    }
                    self.at = at;
                }
                _ => {}
            }
        }
        if !hovered || scroll == 0.0 {
            return;
        }
        self.wheel += scroll;
        let lines = (self.wheel / self.cell.y).trunc();
        self.wheel -= lines * self.cell.y;
        let (n, up) = (lines.abs() as usize, lines > 0.0);
        if n == 0 {
        } else if theirs {
            let at = ui.input(|i| i.pointer.hover_pos()).map_or(self.at, |p| self.cell_at(rect, p).0);
            (0..n).for_each(|_| self.report(if up { 64 } else { 65 }, at, true, Modifiers::NONE, mode));
        } else if mode.contains(TermMode::ALT_SCREEN) {
            let key = if up { Key::ArrowUp } else { Key::ArrowDown };
            self.send(encode(key, Modifiers::NONE, mode).unwrap_or_default().repeat(n));
        } else {
            self.emu.lock().scroll_display(Scroll::Delta(lines as i32));
        }
    }

    fn report(&self, button: u8, (x, y): (usize, usize), pressed: bool, m: Modifiers, mode: TermMode) {
        let b = button + if m.alt { 8 } else { 0 } + if m.ctrl { 16 } else { 0 };
        if mode.contains(TermMode::SGR_MOUSE) {
            self.send(format!("\x1b[<{b};{};{}{}", x + 1, y + 1, if pressed { 'M' } else { 'm' }));
        } else if x < 222 && y < 222 {
            self.send(vec![0x1b, b'[', b'M', 32 + if pressed { b } else { 3 }, 33 + x as u8, 33 + y as u8]);
        }
    }

    /// Draws the screen, after fitting it to `rect`.
    pub fn draw(&mut self, ui: &egui::Ui, rect: Rect, font: &FontId, look: &Look, focused: bool) {
        let ctx = ui.ctx();
        let ppp = ctx.pixels_per_point();
        let round = |v: f32| (v * ppp).round() / ppp;
        self.cell = ctx.fonts_mut(|f| vec2(f.glyph_width(font, 'M'), round(f.row_height(font) * 1.12)));
        let room = rect.size() - Vec2::splat(PAD * 2.0);
        let size = Size { cols: ((room.x / self.cell.x) as usize).max(10), rows: ((room.y / self.cell.y) as usize).max(3) };
        if size != self.size {
            self.size = size;
            let _ = self.pty.send(Msg::Resize(window(size, self.cell)));
            self.emu.lock().resize(size);
        }

        let paint = ui.painter().with_clip_rect(rect);
        paint.rect_filled(rect, CornerRadius::ZERO, look.bg);
        let origin = rect.min + Vec2::splat(PAD);
        let cell = self.cell;
        let place = |line: usize, col: usize| pos2(origin.x + col as f32 * cell.x, round(origin.y + line as f32 * cell.y));
        let emu = self.emu.lock();
        let screen = emu.renderable_content();
        let offset = screen.display_offset as i32;
        let (cursor, shape) = (screen.cursor.point, screen.cursor.shape);
        let block = focused && shape == CursorShape::Block && offset == 0;

        // Words share a galley. Every word starts on its own cell, so nothing drifts.
        let mut word = (String::new(), Pos2::ZERO, Color32::TRANSPARENT, 0usize);
        let flush = |w: &mut (String, Pos2, Color32, usize)| {
            if !w.0.is_empty() {
                paint.text(w.1, Align2::LEFT_TOP, std::mem::take(&mut w.0), font.clone(), w.2);
            }
        };
        let mut fills: Vec<(Rect, Color32)> = vec![];
        let mut cells = vec![];
        for c in screen.display_iter {
            let (line, col) = ((c.point.line.0 + offset) as usize, c.point.column.0);
            let f = c.flags;
            let (mut fg, mut bg) = (color(c.fg, f.contains(Flags::BOLD), look), color(c.bg, false, look));
            if f.contains(Flags::INVERSE) {
                (fg, bg) = (bg, fg);
            }
            if f.contains(Flags::DIM) {
                fg = bg.lerp_to_gamma(fg, 0.6);
            }
            if screen.selection.is_some_and(|s| s.contains(c.point)) {
                bg = bg.lerp_to_gamma(look.fg, 0.25);
            }
            if block && c.point == cursor {
                (fg, bg) = (look.bg, look.fg);
            }
            let wide = if f.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 };
            let r = Rect::from_min_max(place(line, col), pos2(origin.x + (col as f32 + wide) * cell.x, place(line + 1, 0).y));
            if bg != look.bg && !f.contains(Flags::WIDE_CHAR_SPACER) {
                match fills.last_mut() {
                    Some((l, k)) if *k == bg && l.top() == r.top() && (l.right() - r.left()).abs() < 0.01 => l.max.x = r.right(),
                    _ => fills.push((r, bg)),
                }
            }
            if !f.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN) {
                // One more than there are columns, so a word ends with its row.
                cells.push((c.c, r, fg, f, line * (self.size.cols + 1) + col));
            }
        }
        for (r, c) in fills {
            paint.rect_filled(r, CornerRadius::ZERO, c);
        }
        for (ch, r, fg, f, at) in cells {
            if f.intersects(Flags::ALL_UNDERLINES) {
                paint.hline(r.x_range(), r.bottom() - 1.5, Stroke::new(1.0, fg));
            }
            if f.contains(Flags::STRIKEOUT) {
                paint.hline(r.x_range(), r.center().y, Stroke::new(1.0, fg));
            }
            if ch.is_ascii_graphic() {
                if at != word.3 || fg != word.2 || word.0.is_empty() {
                    flush(&mut word);
                    (word.1, word.2) = (r.min, fg);
                }
                word.0.push(ch);
                word.3 = at + 1;
                continue;
            }
            flush(&mut word);
            if ch != ' ' && ch != '\t' && !drawn(&paint, ch, r, fg, ppp) {
                paint.text(pos2(r.center().x, r.top()), Align2::CENTER_TOP, ch, font.clone(), fg);
            }
        }
        flush(&mut word);

        if offset == 0 && cursor.line >= Line(0) {
            let at = Rect::from_min_size(place(cursor.line.0 as usize, cursor.column.0), cell);
            match shape {
                CursorShape::Hidden => {}
                _ if !focused => _ = paint.rect_stroke(at, CornerRadius::ZERO, Stroke::new(1.0, look.mute), egui::StrokeKind::Inside),
                CursorShape::Beam => _ = paint.rect_filled(Rect::from_min_size(at.min, vec2(2.0, cell.y)), CornerRadius::ZERO, look.fg),
                CursorShape::Underline => _ = paint.rect_filled(Rect::from_min_max(pos2(at.left(), at.bottom() - 2.0), at.max), CornerRadius::ZERO, look.fg),
                _ => {}
            }
            if focused {
                // Dead keys and input methods need to know where to put themselves.
                ui.output_mut(|o| o.ime = Some(egui::output::IMEOutput { purpose: Default::default(), rect, cursor_rect: at, should_interrupt_composition: false }));
                if !self.preedit.is_empty() {
                    let g = paint.layout_no_wrap(self.preedit.clone(), font.clone(), look.fg);
                    paint.rect_filled(Rect::from_min_size(at.min, g.size()), CornerRadius::ZERO, look.bg);
                    paint.galley(at.min, g, look.fg);
                }
            }
        }
    }

    /// Whether the program in front takes a paste as a paste, and the screen as a number that changes with it.
    pub fn screen_state(&self) -> (bool, u64) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let emu = self.emu.lock();
        let mut h = DefaultHasher::new();
        screen(&emu).hash(&mut h);
        (emu.mode().contains(TermMode::BRACKETED_PASTE), h.finish())
    }

    pub fn enter(&self) {
        self.send(b"\r".to_vec());
    }

    /// How often something is on the screen, however it's wrapped or framed there.
    pub fn count(&self, what: &str) -> usize {
        let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
        // Claude Code folds a long paste into a label.
        let all = plain(&screen(&self.emu.lock()));
        all.matches(&plain(what)).count() + all.matches("Pastedtext").count()
    }

    #[cfg(test)]
    pub fn text(&self) -> String {
        screen(&self.emu.lock())
    }
}

/// All of the screen and what scrolled off it, as text.
fn screen(emu: &Emulator<Ear>) -> String {
    emu.bounds_to_string(Point::new(Line(0), Column(0)), Point::new(emu.bottommost_line(), emu.last_column()))
}

impl Drop for Term {
    fn drop(&mut self) {
        // Hangs up, which ends the shell and what runs in it.
        let _ = self.pty.send(Msg::Shutdown);
    }
}

fn window(s: Size, cell: Vec2) -> WindowSize {
    WindowSize { num_lines: s.rows as u16, num_cols: s.cols as u16, cell_width: cell.x as u16, cell_height: cell.y as u16 }
}

#[cfg(target_os = "macos")]
fn name_of(pid: i32) -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is as long as we say.
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn name_of(pid: i32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn args_of(pid: i32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    Some(raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
}

/// A process's arguments, from the kernel: argc, the executable's path, padding, then argv.
#[cfg(target_os = "macos")]
fn args_of(pid: i32) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = buf.len();
    // SAFETY: the buffer is as long as `len` says; the kernel writes at most that.
    let ok = unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    if ok != 0 || len < 4 {
        return None;
    }
    let argc = i32::from_ne_bytes(buf[..4].try_into().ok()?) as usize;
    let mut parts = buf[4..len].split(|b| *b == 0).filter(|a| !a.is_empty()).skip(1);
    Some(parts.by_ref().take(argc).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
}

/// Programs that run an agent written in their language; the agent is the script they were given.
const RUNNERS: [&str; 4] = ["node", "bun", "deno", "tsx"];

/// The agent a runner's arguments start, by the first script among them (`node --no-warnings /x/bin/pi`): a program
/// with no extension named as an agent (how npm links one), or a script in an agent's package (`@openai/codex/bin/codex.js`,
/// `pi-coding-agent/dist/cli.js`). A project's own `pi.js` or `amp-server.js` is never one; it is named by its file.
fn script(args: &[String]) -> Option<String> {
    let path = std::path::Path::new(args.iter().skip(1).find(|a| !a.starts_with('-') && *a != "run")?);
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    if path.extension().is_none() && AGENTS.contains(&stem.as_str()) {
        return Some(stem);
    }
    // Inside `node_modules`, the package's folder (scope left out): `codex`, or `pi-` and more.
    let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let package = parts.iter().rposition(|p| p == "node_modules").and_then(|i| parts.get(i + 1).filter(|p| !p.starts_with('@')).or_else(|| parts.get(i + 2)));
    let agent = |word: &str| AGENTS.iter().find(|a| word == **a || word.strip_prefix(**a).is_some_and(|r| r.starts_with('-'))).map(|a| a.to_string());
    // Else the whole file name, which no agent has: `pi.js`, not `pi`.
    Some(package.and_then(|p| agent(p)).unwrap_or_else(|| path.file_name().map_or(stem, |f| f.to_string_lossy().into_owned())))
}

/// Coding agents, by the name of their program. Words meant for one must never go to a shell or an editor.
pub const AGENTS: [&str; 14] =
    ["claude", "codex", "gemini", "agy", "opencode", "pi", "aider", "amp", "cursor-agent", "goose", "crush", "qwen", "copilot", "droid"];

/// Files written as a terminal writes them when they are dropped on it: whole paths, with spaces and the like escaped, so an
/// agent sees an image to attach rather than words. `None` when the text isn't only paths of files that are there.
pub fn files(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        return None;
    }
    let paths: Option<Vec<std::path::PathBuf>> = lines
        .iter()
        .map(|l| {
            let l = l.strip_prefix("file://").map_or(l.to_string(), unescape_url);
            let p = std::path::PathBuf::from(l);
            (p.is_absolute() && p.exists()).then_some(p)
        })
        .collect();
    Some(dropped(paths?.iter().map(|p| p.as_path())))
}

/// Files, as a terminal writes them when they are dropped on it: escaped, one space apart, and a space to go on after.
pub fn dropped<'a>(paths: impl Iterator<Item = &'a std::path::Path>) -> String {
    paths.map(|p| escaped(&p.to_string_lossy())).collect::<Vec<_>>().join(" ") + " "
}

/// One path, as a shell reads it back.
fn escaped(path: &str) -> String {
    path.chars().fold(String::new(), |mut s, c| {
        if c.is_whitespace() || "'\"\\$`&;()*?!|<>[]{}#~".contains(c) {
            s.push('\\');
        }
        s.push(c);
        s
    })
}

fn unescape_url(u: &str) -> String {
    let b = u.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match (b[i], u.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // Text must not be able to end the paste itself and type on.
        format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

/// What a key sends. Printable keys arrive as text instead, so that Option can write `|` and `{` on the
/// keyboards that keep them there.
fn encode(key: Key, m: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    if m.command && !m.ctrl {
        // What a Mac does in a line of text.
        return Some(vec![match key {
            Key::ArrowLeft => 0x01,
            Key::ArrowRight => 0x05,
            Key::Backspace => 0x15,
            _ => return None,
        }]);
    }
    let code = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let csi = |end: char| Some(if code > 1 { format!("\x1b[1;{code}{end}") } else if mode.contains(TermMode::APP_CURSOR) { format!("\x1bO{end}") } else { format!("\x1b[{end}") }.into_bytes());
    let tilde = |n: u8| Some(if code > 1 { format!("\x1b[{n};{code}~") } else { format!("\x1b[{n}~") }.into_bytes());
    let fkey = |end: char| Some(if code > 1 { format!("\x1b[1;{code}{end}") } else { format!("\x1bO{end}") }.into_bytes());
    let alt = |b: &[u8]| Some(if m.alt { [b"\x1b", b].concat() } else { b.to_vec() });
    match key {
        Key::Enter if m.shift || m.alt => Some(b"\x1b\r".to_vec()),
        Key::Enter => Some(b"\r".to_vec()),
        Key::Tab if m.shift => Some(b"\x1b[Z".to_vec()),
        Key::Tab => alt(b"\t"),
        Key::Escape => alt(b"\x1b"),
        Key::Backspace => alt(if m.ctrl { b"\x08" } else { b"\x7f" }),
        Key::ArrowLeft if code == 3 => Some(b"\x1bb".to_vec()),
        Key::ArrowRight if code == 3 => Some(b"\x1bf".to_vec()),
        Key::ArrowUp => csi('A'),
        Key::ArrowDown => csi('B'),
        Key::ArrowRight => csi('C'),
        Key::ArrowLeft => csi('D'),
        Key::Home => csi('H'),
        Key::End => csi('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => fkey('P'),
        Key::F2 => fkey('Q'),
        Key::F3 => fkey('R'),
        Key::F4 => fkey('S'),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        _ if !m.ctrl => None,
        Key::Space => alt(&[0]),
        Key::OpenBracket => alt(&[0x1b]),
        Key::Backslash => alt(&[0x1c]),
        Key::CloseBracket => alt(&[0x1d]),
        Key::Minus | Key::Slash => alt(&[0x1f]),
        k => {
            let name = k.name().as_bytes();
            if name.len() == 1 && name[0].is_ascii_alphabetic() { alt(&[name[0] & 0x1f]) } else { None }
        }
    }
}

fn color(c: Color, bold: bool, look: &Look) -> Color32 {
    match c {
        Color::Spec(c) => Color32::from_rgb(c.r, c.g, c.b),
        Color::Indexed(i) => indexed(if bold && i < 8 { i + 8 } else { i }, look),
        Color::Named(n) => match n {
            NamedColor::Background => look.bg,
            NamedColor::DimForeground => look.mute,
            n if (n as usize) < 8 => indexed(n as u8 + if bold { 8 } else { 0 }, look),
            n if (n as usize) < 16 => indexed(n as u8, look),
            n if (n as usize) >= NamedColor::DimBlack as usize && (n as usize) < NamedColor::DimBlack as usize + 8 => {
                look.bg.lerp_to_gamma(indexed((n as usize - NamedColor::DimBlack as usize) as u8, look), 0.66)
            }
            _ => look.fg,
        },
    }
}

/// The 256 colours. The first sixteen are quiet, to sit beside a patch that has none.
fn indexed(i: u8, look: &Look) -> Color32 {
    const DARK: [u32; 16] = [
        0x2c2c2c, 0xe88a82, 0x9dbf9e, 0xd9c08c, 0x8fabc7, 0xbda3c7, 0x94bdbb, 0xc9c9c9, //
        0x6f6f6f, 0xf2a59e, 0xb4d4b5, 0xe9d4a6, 0xabc3dc, 0xd1bada, 0xafd2d0, 0xffffff,
    ];
    const LIGHT: [u32; 16] = [
        0x111111, 0xb8453c, 0x40784a, 0x8a6a1e, 0x3a658f, 0x7d5690, 0x2f7774, 0x8c8c8c, //
        0x6b6b6b, 0xc9574d, 0x4f8c5a, 0x9c7b2c, 0x4a78a5, 0x9069a3, 0x3e8a87, 0x3a3a3a,
    ];
    let rgb = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    let step = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
    match i {
        0..16 => rgb(LIGHT[i as usize]).lerp_to_gamma(rgb(DARK[i as usize]), look.dark),
        16..232 => Color32::from_rgb(step((i - 16) / 36), step((i - 16) / 6 % 6), step((i - 16) % 6)),
        _ => Color32::from_gray(8 + 10 * (i - 232)),
    }
}

/// Lines, blocks and braille are drawn rather than typeset: they have to meet across cells, and fonts
/// differ on where the edge of one is.
fn drawn(paint: &Painter, ch: char, r: Rect, c: Color32, ppp: f32) -> bool {
    let fill = |x0: f32, y0: f32, x1: f32, y1: f32, c: Color32| {
        let at = |x: f32, y: f32| pos2(r.left() + r.width() * x, r.top() + r.height() * y);
        paint.rect_filled(Rect::from_min_max(at(x0, y0), at(x1, y1)), CornerRadius::ZERO, c);
    };
    let u = ch as u32;
    match u {
        0x2580 => fill(0.0, 0.0, 1.0, 0.5, c),
        0x2581..=0x2588 => fill(0.0, 1.0 - (u - 0x2580) as f32 / 8.0, 1.0, 1.0, c),
        0x2589..=0x258f => fill(0.0, 0.0, (0x2590 - u) as f32 / 8.0, 1.0, c),
        0x2590 => fill(0.5, 0.0, 1.0, 1.0, c),
        // The program's own shades.
        // ast-grep-ignore: no-blended-fades
        0x2591..=0x2593 => fill(0.0, 0.0, 1.0, 1.0, c.gamma_multiply((u - 0x2590) as f32 * 0.25)),
        0x2594 => fill(0.0, 0.0, 1.0, 0.125, c),
        0x2595 => fill(0.875, 0.0, 1.0, 1.0, c),
        0x2596..=0x259f => {
            // Upper left, upper right, lower left, lower right.
            let q = [0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110, 0b0111][(u - 0x2596) as usize];
            for (bit, x, y) in [(8, 0.0, 0.0), (4, 0.5, 0.0), (2, 0.0, 0.5), (1, 0.5, 0.5)] {
                if q & bit != 0 {
                    fill(x, y, x + 0.5, y + 0.5, c);
                }
            }
        }
        0x2801..=0x28ff => {
            let dots = u - 0x2800;
            for (bit, x, y) in [(0, 0, 0), (1, 0, 1), (2, 0, 2), (3, 1, 0), (4, 1, 1), (5, 1, 2), (6, 0, 3), (7, 1, 3)] {
                if dots >> bit & 1 == 1 {
                    let at = pos2(r.left() + r.width() * (0.3 + 0.4 * x as f32), r.top() + r.height() * (0.2 + 0.2 * y as f32));
                    paint.circle_filled(at, r.width() * 0.13, c);
                }
            }
        }
        _ => {
            // Left, right, up, down: 1 light, 2 heavy. Corners are corners here, round ones too.
            let arms: [u8; 4] = match ch {
                '─' | '╌' | '┄' | '┈' => [1, 1, 0, 0],
                '━' | '╍' | '┅' | '┉' => [2, 2, 0, 0],
                '│' | '╎' | '┆' | '┊' => [0, 0, 1, 1],
                '┃' | '╏' | '┇' | '┋' => [0, 0, 2, 2],
                '┌' | '╭' => [0, 1, 0, 1],
                '┐' | '╮' => [1, 0, 0, 1],
                '└' | '╰' => [0, 1, 1, 0],
                '┘' | '╯' => [1, 0, 1, 0],
                '├' => [0, 1, 1, 1],
                '┤' => [1, 0, 1, 1],
                '┬' => [1, 1, 0, 1],
                '┴' => [1, 1, 1, 0],
                '┼' => [1, 1, 1, 1],
                '┏' => [0, 2, 0, 2],
                '┓' => [2, 0, 0, 2],
                '┗' => [0, 2, 2, 0],
                '┛' => [2, 0, 2, 0],
                '╴' => [1, 0, 0, 0],
                '╵' => [0, 0, 1, 0],
                '╶' => [0, 1, 0, 0],
                '╷' => [0, 0, 0, 1],
                '╸' => [2, 0, 0, 0],
                '╹' => [0, 0, 2, 0],
                '╺' => [0, 2, 0, 0],
                '╻' => [0, 0, 0, 2],
                _ => return false,
            };
            let m = pos2(((r.center().x * ppp).floor() + 0.5) / ppp, ((r.center().y * ppp).floor() + 0.5) / ppp);
            let ends = [pos2(r.left(), m.y), pos2(r.right(), m.y), pos2(m.x, r.top()), pos2(m.x, r.bottom())];
            let light = (1.0 * ppp).round().max(1.0) / ppp;
            for (k, &w) in arms.iter().enumerate().filter(|a| *a.1 > 0) {
                let half = light * w as f32 * 0.5;
                // As rectangles, which meet without gaps or soft edges.
                paint.rect_filled(Rect::from_two_pos(ends[k], m).expand2(if k < 2 { vec2(0.0, half) } else { vec2(half, 0.0) }), CornerRadius::ZERO, c);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_runs_in_front() {
        let ctx = egui::Context::default();
        let t = Term::start(("/bin/sh".into(), vec!["-c".into(), "sleep 0.2; exec sleep 5".into()]), None, &ctx).unwrap();
        let start = std::time::Instant::now();
        while t.foreground().as_deref() != Some("sleep") {
            assert!(start.elapsed().as_secs() < 3, "saw {:?}", t.foreground());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn agents_in_node() {
        let a = |v: &[&str]| script(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&["node", "/u/.nvm/bin/pi"]).as_deref(), Some("pi"));
        assert_eq!(a(&["node", "--no-warnings", "/u/lib/node_modules/@openai/codex/bin/codex.js"]).as_deref(), Some("codex"));
        assert_eq!(a(&["node", "/u/lib/node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js"]).as_deref(), Some("pi"));
        assert_eq!(a(&["node"]), None);
        // A project's own scripts are not agents, whatever they are called.
        assert_eq!(a(&["node", "/work/site/server.js"]).as_deref(), Some("server.js"));
        assert_eq!(a(&["node", "/work/site/pi.js"]).as_deref(), Some("pi.js"));
        assert_eq!(a(&["node", "/work/site/scripts/amp-server.js"]).as_deref(), Some("amp-server.js"));
        assert_eq!(a(&["node", "/work/pi-site/node_modules/vite/bin/vite.js"]).as_deref(), Some("vite.js"));
        // A real one, when Node is here: what a shell starts by the link's name.
        let Some(node) = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join("node")).find(|n| n.is_file())) else { return };
        let dir = std::env::temp_dir().join(format!("mentat-node-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pi"), "setTimeout(() => {}, 5000);\n").unwrap();
        let ctx = egui::Context::default();
        let line = format!("exec '{}' '{}'", node.display(), dir.join("pi").display());
        let t = Term::start(("/bin/sh".into(), vec!["-c".into(), line]), None, &ctx).unwrap();
        let start = std::time::Instant::now();
        while t.foreground().as_deref() != Some("pi") {
            assert!(start.elapsed().as_secs() < 5, "saw {:?}", t.foreground());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keys() {
        let (n, shift, alt, ctrl) = (Modifiers::NONE, Modifiers::SHIFT, Modifiers::ALT, Modifiers::CTRL);
        let cmd = Modifiers { command: true, mac_cmd: true, ..n };
        let none = TermMode::empty();
        for (key, m, mode, want) in [
            (Key::Enter, n, none, "\r"),
            (Key::Enter, shift, none, "\x1b\r"),
            (Key::Tab, shift, none, "\x1b[Z"),
            (Key::C, ctrl, none, "\x03"),
            (Key::ArrowUp, n, none, "\x1b[A"),
            (Key::ArrowUp, n, TermMode::APP_CURSOR, "\x1bOA"),
            (Key::ArrowRight, ctrl, none, "\x1b[1;5C"),
            (Key::ArrowLeft, alt, none, "\x1bb"),
            (Key::ArrowLeft, cmd, none, "\x01"),
            (Key::F5, n, none, "\x1b[15~"),
            (Key::Backspace, alt, none, "\x1b\x7f"),
        ] {
            assert_eq!(encode(key, m, mode).map(|b| String::from_utf8(b).unwrap()).as_deref(), Some(want), "{key:?} {m:?}");
        }
        // Text does these, or the patch.
        assert_eq!((encode(Key::A, n, none), encode(Key::Num7, alt, none), encode(Key::F, cmd, none)), (None, None, None));
        assert_eq!(paste("a\nb", none), b"a\rb");
        assert_eq!(paste("a\x1b[201~b", TermMode::BRACKETED_PASTE), b"\x1b[200~a[201~b\x1b[201~");

        // A copied file is pasted as a dropped one; anything else as it is.
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat paste {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shot = dir.join("Screenshot at 00.48.png");
        std::fs::write(&shot, b"png").unwrap();
        let want = format!("{} ", shot.to_string_lossy().replace(' ', "\\ "));
        assert_eq!(files(&shot.to_string_lossy()).as_deref(), Some(want.as_str()));
        assert_eq!(files(&format!("file://{}", shot.to_string_lossy().replace(' ', "%20"))).as_deref(), Some(want.as_str()));
        let both = format!("{} {}", want.trim_end(), dir.to_string_lossy().replace(' ', "\\ "));
        assert_eq!(files(&format!("{}\n{}", shot.display(), dir.display())), Some(both + " "));
        assert_eq!(files("look at this"), None);
        assert_eq!(files(&format!("{} and more", shot.display())), None);
        assert_eq!(files("/no/such/file.png"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
