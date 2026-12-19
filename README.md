# TIDE

A Mac-style launcher for Windows, in the spirit of macOS 26's Spotlight. A
sibling of [FLOAT](https://github.com/Sahaj1207/FLOAT): native Rust, no web
view, drawn by Windows' own compositor, with FLOAT's Mac glass.

## Status: phase 3 (Search and the Dock)

- Alt+Space opens a capsule of Mac glass with a search field (Win+Alt+Space
  when another app holds Alt+Space). Esc clears, Esc again closes; clicking
  elsewhere closes and focus goes back where it was.
- Typing finds every app in Start (desktop and Store apps), Settings pages
  (by name and by the words people use: "wallpaper", "bluetooth",
  "uninstall"), files and folders (by name, and from three letters by
  what's inside documents, through the Windows Search index), sums
  ("12*7+3" = 87, Enter copies it) and a web search. Results show in a
  glass panel under the bar, grouped as Top Hit, Applications, Settings,
  Documents, Folders and Web, with apps' icons and files' thumbnails, at
  most ten rows. Files in app data, caches, build output and hidden folders
  are left out, and so are files the index lists but that are gone.
- Matching ranks like Spotlight: whole name, start, start of a word,
  initials ("vsc"), program names ("taskmgr"). It learns: what you open
  after typing something comes first the next time you type it.
- Up/Down choose (Ctrl+Up/Down jump between groups), Enter opens,
  Ctrl+Enter shows a file in Explorer; hovering and clicking work too.
- Quick Look (Ctrl+Y, as Cmd+Y): a glass card beside the results about
  the chosen one. Files show a thumbnail or a text file's first lines,
  their kind, size, dates and folder; apps their size, folder and when
  they were last opened; sums the answer, big. It stays on until turned off.
- Liquid motion, as Apple's Liquid Glass moves: the results pour out of
  the bar and flow back into it, the preview card flows out from under the
  results, and pieces closer than 7 px melt into one drop with a neck that
  thins and snaps as they part (a smooth union in the glass shader). Sizes
  settle on real springs, frame by frame at the display's own refresh, and
  the chosen row's highlight glides between rows, stretching a little as
  it goes. With Reduce Motion (Windows' animation effects off) everything
  simply appears in place. Nothing runs once it has settled.
- Actions (Ctrl+K): what can be done with the chosen result, each with
  its shortcut: Open, Run as Administrator (Ctrl+Shift+Enter), Show in
  Explorer (Ctrl+Enter), Open With, Copy the file (Ctrl+C), Copy Path
  (Ctrl+Shift+C), Properties (Alt+Enter), Open in Terminal, Uninstall,
  Copy Answer, Open Calculator. Esc goes back to the results.
- The field edits like a Mac text field: word moves and deletes with Ctrl,
  Shift to select, double-click a word, Ctrl+Z/Ctrl+Shift+Z in typing runs,
  cut/copy/paste, emoji kept whole, input methods placed at the caret.

### The Dock

- A floating shelf of Mac glass along the bottom of the screen, on a
  Mac's proportions at its default size: 64 pt icon squares edge to
  edge, every icon put on Apple's icon grid (its picture 82% of the
  square, centred, whatever margin Windows drew it with) so they all look
  one size and the gaps are the icons' own margins, room under them for
  the dots, a round slab and a faint shadow. It takes its own room, so
  maximized windows reach down to its top and no further.
- Sized as on a MacBook of the same size: its points are a Mac's
  (macOS lays laptop screens out at about 5 points per mm; Windows at
  125% on a 16" laptop at 4.5), worked out from the display's real size,
  so the Dock takes the same share of the screen as on the Mac.
- One bar, as on a Mac: `tide --taskbar hide` hides Windows' taskbar
  while the Dock runs (it's set to hide itself, and kept out of sight).
  Its setting from before is written down and put back whenever TIDE
  quits, and at the next start if TIDE was stopped; `tide --taskbar show`
  turns it off. Off unless asked for. At start the taskbar goes first, so
  the Dock appears once, in its place.
- First run keeps File Explorer, then the apps pinned to the taskbar, in
  the taskbar's order, then Settings. Open apps that aren't kept join
  after them; a divider and the Recycle Bin close the row. Kept apps are
  saved in `%LOCALAPPDATA%\TIDE\dock.tsv`.
- Magnification: icons under the pointer grow up to 1.5x, falling off
  smoothly over the next two or three, and the glass widens on both sides
  so the icon under the pointer stays under it. The name shows above it.
- A dot under each open app. Clicking an open app brings its windows
  forward (or back from minimized); clicking one that isn't open starts it
  with the Mac's launch bounce until its window appears. Apps that ask for
  attention (a flashing taskbar button) bounce three times higher.
- Pressing darkens the icon; icons slide in and out of the row as apps
  open and close. Hidden while a game or video is full screen. The glass
  redraws only when the screen behind it changes, so it costs nothing
  while still.

## Measured (this laptop, 125% scale)

| | |
|---|---|
| Opening, TIDE's own work | ~1.5 ms |
| Opening, key to screen | 18-30 ms (the next display frame) |
| First open after start | ~55 ms, fading in with Mac glass ready |
| CPU while closed | 0 |
| Opening with results showing | ~3.5 ms of work, ready in ~12 ms |
| Searching | under 1 ms per keystroke (157 apps, 50 Settings pages) |
| Finding files | ~40 ms by name, then ~30 ms more by contents, off the window's thread |
| Reading the Apps folder | ~450 ms, in the background at start and every 5 min when opened |
| Memory | ~60-68 MB while the capture is warm (3 min after closing); 27 MB of it is the graphics driver |
| Dock, start | ~60 ms, open apps found in ~9 ms |
| Dock, CPU while still | under 1% of one core with other windows animating elsewhere |

## Build and run

    cargo build --release
    target\release\tide.exe

Run `tide.exe` again to show or hide the bar. Test options: `--stage`
(stand-in desktop, so the glass shows in screenshots), `--bench N`,
`--files` (file results on the stage too), `--slow` (motion at an eighth of the speed), `--query "text"`, `--type "text"`, `--key esc|enter|up|down|...`, `--quit`.
The Dock: `--dock-hover N` (point at the Nth icon), `--dock-leave`,
`--dock-press N` (`-1` lets go), `--dock-bounce N`, `--dock-attention N`,
`--no-dock` (Search alone). The log is at
`%LOCALAPPDATA%\TIDE\tide.log`.

## Layout

- `src/main.rs`: window, hotkey, keyboard, mouse, input methods, timings
- `src/bar.rs`: the bar's visuals, text drawing, open/close animation
- `src/text.rs`: the text field's editing (unit-tested)
- `src/index.rs`: the Apps folder, Settings pages, icons, what was opened
- `src/files.rs`: files and folders from the Windows Search index
- `src/preview.rs`: Quick Look's facts about a file, read off the window's thread
- `src/actions.rs`: what Ctrl+K offers for each kind of result
- `src/spring.rs`: springs described as Apple describes them (response, damping)
- `src/rank.rs`: how well a name matches (unit-tested)
- `src/search.rs`: grouped results (unit-tested)
- `src/calc.rs`: the calculator answer (unit-tested)
- `src/lens.rs`, `src/lens.hlsl`: Mac glass, from FLOAT (to become a shared crate)
- `src/dock.rs`: the Dock's visuals: magnification, labels, dots, bounces (unit-tested)
- `src/dockwin.rs`: the Dock's window: screen room, clicks, what's open, launching
- `src/taskbar.rs`: hiding Windows' taskbar while the Dock runs, and putting it back
- `src/tasks.rs`: open app windows, kept apps, the taskbar's pins, bringing windows forward
- `src/stage.rs`: the stand-in desktop for testing
