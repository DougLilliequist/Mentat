//! The first screen a new user sees: the MCP server to give their agent, the keys, and a project to start with.

use super::*;

pub(super) struct Welcome {
    /// The agents, each with how it gets the MCP server.
    agents: Vec<Agent>,
    /// The one shown.
    chosen: usize,
    copied: bool,
}

/// One coding agent and how to give it Mentat: a command that registers the server, or an entry for its config file.
struct Agent {
    name: &'static str,
    /// Its program, as the terminal panel knows it (`term::AGENTS`).
    program: &'static str,
    /// What to copy: the command, or the JSON for the file.
    text: String,
    /// The line under it: where it goes and what to do.
    note: String,
    /// Its config names Mentat already.
    has: bool,
    /// Its program is on the PATH (or its folder exists): the first such one is shown.
    here: bool,
}

impl Welcome {
    pub(super) fn new() -> Self {
        let agents = agents();
        // The first agent here without Mentat; else the first here; else Claude Code.
        let chosen = agents.iter().position(|a| a.here && !a.has).or_else(|| agents.iter().position(|a| a.here)).unwrap_or(0);
        Welcome { agents, chosen, copied: false }
    }

}

/// Where this binary is: `mentat` when the PATH finds it by that name, its whole path otherwise, or the agent can't start it.
fn binary() -> String {
    match std::env::current_exe() {
        Ok(exe) if !on_path("mentat") => exe.to_string_lossy().into_owned(),
        _ => "mentat".into(),
    }
}

/// A program the shell finds by name (on Windows also as `.exe` or `.cmd`).
fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| ["", ".exe", ".cmd"].iter().any(|x| d.join(format!("{name}{x}")).is_file())))
}

/// Each agent's way in, for this binary. The commands are the agents' own (`<agent> mcp add`); Pi and Cursor read a file.
fn agents() -> Vec<Agent> {
    let bin = binary();
    let shell = if bin.contains(' ') { format!("\"{bin}\"") } else { bin.clone() };
    // By hand, in the order people write it: serde would sort `args` before `command`.
    let entry = format!(r#"{{ "mcpServers": {{ "mentat": {{ "command": {}, "args": ["mcp"] }} }} }}"#, json!(bin));
    let home = crate::link::user_home();
    let read = |rel: &str| home.as_ref().and_then(|h| std::fs::read_to_string(h.join(rel)).ok()).unwrap_or_default();
    // Parsed only when it names Mentat at all: `~/.claude.json` grows large.
    let json = |rel: &str| Some(read(rel)).filter(|t| t.contains("mentat")).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).unwrap_or_default();
    let servers = |v: &serde_json::Value| v["mcpServers"].get("mentat").is_some();
    let folder = |rel: &str| home.as_ref().is_some_and(|h| h.join(rel).is_dir());
    let claude = json(".claude.json");
    let command = |name, program, line: String, has| Agent { name, program, text: line, note: "Run it once in a terminal.".into(), has, here: false };
    let file = |name, program, rel: &str, then: &str, here: bool| Agent {
        name,
        program,
        text: entry.clone(),
        note: format!("Put it in ~/{rel} (with your other servers, if it has some){then}"),
        has: servers(&json(rel)),
        here,
    };
    let mut list = vec![
        command(
            "Claude Code",
            "claude",
            format!("claude mcp add -s user mentat -- {shell} mcp"),
            servers(&claude) || claude["projects"].as_object().is_some_and(|p| p.values().any(servers)),
        ),
        command("Codex", "codex", format!("codex mcp add mentat -- {shell} mcp"), read(".codex/config.toml").contains("[mcp_servers.mentat]")),
        command("Antigravity", "agy", format!("agy mcp add mentat {shell} mcp"), servers(&json(".gemini/config/mcp_config.json"))),
        command(
            "OpenCode",
            "opencode",
            format!("opencode mcp add --global mentat -- {shell} mcp"),
            ["opencode.json", "opencode.jsonc"].iter().any(|f| read(&format!(".config/opencode/{f}")).contains("\"mentat\"")),
        ),
        command("Gemini CLI", "gemini", format!("gemini mcp add -s user mentat {shell} mcp"), servers(&json(".gemini/settings.json"))),
        file("Pi", "pi", ".pi/agent/mcp.json", ", then /reload. Pi has MCP from 0.99 on.", folder(".pi")),
        file("Cursor", "cursor-agent", ".cursor/mcp.json", ".", folder(".cursor")),
        Agent {
            name: "Other",
            program: "",
            text: entry.clone(),
            note: "Any MCP client: a stdio server that runs `mentat mcp`. Most read this shape.".into(),
            has: false,
            here: false,
        },
    ];
    for a in &mut list {
        a.here |= !a.program.is_empty() && on_path(a.program);
        // Tests start as someone new, whatever the machine has.
        if cfg!(test) {
            (a.has, a.here) = (false, false);
        }
    }
    list
}

/// What a first-time user needs most, one line each.
const KEYS: [(&str, &str); 8] = [
    ("double-click", "go into a folder or a file's functions, or open its code"),
    ("Esc  U", "back out, up a level; above the top, the map"),
    ("scroll  drag", "zoom and move"),
    ("click", "select: what it uses and what uses it stay lit"),
    ("right-click", "ask your agent for a component there"),
    ("⌘F  Shift Shift", "find; go to a file by a few letters of its name"),
    ("⌘J", "the terminal, beside the patch"),
    ("F  T  L", "fit, theme, follow your agent's work"),
];

impl App {
    /// The first run, until a project is chosen: in place of the patch, and it takes the keys and the pointer.
    pub(super) fn welcome_ui(&mut self, ui: &mut egui::Ui, view: Rect, p: &Palette) {
        let ctx = ui.ctx().clone();
        let Some(w) = &mut self.welcome else { return };
        // Back from the terminal where the command ran.
        if ctx.input(|i| i.raw.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true)))) {
            w.agents = agents();
        }
        let paint = ui.painter().clone();
        let area = canvas(view);
        let x = area.left() + MARGIN * 2.0;
        let wide = (area.width() - MARGIN * 4.0).clamp(200.0, 720.0);
        let mut y = (area.center().y - 310.0).max(area.top() + 24.0);

        let r = paint.text(pos2(x - 3.0, y), Align2::LEFT_TOP, "Mentat", medium(56.0), p.fg);
        y = r.bottom() + 8.0;
        paint.text(pos2(x, y), Align2::LEFT_TOP, "Your code base as a live patch. It follows every save by itself; with the MCP server, your agent shows what it works on too.", mono(11.0), p.mute);
        y += 52.0;

        // 1. The agent's side: one tab per agent, a square on those that have Mentat.
        paint.text(pos2(x, y), Align2::LEFT_TOP, "1   Give your agent Mentat", medium(18.0), p.fg);
        y += 34.0;
        let mut tx = x;
        for (i, a) in w.agents.iter().enumerate() {
            let res = tab(ui, &paint, p, pos2(tx, y), Align2::LEFT_TOP, a.name, i == w.chosen, ui.id().with(("welcome-agent", i)));
            // The rect `tab` reacts to is the text's, grown by its margin.
            let r = res.rect.shrink2(TAB_MARGIN);
            if a.has {
                paint.rect_filled(Rect::from_min_size(pos2(r.right() + 4.0, r.top() + 1.0), vec2(4.0, 4.0)), CornerRadius::ZERO, p.fg);
            }
            if res.clicked() {
                (w.chosen, w.copied) = (i, false);
            }
            tx = r.right() + 22.0;
        }
        y += 30.0;
        let agent = &w.agents[w.chosen];
        let field = Rect::from_min_size(pos2(x, y), vec2(wide, 36.0));
        paint.rect(field, CornerRadius::ZERO, p.bg, Stroke::new(1.0, p.edge), StrokeKind::Inside);
        let copy = if w.copied { "Copied" } else { "Copy" };
        let g = paint.layout_no_wrap(copy.into(), sans(13.0), Color32::PLACEHOLDER);
        let at = pos2(field.right() - 12.0 - g.size().x, field.center().y - g.size().y * 0.5);
        let res = ui.interact(Rect::from_min_size(at, g.size()).expand2(vec2(8.0, 8.0)), ui.id().with("welcome-copy"), Sense::click());
        res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Copy"));
        paint.galley_with_override_text_color(at, g, if res.hovered() || w.copied { p.fg } else { p.mute });
        let clip = paint.with_clip_rect(Rect::from_min_max(field.min, pos2(at.x - 12.0, field.max.y)).intersect(paint.clip_rect()));
        clip.text(pos2(field.left() + 12.0, field.center().y), Align2::LEFT_CENTER, &agent.text, mono(12.0), p.fg);
        if res.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            ctx.copy_text(agent.text.clone());
            w.copied = true;
        }
        y = field.bottom() + 10.0;
        let (state, ink) = match agent.has {
            true => (format!("■  {} has it. Ask your agent to mark, plan or focus, and it shows here.", agent.name), p.fg),
            false => (agent.note.clone(), p.mute),
        };
        paint.text(pos2(x, y), Align2::LEFT_TOP, state, mono(11.0), ink);
        y += 46.0;

        // 2. The keys.
        paint.text(pos2(x, y), Align2::LEFT_TOP, "2   Keys", medium(18.0), p.fg);
        y += 32.0;
        for (key, what) in KEYS {
            paint.text(pos2(x, y), Align2::LEFT_TOP, key, mono(12.0), p.fg);
            paint.text(pos2(x + 150.0, y), Align2::LEFT_TOP, what, mono(12.0), p.mute);
            y += 21.0;
        }
        y += 34.0;

        // 3. A project.
        let label = if self.root.is_some() { format!("Open {}", self.project_name()) } else { "Load your first project".into() };
        let g = paint.layout_no_wrap(label.clone(), medium(22.0), Color32::PLACEHOLDER);
        let button = Rect::from_min_size(pos2(x, y), g.size() + vec2(40.0, 28.0));
        let res = ui.interact(button, ui.id().with("welcome-go"), Sense::click());
        res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
        paint.rect_filled(button, CornerRadius::ZERO, if res.hovered() { mix(p.fg, p.mute, 0.3) } else { p.fg });
        paint.galley_with_override_text_color(button.min + vec2(20.0, 14.0), g, p.bg);
        paint.text(pos2(x, button.bottom() + 12.0), Align2::LEFT_TOP, "or drop a folder on this window.  ⌘O any time.", mono(11.0), p.mute);

        // Not the keys the terminal has.
        let key = |k: Key| !self.side.focused && ctx.input(|i| i.key_pressed(k));
        let go = res.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() || key(Key::Enter);
        let esc = key(Key::Escape);
        if self.take_open(&ctx) {
            if self.root.is_some() {
                self.close_welcome();
            }
        } else if self.root.is_some() && (go || esc) {
            self.close_welcome();
        } else if go {
            self.pick_folder(&ctx);
            if self.root.is_some() {
                self.close_welcome();
            }
        }
    }

    /// Not again: a project is open.
    pub(super) fn close_welcome(&mut self) {
        self.welcome = None;
        save_setting(|s| s["welcomed"] = json!(true));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn terminal_knows_each_agent() {
        for a in super::agents().iter().filter(|a| !a.program.is_empty()) {
            assert!(crate::term::AGENTS.contains(&a.program), "{} is onboarded but the terminal would not see it", a.program);
        }
    }
}
