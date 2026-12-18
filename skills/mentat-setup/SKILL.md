---
name: mentat-setup
description: Install Mentat (a live node patch of a code base, github.com/DougLilliequist/Mentat) on this machine, register its MCP server with the coding agent, check both, and open it on a project. Use when the user wants to try, install, set up or update Mentat, or asks why the `mentat` MCP server does not connect.
---

# Set up Mentat

Mentat shows a code base as a live node patch: every file is a device, every import a cord. It has a window for the person and an
MCP server (`mentat mcp`) for the agent. Setup is four steps: install the binary, register the server, check both, open a project.

Rules for the whole setup:

- Ask before you install Rust, change a shell profile, or change PATH. Say which file or setting changes.
- Do not run `sudo` yourself. Give the user the command.
- Never put the user's name, email or paths in a request to an outside service.
- Report what you did with the exact commands and their output. If a step failed, say so.

## 1. Find the platform

Run `uname -sm` (macOS, Linux) or `$env:PROCESSOR_ARCHITECTURE` (Windows PowerShell). Pick the asset suffix:

| Platform | Asset suffix | Install folder |
|---|---|---|
| macOS, Apple silicon (`Darwin arm64`) | `-macos-arm64.tar.gz` | `~/.local/bin` |
| macOS, Intel (`Darwin x86_64`) | `-macos-x86_64.tar.gz` | `~/.local/bin` |
| Linux x86_64 | `-linux-x86_64.tar.gz` | `~/.local/bin` |
| Windows x86_64 (`AMD64`) | `-windows-x86_64.zip` | `%LOCALAPPDATA%\Programs\mentat` |

Other platforms (Linux on ARM, Windows on ARM) have no ready build: use step 2b.

If `mentat --help` already works, ask whether to update it. If the user says no, go to step 3.

## 2a. Install a ready build (preferred)

Get the newest release:

    curl -fsSL https://api.github.com/repos/DougLilliequist/Mentat/releases/latest

If that answers 404, there is no release yet: use step 2b. Otherwise take the `browser_download_url` of the asset whose name ends with
the suffix from step 1. Each archive holds one folder with `mentat` (or `mentat.exe`), `README.md`, `LICENSE` and `font-licenses/`.

macOS and Linux:

    tmp=$(mktemp -d) && cd "$tmp"
    curl -fsSLO <browser_download_url>
    tar xzf mentat-*.tar.gz
    mkdir -p ~/.local/bin && cp mentat-*/mentat ~/.local/bin/mentat && chmod +x ~/.local/bin/mentat

Windows (PowerShell):

    $dir = "$env:LOCALAPPDATA\Programs\mentat"; New-Item -ItemType Directory -Force $dir | Out-Null
    $zip = "$env:TEMP\mentat.zip"; Invoke-WebRequest <browser_download_url> -OutFile $zip
    Expand-Archive $zip -DestinationPath "$env:TEMP\mentat" -Force
    Copy-Item "$env:TEMP\mentat\mentat-*\mentat.exe" $dir -Force

Notes:

- The builds are not signed. A file that `curl` downloads on macOS has no quarantine flag, so it runs. If the user downloaded it in a
  browser, run `xattr -d com.apple.quarantine ~/.local/bin/mentat`. On Windows, SmartScreen can ask once: "More info", then "Run anyway".
- Linux needs a Vulkan or OpenGL driver and `libxkbcommon` (Debian, Ubuntu: `libxkbcommon0`, `mesa-vulkan-drivers`). Give the user the
  `sudo apt install ...` line if `mentat --help` works but the window does not open.

## 2b. Build from source (no release, or another platform)

This needs Rust. Check with `cargo --version`. If it is missing, ask the user, then install it from https://rustup.rs.

    cargo install --git https://github.com/DougLilliequist/Mentat --locked

That puts `mentat` in `~/.cargo/bin` (Windows: `%USERPROFILE%\.cargo\bin`), which rustup puts on PATH. It takes a few minutes.
On Linux, the build also needs: `libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev pkg-config`.

## 3. Make sure it is on PATH

Run `mentat --help` in a new shell (macOS, Linux: `command -v mentat`; Windows: `Get-Command mentat`). It must print
"Mentat: a live node patch of a code base".

If it is not found, the install folder is not on PATH. Ask the user, then:

- macOS (zsh): add `export PATH="$HOME/.local/bin:$PATH"` to `~/.zshrc`.
- Linux (bash): the same line in `~/.bashrc` (most distributions already have `~/.local/bin` on PATH after a new login).
- Windows: `[Environment]::SetEnvironmentVariable("Path", "$([Environment]::GetEnvironmentVariable('Path','User'));$env:LOCALAPPDATA\Programs\mentat", "User")`,
  then open a new terminal.

The coding agent starts `mentat` by name, so PATH has to be right for the agent too, not only for this shell. This is the usual cause of
"Executable not found in $PATH: mentat".

## 4. Register the MCP server

Register it once for the user, not for one project: `mentat mcp` works on the folder the agent runs in.

Register it with the agent you are, and with any other agent the user names. Each takes its own command:

    claude mcp add --scope user mentat -- mentat mcp        # Claude Code
    codex mcp add mentat -- mentat mcp                      # Codex
    agy mcp add mentat mentat mcp                           # Antigravity (flags before the name)
    opencode mcp add --global mentat -- mentat mcp          # OpenCode
    gemini mcp add -s user mentat mentat mcp                # Gemini CLI

First see if it is there (`claude mcp get mentat`, `codex mcp list`, `agy mcp list`, `opencode mcp list`, `gemini mcp list`); if so,
leave it. Pi (0.99 on) reads `~/.pi/agent/mcp.json`, Cursor `~/.cursor/mcp.json`, and most other agents a file of the same shape. Add
the entry next to the servers already there, never in place of them, then `/reload` in Pi:

    { "mcpServers": { "mentat": { "command": "mentat", "args": ["mcp"] } } }

## 5. Check the server

From a project folder, send a handshake and list the tools (macOS, Linux):

    printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"setup","version":"1"}}}' \
      '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' | mentat mcp

Two JSON lines must come back. The second lists the tools: `overview`, `inspect`, `impact`, `trace`, `look`, `focus`, `mark`, `plan`,
`component`, `clear`, `open`. Tell the user that the agent sees the server only in a new agent session.

## 6. Open a project

Ask which project to open, if the user did not say. Then start the window in the background, so this session goes on:

    mentat <project folder>          # macOS, Linux: nohup mentat <dir> >/dev/null 2>&1 &
    Start-Process mentat -ArgumentList "<dir>"    # Windows

The first time, Mentat reads the whole project (the window says "Thinking", then more mentat words). A large project takes some seconds. From then on the patch follows every
change on disk. A folder inside a git repository opens the whole repository, on that folder.

## 7. Tell the user what they have

Keep it short:

- Double-click or zoom into a folder to enter it; Esc to leave. Hover a file to see which way its cords go.
- Right-click on the patch to write a component: a short wish that goes to the agent in Mentat's terminal.
- The Terminal link (or ⌘J) opens a terminal next to the patch, in the project. Start the agent there (`claude`, `codex`). A project
  with git worktrees gets a list of them next to the terminal, each with its own terminal; a click opens one in the patch too.
- The agent can now use the `mentat` tools: `overview` to start, `impact` before a change, `plan` to show new files before they exist.
- On Windows the window and the agent talk over a port on 127.0.0.1 (from v0.2.1). Windows Firewall does not ask about it: it
  listens on this machine only.

To update later: run this skill again (step 2a or 2b replaces the binary). The MCP registration stays.
