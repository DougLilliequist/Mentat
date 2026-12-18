---
name: verify
description: Checklist for a change to Mentat itself - the rules, the tests, and a run of the real window that measures memory, idle frames and frame time on Mentat's own test project and on three.js. Use after any change to Mentat, and before saying it works.
---

# Verify a change to Mentat

Run the steps in order. Run one GPU step at a time: two at once took 60 GB and stopped the Mac once.
Never use `screencapture`; the window takes its own pictures.

1. **Rules**: `ast-grep scan` (and `ast-grep test --skip-snapshot-tests` after a change in `lint/`). The hook in
   `.claude/settings.json` runs the scan after each edit. An exception goes in the code with its reason:
   `// ast-grep-ignore: <rule>`.
2. **Lints and tests**: `cargo clippy --release --all-targets`, then `cargo test --release -- --test-threads 1`.
   `MENTAT_PNG=<dir>` writes the pictures of the offscreen tests. Look at the ones the change touches.
3. **Monkey** after a change to input or levels: `MENTAT_SEED=7 MENTAT_MONKEY=4000 cargo test --release monkey`.
4. **The real window**: `cargo build --release`, then `target/release/mentat --verify`.
   It makes a project of 40 folders x 40 files in the temp folder, opens a window, works it with its own pointer,
   and prints one line per check. Exit code 1 if one failed. Keep the window in view and your pointer off it
   (about two minutes). It uses a home of its own, so open Mentat windows and settings are left alone.
5. **The big project**: the same with `target/release/mentat --verify target/projects/three.js`. Get it once:

       git clone --depth 1 --filter=blob:none --no-checkout https://github.com/mrdoob/three.js.git target/projects/three.js
       cd target/projects/three.js && git sparse-checkout set --no-cone '*.js' '*.mjs' '*.cjs' '*.ts' '*.py' '*.wgsl' '*.glsl' '*.json' && git checkout

   On a real project `--verify` changes no files: it skips the check of a file that changes.
   `MENTAT_FOOTPRINT=1` prints the memory by category at each measurement.

## What `--verify` checks

- **Updates only when something happens, as in Figma, and only for the patch.** At rest: no frames at all.
  The pointer over empty space, the terminal that prints, a waiting component, an agent's working mark:
  frames for those, but the patch is not worked out again. A hover, a scroll, a drag, a file change: the patch
  responds, and is at rest again within 1.8 s after it stops.
- **The kept patch is right**: the patch that is kept between updates is compared to one made anew, to the pixel.
- **Speed**: a scroll in the fullest folder, and a drag, under 8 ms a frame.
- **The map** above the top level: at rest, no frames; the pointer at the window's edge moves it, under 8 ms a frame; at the
  end of the map it stops, with no frames while the pointer stays at the edge.
- **RAM and VRAM**: four tours through folders, files and every text size. Each tour under 400 MB in all and
  110 MB of graphics, the glyph atlas at most 2048 square (`footprint`, macOS only), and the last two add under 15 MB. The glyph atlas is the usual
  cause: it is capped at 2048 (`GLYPHS`), and `Ink` lays text out at six sizes an octave.

Last good numbers (2026-12-18, M1 Pro, 1480x920 at 2x): own project 157-161 MB, 76 MB graphics, 0.4 ms a frame, the map 0.35 ms;
three.js 323-327 MB, 87 MB graphics, 111 devices at 0.48 ms a frame, the map 0.39 ms.
Before (2026-12-17): own project 159 MB, 78 MB graphics, 0.4 ms a frame;
three.js 313-352 MB (about 160 MB of analysis, and copies of the full glyph atlas), 39-88 MB graphics, 111 devices at 0.5-0.7 ms a frame.
The old glyph fault (no atlas cap, text at every quarter point) gave 283 MB and 136 MB of graphics, and an atlas of 8192x2048:
the last two checks find it.

## By hand

The checks can't see these. Look at them when the change is about them:

- The look: no round corners, no shadows, no blended fades (dither), black, white and grey, red only for broken.
- Text that stays sharp and still while the view moves.
- The terminal with a real agent in it (`claude`): the footer names it, a component goes into its prompt, ⌘V of a screenshot
  attaches it, and with worktrees the list switches patch and terminal together
  once, and only when the prompt shows it.
- A real trackpad: pinch, scroll momentum, drag.
