# TIDE

A Mac-style launcher for Windows, in the spirit of macOS 26's Spotlight. A
sibling of [FLOAT](https://github.com/Sahaj1207/FLOAT): native Rust, no web
view, drawn by Windows' own compositor, with FLOAT's Mac glass.

## Status: Search, the Dock and the Menu Bar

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

- A floating shelf of Mac glass along the bottom of the screen, on the
  proportions of a real MacBook's, measured from a recording
  (`docs/mac-dock-research.md`): 64 pt icon squares 68.5 pt apart in an
  83 pt slab, every icon put on Apple's icon grid (its picture 824/1024 of
  the square, centred, whatever margin Windows drew it with). One setting,
  the size, drives every other measure.
- Hides until the pointer rests on the bottom edge for 0.19 s, then slides
  in over 0.22 s with the icons already grown under the pointer, and goes
  the moment the pointer leaves: the Mac's own timing. Windows get the
  whole screen. With hiding off it keeps its own room instead.
- Sized as on a MacBook of the same size: its points are a Mac's
  (macOS lays laptop screens out at about 5 points per mm; Windows at
  125% on a 16" laptop at 4.5), worked out from the display's real size,
  so the Dock takes the same share of the screen as on the Mac.
- One bar, as on a Mac: `tide --taskbar hide` hides Windows' taskbar
  while the Dock runs (it's set to hide itself, and kept out of sight).
  Its setting from before is written down and put back whenever TIDE
  quits, and at the next start if TIDE was stopped; `tide --taskbar show`
  turns it off. Off unless asked for. If the Dock can't start, the
  taskbar comes straight back. At start the taskbar goes first, so
  the Dock appears once, in its place. Explorer takes up to half a second
  over each change to its taskbar: that happens on the side, and it's
  watched a while longer, as Explorer likes to show it again.
- First run keeps File Explorer, then the apps pinned to the taskbar, in
  the taskbar's order, then Settings. Open apps that aren't kept join
  after them; a divider and the Recycle Bin close the row. Kept apps are
  saved in `%LOCALAPPDATA%\TIDE\dock.tsv`.
- Magnification: the icon under the pointer grows 1.2x (up to 2x in the
  settings, or off), falling off as cos² over three and a half icons, and the
  glass widens on both sides so the spot under the pointer stays put. The
  name shows above it in a capsule with a tail.
- Right-click an app for its windows, New Window, Options (Keep in Dock,
  Open at Login, Show in File Explorer), Show All Windows, Hide and Quit.
  Right-click the divider or the glass for the Dock's own menu: hiding,
  magnification, Dock Settings. The Recycle Bin offers Open and Empty
  (Windows asks first).
- Drag an icon along the Dock to move it, or well clear of it to take it
  off ("Remove" shows when letting go would). Dragging an open app that
  isn't kept keeps it. Drag the divider up or down to resize the Dock.
- Minimized windows sit beside the divider as small live pictures with
  their app's badge; click one to bring it back. Or have them go into
  their app's icon (Dock Settings). Windows put away with Hide don't show.
- A dot under each open app. Clicking an open app brings its windows
  forward (or back from minimized); clicking one that isn't open starts it
  with the Mac's launch bounce until its window appears. An app that asks
  for attention (a flashing taskbar button) jumps once, higher, and not
  again until it's been looked at, however long its button flashes; or
  until it's opened, or not at all (Dock Settings).
- TIDE Settings is an app in the Dock like any other while it's open.
- Pressing darkens the icon; icons slide in and out of the row as apps
  open and close. Hidden while a game or video is full screen. The glass
  redraws only when the screen behind it changes, so it costs nothing
  while still.

### The Menu Bar

- Across the top, 28 pt as measured, with no background: the wallpaper
  shows through and the text turns black or white by how bright it is up
  there. It keeps its own room, and FLOAT's island hangs over it like a
  MacBook's notch.
- The TIDE menu (a Mac's Apple menu): About This PC, System Settings,
  Microsoft Store, TIDE Settings, Windows' taskbar, Force Quit
  (Task Manager), Sleep, Restart, Shut Down, Lock Screen, Log Out. The
  last ones ask first.
- The front app's name in bold with App, File and Window menus (hide,
  quit, new window, close, minimize, zoom, left and right half, its
  windows), and Go for File Explorer. Windows apps keep their own menus
  inside their windows, so only what truly works from outside is offered.
- Wi-Fi or Ethernet, battery (with its percentage if wanted), search,
  quick settings and the clock (date, seconds, 12 or 24 hours). The last
  two open Windows' own panels (Win+A, Win+N).
- With one menu open, pointing at another title opens that one. Arrows,
  Enter and Esc work in every menu.

### TIDE Settings

From the TIDE menu, or the Dock's right-click menu. Laid out as System
Settings is: sections down the side, rows in rounded groups. Everything
works at once and is saved; Reset puts it all back.

- General: open TIDE at login, hide the Windows taskbar, light, dark or
  automatic, Liquid glass (live) or Frosted (Windows' own blur: lighter on
  the PC, and it shows in screen recordings), how tinted the glass is, and
  animations at the Mac's speed, faster, or off.
- Dock: size, magnification and how much, hiding and how long the pointer
  waits at the edge, what an app wanting attention does, the launch
  bounce, dots, minimizing into the app's icon.
- Menu Bar: shown or not, date, seconds, 12 or 24 hours, battery
  percentage.
- Search: its shortcut (Alt+Space, Ctrl+Space, Win+Alt+Space or
  Ctrl+Alt+Space; if another app holds it, it says so and uses the next
  free one), and whether files are found too.

### Kept smooth

- One capture of each display, shared by everything made of glass, started
  and stopped on a thread of its own and kept warm for 4 s, so a menu or
  the Dock never waits for it.
- Asking what's open (every window and program about itself) is off the
  drawing thread too.
- Motion goes by when the display really showed each frame, not by when
  the thread got to it, and TIDE asks Windows not to slow it down as
  background work. Each run of motion logs its late frames.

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
| Memory | ~73 MB with everything running, ~78 MB after using menus and Settings; 27 MB of it is the graphics driver |
| Start, all of TIDE | ~380 ms; ~150 ms of it the Dock and the Menu Bar |
| CPU, Dock hidden | ~0.2% of one core |
| CPU, Dock out | under 1% of one core over a still desktop, more when things move behind it |
| CPU, a menu open | 1-3% of one core with Liquid glass, ~0.5% with Frosted |
| Dock sliding in | 13 frames, none or one of them late (over 26 ms) |
| Menus | up in 45-100 ms on Liquid glass, ~20 ms on Frosted |
| Quitting | ~0.7 s, nearly all of it Explorer putting the taskbar back |

## Build and run

    cargo build --release
    target\release\tide.exe

Run `tide.exe` again to show or hide the bar. Test options: `--stage`
(stand-in desktop, so the glass shows in screenshots), `--bench N`,
`--files` (file results on the stage too), `--slow` (motion at an eighth of the speed), `--query "text"`, `--type "text"`, `--key esc|enter|up|down|...`, `--quit`.
The Dock: `--dock-hover N` (point at the Nth icon), `--dock-leave`,
`--dock-press N` (`-1` lets go), `--dock-bounce N`, `--dock-attention N`,
`--dock-show N`, `--dock-menu N` (`-1`: the Dock's own),
`--dock-settings N` (the Settings window's Nth section), `--dock-resize N`, `--dock-lift N`, `--dock-carry N`,
`--dock-away`, `--dock-drop`, `--autohide` (hiding on the stage),
`--no-dock` (Search alone). The Menu Bar: `--bar-menu N`.
`--set NAME VALUE` changes a setting of a running TIDE: `size`, `magnify`,
`peak`, `autohide`, `wait` (ms), `attention`, `bounce`, `dots`, `intoicon`,
`menubar`, `percent`, `date`, `seconds`, `clock`, `glass`, `tint`, `motion`,
`look`, `shortcut`, `files`; a number, on or off, or a choice's place in its
list from 0. Pictures of every Settings section without opening it:
`cargo test pictures_of_settings -- --ignored`. The log is at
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
- `src/drag.rs`: the icon under the pointer while it's dragged
- `src/menu.rs`: glass menus (unit-tested)
- `src/settings.rs`: the Settings window (unit-tested)
- `src/screen.rs`: the shared capture of each display (unit-tested)
- `src/menubar.rs`: the Menu Bar
- `src/kit.rs`: drawing tools the Dock, the menus and the Menu Bar share
- `src/prefs.rs`: what can be set (unit-tested), kept in `%LOCALAPPDATA%\TIDE\prefs.tsv`
- `src/login.rs`: opening at login, for the Dock's apps and TIDE itself
- `src/power.rs`: sleep, lock, restart, shut down, log out
- `src/taskbar.rs`: hiding Windows' taskbar while the Dock runs, and putting it back
- `src/tasks.rs`: open app windows, kept apps, the taskbar's pins, bringing windows forward
- `src/stage.rs`: the stand-in desktop for testing
