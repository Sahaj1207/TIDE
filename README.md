# TIDE

The parts of a Mac, for Windows, in one light app: Search in the spirit of
macOS 26's Spotlight, the Dock, the Menu Bar, Control Center and every window
at a glance. A sibling of [FLOAT](https://github.com/Sahaj1207/FLOAT): native
Rust, no web view, drawn by Windows' own compositor, with FLOAT's Mac glass.

What sets it apart:

- **One app whose parts know each other.** Search runs all of it: "volume 40",
  "left half", "dark mode", "timer 10 min tea" are done as they're typed.
- **Live glass.** It bends and colours what's really behind it, as it moves.
- **Measured, not guessed.** Sizes and timings come from a real MacBook.
- **Light.** About 50 MB for everything with Frosted glass, nothing running
  while it's still.
- **Private.** No account, and nothing goes to the internet. Only Phone Drop
  uses the network: your own, and only while it's open. What you copy is kept
  in memory only, and only if you ask.
- **Yours to dress.** Six themes, four icon styles, any picture for any app,
  and widgets and desktop icons that match.
- **Your phone belongs to it.** Phone Drop is AirDrop's ease between this PC
  and any phone, with nothing to install on the phone.
- **It replaces nothing.** Explorer stays; quit TIDE and Windows is as before.

## Getting it

Download the setup from [Releases](https://github.com/Sahaj1207/TIDE/releases/latest)
and run it. For Windows 11 (Windows 10 from version 2004 may do), 64-bit. It
installs for one user, needs no administrator, and uninstalls from Windows'
Settings like any app.

**"Windows protected your PC"?** TIDE isn't signed yet, so Windows doesn't know
it: click More info, then Run anyway. With Smart App Control on, Windows blocks
unsigned apps altogether. GitHub shows each file's SHA-256 checksum, so you can
check your download.

TIDE is an independent project. It isn't made, backed or approved by Apple or
Microsoft, and carries none of Apple's icons, fonts or code. Mac, MacBook,
macOS, Spotlight, AirDrop and iPhone are Apple's trademarks.

## What it does

### Search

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
- Four views on round glass buttons beside the empty bar, as in macOS 26
  (Ctrl+1 to Ctrl+4, or Tab): Applications (all of them, as icons, the ones
  used most first), Files (the latest first), Actions and Clipboard. Esc
  goes back.
- About 45 actions, found by name anywhere in Search or said outright:
  window places ("left two thirds", "quarters"), every window, Control
  Center, volume and brightness ("volume 40", "brightness 70"), mute, music,
  dark mode, keep awake ("keep awake 2 hours"), screenshot, cast, Wi-Fi,
  Bluetooth, notifications, the Recycle Bin, sleep, lock, restart and the
  rest (those that end things ask first).
- Quick keys: each action has a few letters that find it first ("lh"), and
  Ctrl+K, Set Quick Key gives any app, page or action letters of your own.
- Clipboard history, off until asked for: text, links, pictures and files
  copied in the last 30 minutes, 8 hours or 7 days, in memory only. What
  password managers mark as private is never kept. Enter pastes into the app
  before, Shift+Enter without its fonts, Delete forgets it.
- Timers: "timer 10 min tea" counts down in the Menu Bar and ends with a
  banner and a sound. With FLOAT 3.3 or newer running, timers go to its
  island, and "note call the bank" to its notes.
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
- Wi-Fi or Ethernet, battery (with its percentage if wanted), a running
  timer, search, Control Center and the clock (date, seconds, 12 or 24
  hours). The clock opens Windows' calendar and notifications.
- Background apps' icons, as a Mac's menu extras, while Windows' taskbar is
  hidden. Those Windows keeps on its taskbar stand in the bar; the others,
  and any there's no room for, are behind an arrow, by name. Every click
  goes to the app as the taskbar would send it. Icons of one colour are
  drawn in the bar's own ink; coloured ones keep their colours. Explorer
  hears everything too, so its taskbar has them all when TIDE quits. An app
  that doesn't tell its icon again when asked shows it at its next start.
- With one menu open, pointing at another title opens that one. Arrows,
  Enter and Esc work in every menu.

### Control Center

- From the Menu Bar: separate pieces of glass as in macOS 26. Wi-Fi,
  Bluetooth, dark mode, keep awake, screenshot, cast and Phone Drop; brightness and sound
  as sliders, with the choice of speakers; what's playing, with its picture
  and buttons.

### Windows

- Every window at a glance (Ctrl+Win+Up, a screen corner, or Search): they
  spread out from where they are, live, with their names; the desktops stand
  along the top. Ctrl+Win+Down shows one app's windows.
- Places: halves, quarters, thirds, two thirds, the middle, the whole screen,
  or two windows side by side or one above the other, or four in quarters,
  by Ctrl+Alt with arrows and letters, the Window menu or Search. With the Mac's even margins if wanted.

- The app switcher: Alt+Tab shows one row of big icons on glass, one for
  each app, the last used first, as Cmd+Tab does. Tab, Shift+Tab, the
  arrows or the pointer choose; letting go of Alt goes there, Esc doesn't.
  While Alt is held, Q quits the chosen app, H hides it and Down shows its
  windows. A quick tap goes to the last app without showing anything.
  Alt with the key above Tab goes through one app's windows. In a game that
  has the whole screen, and in windows run as administrator, Alt+Tab stays
  Windows' own.

### Phone Drop

- Drop files on the Dock, or open Phone Drop from Search ("pd"), Control
  Center or a file's actions (Ctrl+Shift+P). Scan the code with the phone's
  camera and its browser opens a page: save what the PC offers, or send
  photos, films and files to the PC's Downloads. iPhone and Android, nothing
  to install, no account.
- Files go straight across the Wi-Fi, never through the internet. One that's
  cut off, by a locked phone or a lost connection, goes on where it stopped.
  Dates are kept, and nothing is ever written over.
- Several files go as one: what's on its way, how fast, how long, and Stop.
  Closing the panel lets what's on its way arrive, then says so.
- Photos open large on the phone, to swipe through and keep in Photos;
  everything can be saved at once as a zip, made while it's sent.
- It listens only while it's open, and each code works only until it's
  closed. The first time, Windows asks an administrator to let phones reach
  TIDE: a firewall rule for this program and devices on the same network
  only, "TIDE Phone Drop" (it stays behind if TIDE is uninstalled, and lets
  nothing in then).
- The way across is plain HTTP: anything else would greet the phone with a
  browser warning, as there's no certificate for a PC at home. What protects
  it is the Wi-Fi's own encryption, so use it on networks you trust.
- Not on the same Wi-Fi, or it keeps devices apart (hotels, offices)? The
  phone's own hotspot does it.

### Quick Look

- Select a file in File Explorer or on the desktop and press Space: it
  opens on glass, large. Space or Esc closes it. With several selected, Left
  and Right go through them; with one, moving the selection in File Explorer
  changes what's shown.
- Pictures (turned the right way up), PDFs page by page, text and code,
  the words of Word and other documents Windows can read, and films and
  sounds that play with a pause button and a track. Anything else shows its
  icon, kind, size and dates.
- A Space typed in a file's name, in a search or in the address is a space.
- Files that are only in the cloud aren't downloaded for it.

### Looks

- Every app's icon stands on a Mac's rounded tile, whatever shape it came
  in, in one of macOS 26's four styles: Default, Dark, Clear or Tinted; or
  as Windows has it. The Dock and Search both follow. An icon that
  has a tile of its own keeps it; a loose sign gets one that suits its
  colours.
- Themes set the appearance, the icons and the colour in one click: Mac,
  Midnight, Crystal, Sunset, Rose, Windows. Change something and the result
  is kept as Yours.
- The colour can follow the wallpaper: the last dot in Settings takes the
  strongest colour in the picture and changes when the picture does.
- Any picture for one app: right-click it in the Dock, Options, Change
  Icon. Use Its Own Icon goes back.
- Match the icons on the desktop (off until turned on): the user's own
  shortcuts to apps and games take the style too. Every shortcut is kept
  byte for byte first and put back, date and all, when this is turned off,
  when TIDE quits and when it's uninstalled. Files, folders, web links and
  shortcuts for everyone on the PC stay as they are. On a desktop that
  OneDrive syncs, the shortcuts look blank on the other PCs, and Settings
  says so.

### Widgets

- On the desktop, under every window (off until turned on): a clock, the
  month, the battery, what's playing with its buttons, and processor,
  memory and disk. Drag one and it settles in the nearest free place;
  right-click to remove it. They follow the icon style; Clear ones are
  glass over the wallpaper, writing in dark where it's bright.
- They draw only when what they show changes: the clock once a minute, the
  calendar once a day, a song when the player says so.
- Nothing is fetched, so there's no weather.

### The welcome

- The first time, TIDE says what there is and offers four choices: hide the
  Windows taskbar, open at login, remember what's copied, and show in screen
  recordings. Nothing changes before Start is pressed. "Welcome to TIDE" in
  Search shows it again.

### TIDE Settings

From the TIDE menu, or the Dock's right-click menu. Laid out as System
Settings is: sections down the side, rows in rounded groups. Everything
works at once and is saved; Reset puts it all back.

- General: open TIDE at login, hide the Windows taskbar, and animations at
  the Mac's speed, faster, or off.
- Appearance: the theme, light, dark or automatic, the colour, the icon and
  widget style, Liquid glass (live) or Frosted (Windows' own blur: lighter
  on the PC, and it shows in screen recordings), and how tinted it is.
- Dock: size, magnification and how much, hiding and how long the pointer
  waits at the edge, what an app wanting attention does, the launch
  bounce, dots, minimizing into the app's icon.
- Menu Bar: shown or not, date, seconds, 12 or 24 hours, battery
  percentage, background apps and which of them stay in view.
- Windows: the keys and the corner that show every window, the keys for
  places, margins, the app switcher, and Quick Look with the Space key.
- Desktop: matching the icons there, and which widgets.
- Search: its shortcut (Alt+Space, Ctrl+Space, Win+Alt+Space or
  Ctrl+Alt+Space; if another app holds it, it says so and uses the next
  free one), whether files are found too, and the clipboard history.

### Kept smooth

- One capture of each display, shared by everything made of glass, started
  and stopped on a thread of its own and kept warm for 4 s, so a menu or
  the Dock never waits for it.
- Asking what's open (every window and program about itself) is off the
  drawing thread too.
- Icons and the list of apps are read by a helper, a second copy of TIDE
  that's there while Search is open and a few seconds after. Windows keeps
  every big icon in the program that asked for it, and loads other
  companies' icon plug-ins into it: both leave with the helper, and a
  plug-in that crashes can't take TIDE along.
- A few seconds after Search closes, what it kept only to be quick goes.
- Alt+Tab and Space need TIDE to hear the keys. A thread that does nothing
  else hears them, keeps none, and writes none down. Turning both off in
  Settings stops it.
- TIDE draws on the processor, which takes far less memory than a graphics
  driver and is as quick for things this small. Only Liquid glass uses the
  graphics card, and lets it go when Frosted is chosen.
- If the graphics driver restarts, the glass is made anew. If TIDE itself
  ever crashes, a small second TIDE that waits for just that puts Windows'
  taskbar back and starts TIDE again (not if it crashes within a minute of
  its start).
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
| Memory (private) | ~50 MB with Frosted glass, 52 MB after using all of it (0.10: 135 and 154 MB); 123 to 139 MB with Liquid glass, which needs the graphics card |
| The helper, only while Search is open | ~43 MB, gone 4 s after |
| The program | 2.5 MB; the setup 5.8 MB with FLOAT in it |
| Start, all of TIDE | ~380 ms; ~150 ms of it the Dock and the Menu Bar |
| CPU, Dock hidden | ~0.2% of one core |
| CPU, Dock out | under 1% of one core over a still desktop, more when things move behind it |
| CPU, a menu open | 1-3% of one core with Liquid glass, ~0.5% with Frosted |
| Dock sliding in | 13 frames, none or one of them late (over 26 ms) |
| Menus | up in 45-100 ms on Liquid glass, ~20 ms on Frosted |
| Phone Drop | open in ~4 ms (Frosted), listening in under 100 ms; ~4 MB more while 1 GB arrives |
| Phone Drop's own limit | 260 MB/s in, 730 MB/s out, measured inside this PC: over Wi-Fi, the Wi-Fi decides |
| Quitting | ~0.7 s, nearly all of it Explorer putting the taskbar back |

## Build and run

    cargo build --release
    target\release\tide.exe

The setup program, `dist\TIDE-<version>-setup.exe`, for one user, without an
administrator, with FLOAT as a choice (needs Python with Pillow, NSIS and
FLOAT's own setup):

    python setup\build.py --float path\to\FLOAT_3.3.0_x64-setup.exe

It isn't signed, so Windows may say it doesn't know it the first time. With a
certificate for signing code, `--sign THUMBPRINT` signs TIDE, its uninstaller,
FLOAT's setup and the setup itself.
`/S` installs quietly, `/S /FLOAT` with FLOAT too.

Run `tide.exe` again to show or hide the bar. Test options: `--stage`
(stand-in desktop, so the glass shows in screenshots), `--bench N`,
`--files` (file results on the stage too), `--slow` (motion at an eighth of the speed), `--query "text"`, `--type "text"`, `--key esc|enter|up|down|tab|apps|files|commands|clipboard|...`, `--welcome`, `--quit` (waits until TIDE has gone).
The Dock: `--dock-hover N` (point at the Nth icon), `--dock-leave`,
`--dock-press N` (`-1` lets go), `--dock-bounce N`, `--dock-attention N`,
`--dock-show N`, `--dock-menu N` (`-1`: the Dock's own),
`--dock-settings N` (the Settings window's Nth section), `--dock-resize N`, `--dock-lift N`, `--dock-carry N`,
`--dock-away`, `--dock-drop`, `--autohide` (hiding on the stage),
`--no-dock` (Search alone). The Menu Bar: `--bar-menu N`. On the stage only:
the app switcher, `--press next|back|done|cancel|...`, and Quick Look over the
files of the folder named in `TIDE_STAGE_LOOK`, `--look N|all|next|back|close`.
`--phone` opens or closes Phone Drop; on the stage it listens to this PC only
(`TIDE_STAGE_PORT`), takes files into `TIDE_STAGE_INBOX`, offers those in
`TIDE_STAGE_FILES` (`--phone 1`), and `--dock-files`, `--dock-files-drop`
hold them over the Dock and let go.
`--set NAME VALUE` changes a setting of a running TIDE: `size`, `magnify`,
`peak`, `autohide`, `wait` (ms), `attention`, `bounce`, `dots`, `intoicon`,
`menubar`, `percent`, `date`, `seconds`, `clock`, `glass`, `tint`, `motion`,
`look`, `shortcut`, `files`, `clips`, `theme`, `icons`, `color`, `deskicons`,
`widgets`, `wclock`, `wcalendar`, `wbattery`, `wmusic`, `wpc`, `switcher`,
`quicklook`; a number, on or off, or a choice's place in its
list from 0. Pictures of every Settings section without opening it:
`cargo test pictures_of_settings -- --ignored`; of every icon style:
`cargo test pictures_of_styles -- --ignored`. The log is at
`%LOCALAPPDATA%\TIDE\tide.log`. `--desktop-icons` dresses the desktop's
shortcuts as the settings say, `--desktop-icons off` puts them back; on the
stage only a folder named in `TIDE_STAGE_DESKTOP` is touched.

## Layout

- `src/main.rs`: window, hotkey, keyboard, mouse, input methods, timings
- `src/bar.rs`: the bar's visuals, text drawing, open/close animation
- `src/text.rs`: the text field's editing (unit-tested)
- `src/index.rs`: the Apps folder, Settings pages, icons, what was opened
- `src/helper.rs`: the second copy that reads icons and the list of apps (unit-tested)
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
- `src/commands.rs`: TIDE's own actions: what they're called, what's typed for them, doing them (unit-tested)
- `src/clips.rs`: the clipboard history (unit-tested)
- `src/timer.rs`, `src/banner.rs`: the timer and the banner at its end
- `src/float.rs`: handing timers and notes to FLOAT (unit-tested)
- `src/signs.rs`: the drawn icons of actions and views
- `src/glass.rs`: a window of any number of glass pieces
- `src/control.rs`, `src/system.rs`: Control Center, and what it turns and slides
- `src/overview.rs`, `src/snap.rs`: every window at a glance, and window places (unit-tested)
- `src/keys.rs`: hears Alt+Tab and Space, and what each key means then (unit-tested)
- `src/switcher.rs`: the app switcher (unit-tested)
- `src/look.rs`: Quick Look's window (unit-tested)
- `src/chosen.rs`: what's selected in File Explorer or on the desktop (unit-tested)
- `src/sight.rs`: turns a file into a picture, a page or words (unit-tested)
- `src/phonedrop.rs`: Phone Drop's panel (unit-tested)
- `src/beam.rs`, `src/beam.html`: what talks to the phone, and the page it shows (tested over a real connection)
- `src/qr.rs`, `src/zip.rs`: the code to scan, and a zip made while it's sent (unit-tested)
- `src/net.rs`: which network the phone can reach, and Windows' firewall
- `src/drops.rs`: files dropped on TIDE's windows (tested)
- `src/shade.rs`: the wallpaper's colour (unit-tested)
- `src/welcome.rs`: the first start's welcome
- `src/power.rs`: sleep, lock, restart, shut down, log out
- `src/taskbar.rs`: hiding Windows' taskbar while the Dock runs, and putting it back
- `src/standin.rs`: stands in for the hidden taskbar, so background apps' icons reach TIDE, and passes all on to Explorer (tested on a desktop of its own)
- `src/extras.rs`: background apps' icons: names, pictures, which stay in view, clicks (unit-tested)
- `src/guard.rs`: the second TIDE that puts things right after a crash (unit-tested)
- `src/tasks.rs`: open app windows, kept apps, the taskbar's pins, bringing windows forward
- `src/style.rs`: the tile and the four icon styles (unit-tested)
- `src/deskicons.rs`: the desktop's shortcuts in the same style, and back (unit-tested)
- `src/widgets.rs`: the widgets on the desktop (unit-tested)
- `src/stage.rs`: the stand-in desktop for testing

## License

Made and maintained by Sahaj Alatage ([@Sahaj1207](https://github.com/Sahaj1207)).
MIT: see [LICENSE](LICENSE).
