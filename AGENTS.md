# AGENTS.md

Mentat draws a code base as a live node patch (eframe 0.36 for window, text and input; our own wgpu pipelines for the patch).

- `lang.rs` one file → facts (tree-sitter). `resolve.rs` all facts → graph. `project.rs` scan, watch, check command.
- `tree.rs` folders as levels. `layout.rs` places one level. `route.rs` straight cords: lanes and columns between devices. `scene.rs` births, deaths and motion. `gpu.rs` boxes and cords (WGSL). `app.rs` camera, input, drawing.
- `find.rs` searches text, file names and declarations. `app/search.rs` IntelliJ's keys, the find bar and the list. Longer key combinations are checked first, since egui lets shorter ones match them.
- `term.rs` a terminal (alacritty_terminal) drawn by egui. `app/side.rs` the panel: one terminal per worktree of the project, in a list, and the projects kept ready behind it. The agent is the program in front in a terminal (`Term::foreground`). Nothing of this may run or read before the terminal is opened: Mentat has to work for people without agents.
- `app/hand.rs` devices moved by hand, on the grid (`layout::GRID`), kept per level. `app/wish.rs` components asked for with a right-click; only `hand_over` presses Enter in the terminal.
- `calls.rs` a file's functions and the calls in them (JS, TS, Rust; filled in by `lang.rs`), and the level of one file: its
  functions as devices at `file/function`, calls as cords. `app/funcs.rs` puts that level on screen (`calls`); the file is a folder there.
- `app/events.rs` the events level (`EVENTS`), which the Emitters filter opens: emitters and listeners out of their folders, as
  `EVENTS/<path with ∕>`, through `calls` as a file's level is. `real` turns a device back into its file; `goto` keeps `filter` in step.
- `terrain.rs` the whole project as one map: folders as regions, files as buildings. `app/map.rs` the map above the top level (`map`),
  with its own input and drawing; `level` stays the level it was opened from. Edge scroll asks for frames only while the view moves.
- `app/mini.rs` the map in the bottom right corner: there while the view shows only part of the level, gone while a file is open.
  A click moves the view there; a drag pulls it.
- `app/focus.rs` one file fills the window: the open file grown (`filling`), everything else `covered`, cords left out. Esc or Close goes back
  to the view before.
- `worktree.rs` the other git worktrees of the project, for the project menu and the list beside the terminal: a thread reads
  `git worktree list` and file times every 15 s, and wakes the window only when what those lists show changes. It also watches
  each worktree (notify) and reports source files as they change (`Work`); `start` is the first change after `QUIET`. With Follow
  on, `take_work` (`app/side.rs`) opens the worktree where work starts and follows its files (`due`, once it is read).
- `link.rs` the socket between window and agent. `mcp.rs` the stdio server; it analyses the project itself and only sends visual commands over the socket.

## Checks

The full list, with what each one guards, is `.claude/skills/verify/SKILL.md`. In short:

- `ast-grep scan`: the rules below, as code (`lint/rules`, tests in `lint/tests`). A Claude hook runs it after each edit. An exception
  goes in the code with its reason: `// ast-grep-ignore: <rule>`.
- `target/release/mentat --verify [dir]`: a real window, worked by its own pointer. The patch updates only when something happens to it
  (hover, scroll, drag, a change); at rest nothing is drawn; memory stays under its limits. Also on three.js (see the checklist).

- `cargo test --release` covers analysis, layout, the watcher, the window (offscreen) and an MCP session.
- See it without a window: `MENTAT_PNG=/some/dir MENTAT_VIEW=/some/project/folder cargo test --release app::` writes PNGs. Don't use `screencapture`.
- After touching `lang.rs` or `resolve.rs`: `MENTAT_SCAN=~/dgpu:~/dougl:~/Tools/photocraft cargo test --release scan -- --nocapture`.
  These projects build, so a reported fault there is almost always ours. False red is worse than missed red.

- After touching input or levels: `MENTAT_SEED=7 MENTAT_MONKEY=4000 cargo test --release monkey` presses, scrolls and edits at random.
  One run at a time: it uses the GPU, and stops itself at 2 GB. Device
  indices don't survive a change of level, so return from `input` as soon as one happens.

## Look

Tokens come from the dougl portfolio (`Palette::at`), light and dark. Black, white and grey only; red means broken and nothing else.

- Only `App::ui` asks for the next frame, while something moves (`busy`); threads wake the window with news. The patch is kept
  (`Kept`) and worked out again only when its key changes: add what it is drawn from to `patch_key`.
- No rounded corners, no shadows. Lights, ports and tiles are squares too.
- Nothing fades by blending. What comes, goes or steps back loses pixels to the portfolio's 8x8 Bayer dither: `show` on a `Box2`, `bayer8`
  in the shader, `Dots::fill` for what egui draws. An opaque tone that means something (muted text, a dimmer comment) is fine.
  The one exception: the frame for the view on the map in the corner is see-through.
- Text that belongs to a device goes through `Ink`, not `paint.text`. egui puts glyphs on whole pixels, so anything else judders while the
  view moves. Edges and text settle on whole pixels once it rests (`Motion::crisp`).
- Cords are 1 point wide at any zoom.
