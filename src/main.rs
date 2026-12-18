#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod brief;
mod calls;
mod compiled;
mod terrain;
mod find;
mod gpu;
mod http;
mod lang;
mod layout;
mod link;
mod mcp;
mod project;
mod resolve;
mod route;
mod scene;
mod term;
mod tree;
mod verify;
mod worktree;

use eframe::egui;
use std::path::PathBuf;

const HELP: &str = "\
Mentat: a live node patch of a code base

  mentat [dir] [--terminal] [--check <command>]
                                     open a project, or a folder in one (the last project when no dir is given)
  mentat mcp [dir]                   MCP server on stdio, for coding agents
  mentat --verify [dir]              check what the window costs, in memory and in updates

  --terminal, or --terminal=<command>, opens the terminal beside the patch: your shell, or the command, in the project.
  Each git worktree of the project gets its own, in a list beside it. ⌘J does the same.

  --check runs a command in the project after every change and marks the files it
  complains about, e.g. --check 'cargo check --message-format short' or --check 'npx tsc --noEmit'.
";

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().is_some_and(|a| a == "mcp") {
        mcp::run(args.nth(1).map(PathBuf::from));
        return Ok(());
    }
    let (mut dir, mut check, mut terminal) = (None, None, None);
    let mut verify = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--check" => check = args.next(),
            "--verify" => verify = true,
            "--terminal" => terminal = Some(None),
            a if a.starts_with("--terminal=") => terminal = Some(Some(a["--terminal=".len()..].to_string())),
            "-h" | "--help" => {
                print!("{HELP}");
                return Ok(());
            }
            a if a.starts_with('-') => {
                eprint!("unknown option {a}\n\n{HELP}");
                std::process::exit(2);
            }
            a => dir = Some(PathBuf::from(a)),
        }
    }
    if let Some(d) = dir.as_ref().filter(|d| !d.is_dir()) {
        eprintln!("{} is not a folder", d.display());
        std::process::exit(2);
    }
    // Started from a pane or by an agent, we'd pass its identity on to everything in our own terminal.
    for (k, _) in std::env::vars_os() {
        let name = k.to_string_lossy();
        if ["HERDR_", "CLAUDECODE", "CLAUDE_CODE_", "TMUX"].iter().any(|p| name.starts_with(p)) {
            // Nothing else runs yet that could be reading it.
            unsafe { std::env::remove_var(&k) };
        }
    }
    // Its own settings and socket, so that another window is left alone.
    let own = (verify && dir.is_none()).then(verify::project);
    if verify {
        dir = dir.or(own.clone());
        unsafe { std::env::set_var("MENTAT_HOME", verify::home_of_its_own()) };
    }
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("Mentat")
            .with_inner_size([1480.0, 920.0])
            .with_min_inner_size([760.0, 480.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("mentat", options, Box::new(move |cc| {
        let mut app = app::App::new(cc, dir, check, terminal);
        if verify {
            app.verify(&cc.egui_ctx, own);
        }
        Ok(Box::new(app))
    }))
}
