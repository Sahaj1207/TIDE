# TIDE

A Mac-style launcher for Windows, in the spirit of macOS 26's Spotlight. A
sibling of [FLOAT](https://github.com/Sahaj1207/FLOAT): native Rust, no web
view, drawn by Windows' own compositor, with FLOAT's Mac glass.

## Status: phase 2 (search)

- Alt+Space opens a capsule of Mac glass with a search field (Win+Alt+Space
  when another app holds Alt+Space). Esc clears, Esc again closes; clicking
  elsewhere closes and focus goes back where it was.
- Typing finds every app in Start (desktop and Store apps), Settings pages
  (by name and by the words people use: "wallpaper", "bluetooth",
  "uninstall"), sums ("12*7+3" = 87, Enter copies it) and a web search.
  Results show in a glass panel under the bar, grouped as Top Hit,
  Applications, Settings and Web, with the apps' own icons.
- Matching ranks like Spotlight: whole name, start, start of a word,
  initials ("vsc"), program names ("taskmgr"). It learns: what you open
  after typing something comes first the next time you type it.
- Up/Down choose (Ctrl+Up/Down jump between groups), Enter opens, hovering
  and clicking work too.
- The field edits like a Mac text field: word moves and deletes with Ctrl,
  Shift to select, double-click a word, Ctrl+Z/Ctrl+Shift+Z in typing runs,
  cut/copy/paste, emoji kept whole, input methods placed at the caret.

## Measured (this laptop, 125% scale)

| | |
|---|---|
| Opening, TIDE's own work | ~1.5 ms |
| Opening, key to screen | 18-30 ms (the next display frame) |
| First open after start | ~55 ms, fading in with Mac glass ready |
| CPU while closed | 0 |
| Opening with results showing | ~3.5 ms of work, ready in ~12 ms |
| Searching | under 1 ms per keystroke (157 apps, 50 Settings pages) |
| Reading the Apps folder | ~450 ms, in the background at start and every 5 min when opened |
| Memory | ~50-59 MB while the capture is warm (3 min after closing); 27 MB of it is the graphics driver |

## Build and run

    cargo build --release
    target\release\tide.exe

Run `tide.exe` again to show or hide the bar. Test options: `--stage`
(stand-in desktop, so the glass shows in screenshots), `--bench N`,
`--query "text"`, `--type "text"`, `--key esc|enter|up|down|...`, `--quit`. The log is at
`%LOCALAPPDATA%\TIDE\tide.log`.

## Layout

- `src/main.rs`: window, hotkey, keyboard, mouse, input methods, timings
- `src/bar.rs`: the bar's visuals, text drawing, open/close animation
- `src/text.rs`: the text field's editing (unit-tested)
- `src/index.rs`: the Apps folder, Settings pages, icons, what was opened
- `src/rank.rs`: how well a name matches (unit-tested)
- `src/search.rs`: grouped results (unit-tested)
- `src/calc.rs`: the calculator answer (unit-tested)
- `src/lens.rs`, `src/lens.hlsl`: Mac glass, from FLOAT (to become a shared crate)
- `src/stage.rs`: the stand-in desktop for testing
