# TIDE

A Mac-style launcher for Windows, in the spirit of macOS 26's Spotlight. A
sibling of [FLOAT](https://github.com/Sahaj1207/FLOAT): native Rust, no web
view, drawn by Windows' own compositor, with FLOAT's Mac glass.

## Status: phase 1 (the bar)

- Alt+Space opens a capsule of Mac glass with a search field (Win+Alt+Space
  when another app holds Alt+Space). Esc clears, Esc again closes; clicking
  elsewhere closes and focus goes back where it was.
- The field edits like a Mac text field: word moves and deletes with Ctrl,
  Shift to select, double-click a word, Ctrl+Z/Ctrl+Shift+Z in typing runs,
  cut/copy/paste, emoji kept whole, input methods placed at the caret.
- Search itself comes in phase 2.

## Measured (this laptop, 125% scale)

| | |
|---|---|
| Opening, TIDE's own work | ~1.5 ms |
| Opening, key to screen | 18-30 ms (the next display frame) |
| First open after start | ~55 ms, fading in with Mac glass ready |
| CPU while closed | 0 |
| Memory | ~49 MB while the capture is warm (3 min after closing), ~37 MB after; 27 MB of it is the graphics driver |

## Build and run

    cargo build --release
    target\release\tide.exe

Run `tide.exe` again to show or hide the bar. Test options: `--stage`
(stand-in desktop, so the glass shows in screenshots), `--bench N`,
`--type "text"`, `--key esc|enter|left|...`, `--quit`. The log is at
`%LOCALAPPDATA%\TIDE\tide.log`.

## Layout

- `src/main.rs`: window, hotkey, keyboard, mouse, input methods, timings
- `src/bar.rs`: the bar's visuals, text drawing, open/close animation
- `src/text.rs`: the text field's editing (unit-tested)
- `src/lens.rs`, `src/lens.hlsl`: Mac glass, from FLOAT (to become a shared crate)
- `src/stage.rs`: the stand-in desktop for testing
