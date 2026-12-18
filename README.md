# Mentat

A live node patch of a code base, for you and your coding agent. Every file is a device, every import a cord,
every event a striped cord from emitter to listener. Link a project, let it think it through once, and the patch follows the code from then on.

    cargo run --release -- ~/dgpu
    cargo run --release -- ~/dgpu/examples/flocking    # the same project, opened on one sketch
    cargo install --path . --locked                    # then: mentat [dir]

Ready-made builds for macOS (Apple silicon and Intel), Windows and Linux are on the
[releases page](https://github.com/DougLilliequist/Mentat/releases): unpack, and run `mentat`. They are not signed, so on macOS
run `xattr -d com.apple.quarantine mentat` once, or right-click it and choose Open. Every push to `main` also builds them, as artifacts of
the [build workflow](https://github.com/DougLilliequist/Mentat/actions); a tag like `v0.2.0` makes a release of them.

### Set up with a coding agent

Paste this into Claude Code, or another coding agent that can run commands:

> Set up Mentat for me. Read https://raw.githubusercontent.com/DougLilliequist/Mentat/main/skills/mentat-setup/SKILL.md and follow it:
> install the `mentat` binary for this machine, register its MCP server with you, check that both work, and open Mentat on the project
> I name. Ask me before you install Rust or change my PATH or shell profile.

To keep it as a Claude Code skill (then `/mentat-setup`, or "set up Mentat", also updates it later):

    mkdir -p ~/.claude/skills/mentat-setup
    curl -fsSL https://raw.githubusercontent.com/DougLilliequist/Mentat/main/skills/mentat-setup/SKILL.md -o ~/.claude/skills/mentat-setup/SKILL.md

The first time, Mentat opens on a welcome screen: the command that gives your agent its MCP server (with this binary's path
when `mentat` isn't on your PATH), the keys, and a button for your first project. The project menu ("Welcome and keys") shows it again.

With no folder it opens the last project. The project name (top left), ⌘O or dropping a folder links another. A folder inside a
git repository reads the whole repository, so aliases resolve, and opens on that folder. While the first read goes on, the
window says what a mentat would (Thinking, Computing, Plans within plans…), one word at a time.

## Levels

Above the top level is **the map**: the whole project at once, as in an RTS. Folders are regions, one inside the other, and files are
buildings, as big as they are long. Drag, scroll, or hold the pointer at the edge of the window to move over it. Click a building for
what it imports and what imports it; double-click a region to go down into that folder, or a building to go to it. U, Esc at the top,
zooming right out there, or Map in the breadcrumb go up to it; Esc, or Back beside Map, goes back down to where you were. A drag
stops at the map's end, so the view can't get lost in the empty space past it.

The patch shows one folder at a time. A folder inside it is one device, with a tile per file; double-click or zoom right in to enter,
Esc, U, the breadcrumb or zooming right out to leave. A cord between folders stands for every import between them, and gets thicker
with their number. What the folder uses from elsewhere stands at the top, and what uses it at the bottom, each named with its folder: as files up to 14,
by folder beyond that. A folder that does both stands there once, on the side with more cords. Red and emitters show through, so a fault can be followed down from the top.

Below a folder, a file of JS, TS or Rust with functions has a level of its own: each function is a device, and a cord is a call, from the
function called to the one that calls it. Calls to and from other files are hollow devices. A double-click on the file goes in, and
Code in its panel opens the whole file. Calls are matched by name: plain calls by imports, methods by the type or the field they are
called on. A call through a value whose type isn't written down is left out rather than guessed.

## The patch

- **Cords** run from the file that provides to the file that uses: out of the bottom, into the top, as in Max.
- **Straight or curved**: cords turn at right angles and run around devices; those that share an end share a line. Splines are one
  click (or C) away.
- **Light along a cord** shows which way it goes, for the file or folder under the pointer. It fades while you scroll or zoom and
  returns as you slow down. Click Flow (or press A) to do without. Nothing moves when nothing is under the pointer.
- **Languages**: click one at the top to leave its files out, and again for them to return. Rust starts out hidden in projects that
  are mostly something else. These choices are kept in `~/.mentat/settings.json`.
- **Striped cords** are events. Under the pointer, the stripes march from the emitter to every listener; the panel lists them per event.
- **Emitters** at the top is a level of its own: every file that emits or listens, from every folder, side by side, with events as the
  only cords, from the emitter down to its listeners. Each file says which folder it is from. Its panel lists the listeners per event,
  and its folder takes you to the file where it lives. All, Esc, U or the breadcrumb go back to where you were.
- **Dotted cords** are web requests: from the file that serves a route (`app.post('/api/checkout')`, a Next.js `route.ts`) to
  each file that requests it (`fetch('/api/checkout')`). A file that calls an outside service says so in its corner:
  `Stripe · TS 120`. Its panel lists the routes it serves, who calls them, and the services it uses.
- **API** at the top (there when the project has any) is a level like Emitters, for the web: each outside service is a device
  with what it is for (Stripe, payments; Auth0, auth; OpenAI, AI; or just its host), above the files that call it, and the
  routes above the files that request them. So you can see which file takes the payments, and follow it on from there.
- **Ringed light**: the file emits. **Light red**: the file has an error (a syntax error, an import that isn't there, a name that
  isn't exported). A red pin on top is an import that leads nowhere.
- **Dashed ghost**: the agent plans to write this file, and dashed cords are the ones it plans. It turns solid when the file exists.
- **Updating**: a file that exists, in the agent's plan with a note (or a component placed on it), gets a dashed outline and
  shows that note, and the functions the agent named, in place of its code until the file is written.
- **Updated**: while an agent's turn goes on, a file it changed shows what changed in place of its code: the note, the
  functions it added, changed or removed, and the lines (`new byName() · changed draw() · +5 −1`). Only an agent's change does
  this: with an agent in Mentat's terminal, one that called Mentat in the last two minutes, or the file in its plan or marks.
  Your own saves, and a pull, show as code. The turn goes on while the agent says it is at work (a mark at work, files left in its
  plan) and still calls Mentat; otherwise it is over once nothing has changed for 10 seconds. Then all of them dither back into
  their code, with a bar beside each changed line for a minute. An open file always shows its code.
- **Follow** (on at the start, L or Follow at the top to turn it off): when an agent starts work on a file (it marks the file, or plans a
  change to it with a note), the view goes to that file's level and frames it; it does the same for files as they change. When work
  starts in another git worktree of the project (an agent in a terminal of its own, on a branch of its own), Mentat opens that
  worktree and follows the files there; only the start of work does that, so once you go back to yours, you stay. It leaves the
  view alone while a file is open or a device is dragged, and goes when you are done. The choice is kept in `~/.mentat/settings.json`.
- **Cords** are 1 point wide at every zoom.
- **The map in the corner**, bottom right, shows the whole level while the view shows only part of it, with a see-through frame for what is in
  view. Click it to go there, or drag to pull the view along. It goes away when everything is in view, and while a file is open.
- **Worktrees** of the project come first in the project menu, and in a list beside the terminal. The ones changed in the last
  10 minutes have a square. An agent often works in a worktree of its own; a click opens it on the same folder.
- **Hollow devices** above and below a folder's own are files from elsewhere: above what it uses, below what uses it. They show
  their folder under the name.
- **A quiet cord back up**: two folders that use each other. The cord against the flow is dimmer until you point at it, and is
  named with the file it is for (`main.js`, or `main.js +2`). Inside the folder, that file is a device of its own, and the loop is gone.

| | |
|---|---|
| scroll, pinch | zoom; over readable code, scroll reads the code |
| drag | pan; on a device (on its title when the code is readable), move it |
| click or drag the map in the corner | go to that part of the level |
| ctrl-drag, shift-click | pick several devices; a drag moves them all |
| ⌘Z, R or Reset layout | undo a move, or lay the level out again; shift-click Reset layout for every level |
| right-click | ask for a component there (or for the device under the pointer, or the picked ones) |
| click | select: neighbours stay lit, the panel opens |
| double-click, Enter | open a file's code, or go into a folder or a file's functions |
| ⌘⇧F12, or Focus in the panel | focus: the file fills the window, with nothing else in it; Esc or Close goes back |
| Esc | back out one step, then up a level, then to the map |
| U | up a level; above the top, the map |
| pointer at the window's edge | on the map, move over it |
| ⌘J, ⌥F12 | terminal |
| F / T / L / C / A | fit / theme / follow the agent's work / cords straight or curved / flow along the cords |

## Arranging

Devices stand on a grid of 20 units and move from step to step. Once one is moved, the whole level keeps its places, so a new file
doesn't shuffle the rest: it goes next to what it uses or is used by. Cords find their way around devices wherever they stand.
Places are kept per project in `~/.mentat/arranged-<id>.json`. Reset layout (top right) or R gives the level back to the layout; shift-click gives every level back. ⌘Z undoes.

## Components

Right-click on the patch, write what you want there, and press Enter. Shift+Enter is a new line, and Esc keeps the box.

- With an agent in the terminal, the text goes into its prompt with where you put it, and Enter follows only when the prompt shows the text.
  Mentat never types into a bare shell, and waits while the agent has a question open.
- Without one, the box waits, and any agent with the MCP server finds it with `look`.
- The agent says with `component` what it becomes. A new file in that folder: the box turns into the device, right where it is.
  A better place, or a file that already does it: the box gets smaller and goes to that device. An agent without the tool: the first new
  file after it is taken, if only one box is waiting.

## Terminal

Mentat is a viewer first: the terminal is closed until you ask for it, and until then Mentat neither runs nor reads anything of an agent's.

Terminal (top right), ⌘J or ⌥F12 opens it next to the patch: your shell, in the project. `mentat --terminal` starts with it open, and
`mentat --terminal='<command>'` runs something else in it. Start your agent in it (`claude`, `codex`, ...).

- **One project in focus, one terminal per worktree.** When the project has git worktrees, a list left of the terminal shows the project
  and each of them: the agent running there, or else its branch. A click opens that worktree in the patch, on the same folder, and its own
  terminal. The others go on running behind it (a hollow square); one that changed in the last 10 minutes has a filled square.
  The project name (top left) lists the same worktrees, and other projects below them.
- **Closing the panel** hides the terminals; they go on running. Quitting Mentat ends them.
- **The agent** is the program in front in the terminal, by its name (`claude`, `codex`, `agy`, `opencode`, `pi`, `gemini`, ...; for one
  that runs on Node, the name of its script). Components
  go only to one of those, never to a shell or an editor.
- **Images**: ⌘V of a copied image sends Ctrl+V, so the agent takes it from the clipboard. A copied or dropped file is written as a
  terminal writes a dropped one, escaped, so the agent sees an image to attach.
- **Put a file in the prompt** with ⌘click on its device, ⌘Enter for the selected one, or "Add to claude" in the panel. It is typed, not
  sent. With a line open it names the line.
- ⌘ shortcuts stay with the patch while the terminal has the keyboard.

## Finding things

IntelliJ's shortcuts for macOS. Click a word in an open file to put the caret on it.

| | |
|---|---|
| ⌘F | find in the open file; with a folder selected, in that folder; otherwise on this level |
| Enter, ⌘G, F3 / with Shift | next hit / previous hit |
| ⌘⇧F | find in all files |
| Shift Shift, ⌘⇧O | go to a file by a few letters of its name (`hwg`), or to a line in it (`hwg:40`) |
| ⌘E | recent files |
| ⌘B, ⌘click | go to the declaration, through files that only pass it on; on a declaration, its usages |
| ⌥F7 | usages |
| ⌘F12 | what this file declares |
| ⌘L | go to line |
| F2 / ⇧F2 | next / previous error |
| ⌘⌥← ⌘⌥→, ⌘[ ⌘] | back / forward |
| arrows, PageUp, PageDown, ⌘↑ ⌘↓ | scroll |

Search ignores case until you type a capital. Declarations are found by the look of the line, not by type, so a method name that several
classes share can lead to the wrong one.

## Deeper checks

The built-in checks need no setup but don't type-check. `--check` runs your own command after each change and marks what it reports:

    mentat --check 'cargo check --message-format short'
    mentat --check 'npx svelte-check --output machine'
    mentat --check 'npx tsc --noEmit'

## Live updates

Two layers, and the first needs nothing:

1. **The disk.** Mentat watches the project's files. Whoever saves (an agent in any terminal, your editor, a `git pull`), the patch
   changes with it: new files are born, removed ones go, cords rewire, files with errors turn red. With Follow on (L), the view goes to
   what changed, and to another worktree of the project when work starts there.
2. **The agent.** With the MCP server registered, the agent can say what it is doing before it is on disk: `mark` a file as working
   (its outline moves), `plan` files it is about to write (ghosts that turn solid when they land), `focus` the view while it explains,
   and read with `look` what you selected or asked for. Register it once, start the agent in the project, and keep Mentat open on it:

## Agents (MCP)

Any agent that speaks MCP works: Mentat is a stdio server, `mentat mcp`. Register it once (the welcome screen has these, with the
path of your binary when `mentat` isn't on the PATH, and a square on the agents that have it already):

| Agent | |
|---|---|
| Claude Code | `claude mcp add -s user mentat -- mentat mcp` |
| Codex | `codex mcp add mentat -- mentat mcp` |
| Antigravity | `agy mcp add mentat mentat mcp` |
| OpenCode | `opencode mcp add --global mentat -- mentat mcp` |
| Gemini CLI | `gemini mcp add -s user mentat mentat mcp` |
| Pi (0.99 on) | `~/.pi/agent/mcp.json`, then `/reload` |
| Cursor | `~/.cursor/mcp.json` |
| Other | its MCP config |

For a file: `{ "mcpServers": { "mentat": { "command": "mentat", "args": ["mcp"] } } }`, next to the servers already in it.

The server uses the folder the agent runs in. The reading tools work with no window open.

| reads | shows |
|---|---|
| `overview` size, hubs, emitters, errors | `open` the window |
| `inspect` one file's relationships | `focus` enter a folder, frame files, or open code at a line |
| `impact` everything that depends on a file | `mark` a file working / review / done / note (done goes away after 10 seconds) |
| `trace` how two files connect | `plan` ghosts for files about to be written |
| `look` what the person has selected, the components they ask for, and what the plan lacks | `component` what a component becomes, or where it goes |
| | `clear` |

## Working on Mentat

`.claude/skills/verify/SKILL.md` is the checklist: rules, tests, and `mentat --verify`, which works a real window and measures idle frames,
frame time and memory. `ast-grep scan` checks the rules of AGENTS.md (`lint/rules`). They apply to Mentat's own code only.

## Licenses

Mentat is MIT licensed (`LICENSE`). It ships Geist Mono and Host Grotesk under the SIL Open Font License 1.1 (`assets/licenses`).

## Limits

- Reads JS, TS, Svelte (scripts, not templates), Rust, Python, Go, C, C++, CUDA, C#, Java, Kotlin, Scala, Swift, PHP, Ruby,
  GDScript and Godot scenes, Verse, assembly (includes and global symbols), shaders (WGSL, GLSL, HLSL, Metal: includes and
  brackets only), and style sheets (CSS, SCSS, Sass, Less: `@import`, `@use`, `@forward`, and the code that imports them).
  Nothing to install: the grammars are built in.
- Go wires by package (go.mod), C and C++ by `#include` (next to the file, then `include`, `src` and `lib` above it), and the typed
  languages (C#, Java, Kotlin, Scala, Swift, PHP, Ruby, GDScript, Verse) by the types a file names and the files that declare them.
  Godot's `res://` starts at `project.godot`. Sass finds partials (`_name.scss`, `_index.scss`) next to the file, then from the
  folders above it. No build system is read: a path set only in a Makefile, CMake or a Sass load path is not seen, and a style
  sheet's import that isn't found is never red. HTML is not read, so a sheet only a `<link>` uses has no cords.
- Syntax errors are red in every language with a grammar, except C, C++, CUDA, Swift and Kotlin, whose grammars misread valid code
  (macros, newer syntax). Function levels are JS, TS and Rust only.
- Events pair by name (`emit('x')` with `on('x')`), narrowed by where the listener's object was imported from. Names built at
  runtime, Rust channels and callback props aren't seen.
- Web requests pair by path and method (`/api/users/42` with `/users/:id`, also under a prefix set in another file), only where
  one or two files fit best. Servers: Express, Hono, Fastify, Koa, Next.js, SvelteKit, Nuxt, FastAPI, Flask, Go's
  `net/http`, chi, gin and echo, Spring, JAX-RS, ASP.NET, Laravel, Slim, Sinatra, Rails `resources`, actix and axum. Clients:
  `fetch`, axios, ky, got, `requests`, httpx, aiohttp, Go's `http`, `HttpClient`, `RestTemplate`, reqwest. A URL put together
  at runtime from parts the file doesn't name is not seen. Services are known by about 50 libraries and hosts (`http::KNOWN`);
  any other host is shown by its name.
- The agent link is a Unix socket in `~/.mentat`; on Windows a port on 127.0.0.1, with a key in `~/.mentat` that each command carries.
