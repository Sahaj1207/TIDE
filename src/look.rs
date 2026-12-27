//! Quick Look: Space on a file in File Explorer, or on the desktop, shows
//! what's in it, and Space puts it away again. While it's open the arrow
//! keys go to Explorer as ever, and the look follows the choice; with more
//! than one file chosen, Left and Right go through them.
//!
//! The keys come from `keys.rs`, what's chosen from `chosen.rs`, and what's
//! in a file from `sight.rs`, read by the helper. Films and sounds are
//! played here. The window never takes the keyboard.

use crate::bar::Palette;
use crate::chosen::{self, Ask, Found, Item};
use crate::control::Pen;
use crate::dockwin::{self, StageView, WM_MOUSELEAVE};
use crate::glass::{Piece, Sheet, MARGIN};
use crate::helper::{self, What};
use crate::index::{Icon, Pixels, Worker};
use crate::keys::{self, Say};
use crate::kit::{paint, rgba, timespan, Kit};
use crate::preview::{Loader, Preview};
use crate::sight::{self, Sight};
use crate::{elog, info};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Foundation::{Size, TimeSpan, TypedEventHandler};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer, MediaPlayerSurface};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::UI::Composition::*;

pub const CLASS: PCWSTR = w!("TIDE.Look");
const WM_LOOK_GLASS: u32 = WM_APP + 74;
const WM_LOOK_SEEN: u32 = WM_APP + 75;
const WM_LOOK_FACTS: u32 = WM_APP + 76;
const WM_LOOK_ICON: u32 = WM_APP + 77;
const WM_LOOK_FOUND: u32 = WM_APP + 78;
const WM_LOOK_FILM: u32 = WM_APP + 79;

/// What's not read by now is shown as a card with its icon meanwhile.
const WAIT: usize = 1;
const WAIT_MS: u32 = 600;
const WAIT_FILM_MS: u32 = 1000;
/// More of a long text is laid out.
const MORE: usize = 2;
/// A film's time goes on.
const TICK: usize = 3;
const TICK_MS: u32 = 200;

/// Points.
const TITLE: f32 = 42.0;
const RADIUS: f32 = 20.0;
const NARROWEST: f32 = 400.0;
const LOWEST: f32 = 130.0;
/// The most of the screen it takes.
const WIDEST: f32 = 0.74;
const HIGHEST: f32 = 0.82;
const WORDS_W: f32 = 700.0;
const WORDS_PAD: f32 = 26.0;
const WORDS_LOWEST: f32 = 200.0;
const CARD: (f32, f32) = (480.0, 176.0);
const CARD_ICON: f32 = 128.0;
/// Between a PDF's pages.
const GAP: f32 = 10.0;
/// A film's buttons.
const PILL: (f32, f32) = (430.0, 40.0);
/// They go away over a film that's left alone.
const PILL_FOR: Duration = Duration::from_millis(2200);

/// A part of a text laid out at once.
const PART_LINES: usize = 40;
const PART_LETTERS: usize = 2400;

/// A film or a sound being played.
struct Film {
    player: MediaPlayer,
    surface: Option<MediaPlayerSurface>,
    /// 0 x 0: a sound.
    size: (u32, u32),
    /// 100 ns.
    long: i64,
    opened: bool,
    bad: bool,
    ended: bool,
}

/// What's known by now of the file that's looked at.
#[derive(Default)]
struct Now {
    item: Option<Item>,
    sight: Option<Sight>,
    facts: Option<Preview>,
    icon: Option<Pixels>,
    film: Option<Film>,
    /// Waited long enough: show what there is.
    late: bool,
    asked: Option<Instant>,
}

impl Now {
    fn path(&self) -> &str {
        self.item.as_ref().map_or("", |i| &i.path)
    }

    /// Enough of it is known to show it.
    fn ready(&self) -> bool {
        if self.late {
            return true;
        }
        let card = self.facts.is_some() && self.icon.is_some();
        match (&self.sight, &self.film) {
            (_, Some(f)) if f.opened && f.size.0 > 0 => true,
            (_, Some(f)) if f.opened || f.bad => card,
            (_, Some(_)) => false,
            (Some(Sight::Plain | Sight::Cloud), _) => card && !sight::plays(self.path()),
            (Some(_), _) => true,
            (None, _) => false,
        }
    }
}

enum Part {
    Words(IDWriteTextLayout),
    Page(u32),
    Picture,
}

/// A part of what's shown, drawn when it's near the window.
struct Block {
    y: f32,
    h: f32,
    part: Part,
    visual: Option<SpriteVisual>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Title,
    Close,
    Back,
    Next,
    Open,
    Body,
    Play,
    Track,
}

struct Look {
    sheet: Sheet,
    worker: Worker,
    loader: Loader,
    finder: Sender<Ask>,
    /// Over the glass, cut to its shape; and in it, under the title, what's
    /// in the file, that part of it which is scrolled, and a film's buttons.
    frame: ContainerVisual,
    shape: CompositionRoundedRectangleGeometry,
    body: ContainerVisual,
    ground_brush: CompositionColorBrush,
    moving: ContainerVisual,
    screen: SpriteVisual,
    bar: SpriteVisual,
    over: SpriteVisual,

    /// The list it's about, and its window.
    list: HWND,
    front: HWND,
    items: Vec<Item>,
    at: usize,
    on: bool,
    now: Now,
    /// Counts what's looked at, so that an old film's messages are known.
    turn: usize,
    blocks: Vec<Block>,
    /// Text not laid out yet.
    rest: VecDeque<String>,
    code: bool,
    /// px: the content's width, what's seen of it, all of it, and how far
    /// it's scrolled.
    wide: f32,
    view: f32,
    tall: f32,
    scroll: f32,
    card: bool,
    piece: Piece,
    nudge: (i32, i32),
    drag: Option<(i32, i32)>,
    seeking: bool,
    hot: Option<Hit>,
    down: Option<Hit>,
    tracking: bool,
    touched: Instant,
    pill_shown: bool,
}

thread_local! {
    static LOOK: RefCell<Option<Look>> = RefCell::new(None);
}

fn with<R>(f: impl FnOnce(&mut Look) -> R) -> Option<R> {
    LOOK.with(|c| c.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn start(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) -> Result<()> {
    let mut sheet = Sheet::new(kit, CLASS, w!("Quick Look"), Some(look_proc), "quick look", WM_LOOK_GLASS, palette, stage)?;
    sheet.focus = false;
    unsafe {
        let ex = GetWindowLongW(sheet.hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(sheet.hwnd, GWL_EXSTYLE, (ex | WS_EX_NOACTIVATE.0) as i32);
    }
    let c = &kit.compositor;
    let frame = sheet.layer()?;
    let shape = c.CreateRoundedRectangleGeometry()?;
    frame.SetClip(&c.CreateGeometricClipWithGeometry(&shape)?)?;
    let body = c.CreateContainerVisual()?;
    body.SetClip(&c.CreateInsetClip()?)?;
    let ground_brush = c.CreateColorBrush()?;
    let ground = c.CreateSpriteVisual()?;
    ground.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
    ground.SetBrush(&ground_brush)?;
    let moving = c.CreateContainerVisual()?;
    let screen = c.CreateSpriteVisual()?;
    let bar = c.CreateSpriteVisual()?;
    let over = c.CreateSpriteVisual()?;
    for v in [&bar, &over] {
        v.SetOpacity(0.0)?;
    }
    body.Children()?.InsertAtTop(&ground)?;
    body.Children()?.InsertAtTop(&screen)?;
    body.Children()?.InsertAtTop(&moving)?;
    body.Children()?.InsertAtTop(&bar)?;
    frame.Children()?.InsertAtTop(&body)?;
    frame.Children()?.InsertAtTop(&over)?;
    let hwnd = sheet.hwnd;
    let look = Look {
        worker: Worker::icons_only(hwnd, WM_LOOK_ICON),
        loader: Loader::start(hwnd, WM_LOOK_FACTS, true),
        finder: chosen::start(hwnd, WM_LOOK_FOUND),
        sheet,
        frame,
        shape,
        body,
        ground_brush,
        moving,
        screen,
        bar,
        over,
        list: HWND(0),
        front: HWND(0),
        items: Vec::new(),
        at: 0,
        on: false,
        now: Now::default(),
        turn: 0,
        blocks: Vec::new(),
        rest: VecDeque::new(),
        code: false,
        wide: 0.0,
        view: 0.0,
        tall: 0.0,
        scroll: 0.0,
        card: false,
        piece: Piece { x: 0.0, y: 0.0, w: 0.0, h: 0.0, r: 0.0 },
        nudge: (0, 0),
        drag: None,
        seeking: false,
        hot: None,
        down: None,
        tracking: false,
        touched: Instant::now(),
        pill_shown: false,
    };
    LOOK.with(|l| *l.borrow_mut() = Some(look));
    Ok(())
}

pub fn set_liquid(on: bool) {
    with(|l| l.sheet.set_liquid(on));
}

pub fn set_palette(palette: Palette) {
    with(|l| {
        l.sheet.set_palette(palette);
        if l.on && l.sheet.open {
            l.present();
        }
    });
}

pub fn is_open() -> bool {
    with(|l| l.on).unwrap_or(false)
}

/// A key was pressed. `list`: the list of files it was pressed in. On the
/// stage (`tide --look`) it's which of my own files to look at, or -1 for
/// all of them.
pub fn say(what: Say, list: isize) {
    match what {
        Say::Look if crate::on_stage() => pretend(list),
        Say::Look => {
            with(|l| l.finder.send(Ask::Look(list)));
        }
        Say::LookClose => close(),
        Say::LookNext => turn(true),
        Say::LookBack => turn(false),
        Say::Follow => {
            with(|l| l.on.then(|| l.finder.send(Ask::Again)));
        }
        _ => {}
    }
}

/// On the stage: made-up files only, from the folder named for it.
fn pretend(n: isize) {
    let Some(dir) = std::env::var_os("TIDE_STAGE_LOOK") else { return };
    let mut all: Vec<Item> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| Item { path: e.path().to_string_lossy().into_owned(), name: e.file_name().to_string_lossy().into_owned(), real: true }).collect())
        .unwrap_or_default();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    let items = if n < 0 { all } else { all.into_iter().nth(n as usize).into_iter().collect() };
    found(Found { list: HWND(0), items: Some(items) });
}

/// Another window came to the front: it's no longer about these files.
pub fn front_changed(front: HWND) {
    let away = with(|l| l.on && l.sheet.stage.is_none() && front.0 != 0 && front != l.front && front != l.sheet.hwnd).unwrap_or(false);
    if away {
        close();
    }
}

/// What's chosen in the list, now or anew.
fn found(f: Found) {
    let Some(items) = f.items else {
        if with(|l| l.on && l.list == f.list).unwrap_or(false) {
            close();
        }
        return;
    };
    // Nothing chosen: nothing to show; what's shown already stays.
    if items.is_empty() {
        if !is_open() {
            with(|l| l.finder.send(Ask::Stop));
        }
        return;
    }
    let many = items.len();
    with(|l| {
        let same = l.on && l.items.get(l.at).is_some_and(|i| Some(i) == items.first() || items.contains(i) && l.items.len() > 1);
        if !l.on {
            l.on = true;
            // The reader stays ready for the next page or file.
            helper::hold(helper::Holder::Look, true);
            l.nudge = (0, 0);
            l.list = f.list;
            l.front = unsafe { GetAncestor(f.list, GA_ROOT) };
            l.touched = Instant::now();
        }
        let was = l.items.get(l.at).cloned();
        l.items = items;
        l.at = was.and_then(|w| l.items.iter().position(|i| *i == w)).unwrap_or(0);
        if same {
            l.draw();
        } else {
            l.begin();
        }
    });
    keys::looking(many);
}

/// What happened, on the stage, for its tests.
fn note(what: impl FnOnce() -> String) {
    if crate::on_stage() {
        info!("quick look: {}", what());
    }
}

/// The next of several files, or the one before.
fn turn(forward: bool) {
    with(|l| {
        let n = l.items.len();
        if !l.on || n < 2 {
            return;
        }
        l.at = (l.at + if forward { 1 } else { n - 1 }) % n;
        l.begin();
    });
}

pub fn close() {
    with(|l| {
        if !l.on {
            return;
        }
        l.on = false;
        note(|| "closed".into());
        helper::hold(helper::Holder::Look, false);
        let _ = l.finder.send(Ask::Stop);
        l.stop_film();
        for t in [WAIT, MORE, TICK] {
            unsafe { KillTimer(l.sheet.hwnd, t) };
        }
        if l.drag.take().is_some() || l.seeking {
            l.seeking = false;
            unsafe { ReleaseCapture() };
        }
        l.sheet.hide();
    });
    keys::looking(0);
}

/// Open the file in its app.
fn open() {
    let what = with(|l| l.items.get(l.at).filter(|i| l.on && i.real).map(|i| i.path.clone())).flatten();
    if let Some(path) = what {
        close();
        crate::launch(path);
    }
}

/// How big content of `w` x `h` is shown in `room`, both px, never bigger
/// than it is.
fn fit(w: u32, h: u32, room: (f32, f32)) -> (f32, f32) {
    let k = (room.0 / w.max(1) as f32).min(room.1 / h.max(1) as f32).min(1.0);
    ((w as f32 * k).round().max(1.0), (h as f32 * k).round().max(1.0))
}

/// A text in parts of whole lines, none too long.
fn parts(text: &str) -> VecDeque<String> {
    let mut out = VecDeque::new();
    let (mut part, mut lines) = (String::new(), 0);
    for line in text.lines() {
        // One endless line (data, mostly) is cut where it must be.
        let mut left = line;
        while left.len() > PART_LETTERS * 2 {
            let mut at = PART_LETTERS;
            while !left.is_char_boundary(at) {
                at += 1;
            }
            if lines > 0 {
                out.push_back(std::mem::take(&mut part));
                lines = 0;
            }
            out.push_back(left[..at].to_string());
            left = &left[at..];
        }
        if lines == PART_LINES || lines > 0 && part.len() + left.len() > PART_LETTERS {
            out.push_back(std::mem::take(&mut part));
            lines = 0;
        }
        if lines > 0 {
            part.push('\n');
        }
        part.push_str(left);
        lines += 1;
    }
    if lines > 0 || out.is_empty() {
        out.push_back(part);
    }
    out
}

/// A length of time as players show it: 0:07, 12:30, 1:02:03.
fn clock(t: i64) -> String {
    let s = t.max(0) / 10_000_000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// How far it can be scrolled to.
fn scrolled(to: f32, tall: f32, view: f32) -> f32 {
    to.clamp(0.0, (tall - view).max(0.0)).round()
}

impl Look {
    /// Read the chosen file; what's shown stays until enough of it is in.
    fn begin(&mut self) {
        let Some(item) = self.items.get(self.at).cloned() else { return };
        note(|| format!("file {} of {}", self.at + 1, self.items.len()));
        self.stop_film();
        self.turn += 1;
        let path = item.path.clone();
        let real = item.real;
        self.now = Now { item: Some(item), asked: Some(Instant::now()), ..Default::default() };
        let hwnd = self.sheet.hwnd;
        self.loader.request(&path, std::path::Path::new(&path).is_dir());
        let (_, s) = self.display();
        self.worker.icon(Icon::File(path.clone()), (CARD_ICON * s).round() as u32);
        let mut wait = WAIT_MS;
        if real && sight::plays(&path) && !sight::in_the_cloud(&path) {
            wait = WAIT_FILM_MS;
            film(path, hwnd, self.turn);
        } else if real {
            helper::ask(What::Look { path, page: 0, room: self.room() }, hwnd, WM_LOOK_SEEN);
        } else {
            self.now.sight = Some(Sight::Plain);
        }
        unsafe { SetTimer(hwnd, WAIT, wait, None) };
    }

    fn stop_film(&mut self) {
        if let Some(f) = self.now.film.take() {
            let _ = f.player.Pause();
            let _ = self.screen.SetBrush(None);
            drop(f.surface);
            // Closing one takes a moment.
            std::thread::spawn(move || {
                let _ = f.player.Close();
            });
        }
        unsafe { KillTimer(self.sheet.hwnd, TICK) };
        let _ = self.over.SetOpacity(0.0);
        self.pill_shown = false;
    }

    /// The display it's on, and px per point.
    fn display(&self) -> (RECT, f32) {
        match &self.sheet.stage {
            Some(st) => (st.area, dockwin::main_display().1),
            None if self.front.0 != 0 => {
                let (r, _, s) = dockwin::monitor_rects(unsafe { MonitorFromWindow(self.front, MONITOR_DEFAULTTONEAREST) });
                (r, s)
            }
            None => dockwin::main_display(),
        }
    }

    /// The most there is for a file's content, px.
    fn room(&self) -> (u32, u32) {
        let (r, s) = self.display();
        (((r.right - r.left) as f32 * WIDEST) as u32, ((r.bottom - r.top) as f32 * HIGHEST - TITLE * s) as u32)
    }

    /// Something of the file came in: show it once there's enough.
    fn update(&mut self) {
        if self.on && self.now.ready() {
            unsafe { KillTimer(self.sheet.hwnd, WAIT) };
            self.present();
        }
    }

    fn present(&mut self) {
        if let Err(e) = self.lay() {
            return elog!("quick look: {}", e.message());
        }
        self.draw();
        if self.sheet.open {
            self.sheet.moved();
        } else {
            self.sheet.show();
        }
        if let Some(t) = self.now.asked.take() {
            info!("quick look: up {:.0} ms after the key", t.elapsed().as_secs_f32() * 1000.0);
        }
    }

    /// Everything's size and place, for what there is to show.
    fn lay(&mut self) -> Result<()> {
        let (area, s) = self.display();
        let room = self.room();
        let room = (room.0 as f32, room.1 as f32);
        for b in self.blocks.drain(..) {
            if let Some(v) = b.visual {
                self.moving.Children()?.Remove(&v)?;
            }
        }
        self.rest.clear();
        self.scroll = 0.0;
        self.moving.StopAnimation(&HSTRING::from("Offset.Y"))?;
        self.moving.SetOffset(Vector3::default())?;
        self.screen.SetBrush(None)?;
        self.bar.SetOpacity(0.0)?;
        unsafe { KillTimer(self.sheet.hwnd, MORE) };
        self.card = false;
        let dark = self.sheet.palette.dark;
        let mut ground = (0, 0, 0, 0);
        // What it's to be, w x h px, and at least.
        let mut size = (0.0, 0.0);
        let mut least = (NARROWEST * s, LOWEST * s);
        let film = self.now.film.as_ref().filter(|f| f.opened && f.size.0 > 0).map(|f| f.size);
        if let Some((w, h)) = film {
            size = fit(w, h, room);
            ground = (255, 0, 0, 0);
        } else {
            match self.now.sight.as_ref().filter(|_| self.now.film.is_none()) {
                Some(Sight::Picture { w, h, .. }) => {
                    size = fit(*w, *h, room);
                    if size.0 < least.0 {
                        // A small one has some room around it.
                        least.1 = least.1.max(size.1 + 28.0 * s);
                    }
                    self.blocks.push(Block { y: 0.0, h: size.1, part: Part::Picture, visual: None });
                }
                Some(Sight::Page { w, pages, .. }) => {
                    ground = if dark { (255, 44, 44, 46) } else { (255, 209, 209, 214) };
                    size.0 = *w as f32;
                    let mut y = 0.0;
                    for (i, tall) in pages.iter().enumerate() {
                        let h = (tall * size.0).round();
                        self.blocks.push(Block { y, h, part: Part::Page(i as u32), visual: None });
                        y += h + (GAP * s).round();
                    }
                    size.1 = y - (GAP * s).round();
                }
                Some(Sight::Words { text, code }) => {
                    ground = if dark { (236, 30, 30, 32) } else { (244, 255, 255, 255) };
                    self.code = *code;
                    self.rest = parts(text);
                    size.0 = (WORDS_W * s).round().min(room.0);
                    least.1 = WORDS_LOWEST * s;
                }
                _ => {
                    self.card = true;
                    size = (CARD.0 * s, CARD.1 * s);
                    if self.now.film.as_ref().is_some_and(|f| f.opened && !f.bad) {
                        size.1 += (PILL.1 + 14.0) * s;
                    }
                }
            }
        }
        self.wide = size.0;
        self.tall = size.1;
        if !self.rest.is_empty() {
            // Enough of the text to fill it; the rest follows.
            self.tall = 2.0 * (WORDS_PAD * 0.7 * s).round();
            while self.tall < room.1 && !self.rest.is_empty() {
                self.lay_words()?;
            }
            if !self.rest.is_empty() {
                unsafe { SetTimer(self.sheet.hwnd, MORE, 12, None) };
            }
        }
        let w = self.wide.max(least.0).round();
        self.view = self.tall.min(room.1).max(least.1).round();
        let title = (TITLE * s).round();
        let h = self.view + title;
        let m = (MARGIN * s).round();
        let left = area.left + self.nudge.0 + ((area.right - area.left) as f32 / 2.0 - w / 2.0) as i32 - m as i32;
        let top = area.top + self.nudge.1 + ((area.bottom - area.top) as f32 / 2.0 - h / 2.0) as i32 - m as i32;
        let window = RECT { left, top, right: left + (w + 2.0 * m) as i32, bottom: top + (h + 2.0 * m) as i32 };
        self.piece = Piece { x: m, y: m, w, h, r: RADIUS * s };
        self.sheet.lay(window, s, vec![self.piece])?;

        self.frame.SetOffset(Vector3 { X: m, Y: m, Z: 0.0 })?;
        self.frame.SetSize(Vector2 { X: w, Y: h })?;
        self.shape.SetSize(Vector2 { X: w, Y: h })?;
        self.shape.SetCornerRadius(Vector2 { X: RADIUS * s, Y: RADIUS * s })?;
        self.body.SetOffset(Vector3 { X: 0.0, Y: title, Z: 0.0 })?;
        self.body.SetSize(Vector2 { X: w, Y: self.view })?;
        self.ground_brush.SetColor(windows::UI::Color { A: ground.0, R: ground.1, G: ground.2, B: ground.3 })?;
        self.moving.SetSize(Vector2 { X: w, Y: self.view })?;
        if film.is_some() {
            self.show_film(size, w)?;
        }
        self.pill()?;
        self.fill()?;
        self.show_bar()
    }

    /// Lay out the next part of a text.
    fn lay_words(&mut self) -> Result<()> {
        let Some(text) = self.rest.pop_front() else { return Ok(()) };
        let s = self.sheet_scale();
        let pad = (WORDS_PAD * s).round();
        let kit = &self.sheet.kit;
        let f = if self.code { kit.format_in(w!("Cascadia Mono"), 12.0 * s, DWRITE_FONT_WEIGHT_NORMAL)? } else { kit.format(13.5 * s, DWRITE_FONT_WEIGHT_NORMAL)? };
        unsafe {
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            f.SetTrimming(&DWRITE_TRIMMING::default(), None)?;
        }
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        let layout = unsafe {
            let l = kit.dwrite.CreateTextLayout(&units, &f, self.wide - 2.0 * pad, 1.0e6)?;
            l.GetMetrics(&mut m)?;
            l
        };
        let h = m.height.ceil();
        // The space under the last part is counted already.
        let y = self.tall - (WORDS_PAD * 0.7 * s).round();
        self.blocks.push(Block { y, h, part: Part::Words(layout), visual: None });
        self.tall += h;
        Ok(())
    }

    /// px per point, also before it's laid out.
    fn sheet_scale(&self) -> f32 {
        self.display().1
    }

    /// Lay out some more of a long text, without holding anything up.
    fn more(&mut self) {
        let t = Instant::now();
        while !self.rest.is_empty() && t.elapsed() < Duration::from_millis(6) {
            if let Err(e) = self.lay_words() {
                elog!("quick look: {}", e.message());
                self.rest.clear();
            }
        }
        if self.rest.is_empty() {
            unsafe { KillTimer(self.sheet.hwnd, MORE) };
        }
    }

    /// A picture that fills whatever it's put on.
    fn brush(&self, w: u32, h: u32, bgra: &[u8]) -> Result<CompositionSurfaceBrush> {
        let kit = &self.sheet.kit;
        let surface = kit.surface(w as f32, h as f32)?;
        paint(&surface, |dc| unsafe {
            let what = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
            let b = dc.CreateBitmap2(D2D_SIZE_U { width: w, height: h }, Some(bgra.as_ptr() as *const _), w * 4, &what)?;
            dc.DrawBitmap2(&b, None, 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None);
            Ok(())
        })?;
        let b = kit.picture(&surface)?;
        b.SetStretch(CompositionStretch::Fill)?;
        Ok(b)
    }

    /// Draw the parts near what's seen, and let go of those far away.
    fn fill(&mut self) -> Result<()> {
        let c = self.sheet.kit.compositor.clone();
        let s = self.sheet_scale();
        let (top, bottom) = (self.scroll - self.view, self.scroll + 2.0 * self.view);
        let left = ((self.piece.w - self.wide) / 2.0).round();
        let ink = if self.sheet.palette.dark { rgba(1.0, 1.0, 1.0, 0.88) } else { rgba(0.0, 0.0, 0.0, 0.86) };
        for i in 0..self.blocks.len() {
            let b = &self.blocks[i];
            let (y, h) = (b.y, b.h);
            if b.visual.is_some() {
                if y + h < top - self.view || y > bottom + self.view {
                    if let Some(v) = self.blocks[i].visual.take() {
                        self.moving.Children()?.Remove(&v)?;
                    }
                }
                continue;
            }
            if y + h < top || y > bottom {
                continue;
            }
            let v = c.CreateSpriteVisual()?;
            let mut at = (left, y);
            match &b.part {
                Part::Picture => {
                    if let Some(Sight::Picture { w, h: ph, bgra }) = &self.now.sight {
                        v.SetBrush(&self.brush(*w, *ph, bgra)?)?;
                    }
                    at.1 = ((self.view - h) / 2.0).max(0.0).round();
                    v.SetSize(Vector2 { X: self.wide, Y: h })?;
                }
                Part::Page(n) => {
                    v.SetBrush(&c.CreateColorBrushWithColor(windows::UI::Color { A: 255, R: 255, G: 255, B: 255 })?)?;
                    v.SetSize(Vector2 { X: self.wide, Y: h })?;
                    match &self.now.sight {
                        Some(Sight::Page { n: first, w, h: ph, bgra, .. }) if first == n => v.SetBrush(&self.brush(*w, *ph, bgra)?)?,
                        _ => helper::ask(What::Look { path: self.now.path().to_string(), page: *n, room: self.room() }, self.sheet.hwnd, WM_LOOK_SEEN),
                    }
                }
                Part::Words(l) => {
                    let pad = (WORDS_PAD * s).round();
                    let surface = self.sheet.kit.surface(self.wide, h)?;
                    paint(&surface, |dc| unsafe {
                        let ink = dc.CreateSolidColorBrush(&ink, None)?;
                        dc.DrawTextLayout(D2D_POINT_2F { x: pad, y: 0.0 }, l, &ink, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                        Ok(())
                    })?;
                    v.SetBrush(&self.sheet.kit.picture(&surface)?)?;
                    v.SetSize(Vector2 { X: self.wide, Y: h })?;
                }
            }
            v.SetOffset(Vector3 { X: at.0, Y: at.1, Z: 0.0 })?;
            self.moving.Children()?.InsertAtTop(&v)?;
            self.blocks[i].visual = Some(v);
        }
        Ok(())
    }

    /// Something was read: the file's content, or another of its pages.
    fn seen(&mut self, s: helper::Seen) {
        if !self.on || s.path != self.now.path() {
            return;
        }
        if s.page == 0 && self.now.sight.is_none() {
            self.now.sight = Some(s.sight);
            return self.update();
        }
        let Sight::Page { n, w, h, bgra, .. } = s.sight else { return };
        let at = self.blocks.iter().find(|b| matches!(b.part, Part::Page(p) if p == n)).and_then(|b| b.visual.clone());
        if let Some(v) = at {
            if let Err(e) = self.brush(w, h, &bgra).and_then(|b| v.SetBrush(&b)) {
                elog!("quick look: {}", e.message());
            }
        }
    }

    fn wheel(&mut self, turned: f32) {
        if self.tall <= self.view {
            return;
        }
        let to = scrolled(self.scroll - turned * 100.0 * self.sheet.scale, self.tall, self.view);
        if to == self.scroll {
            return;
        }
        self.scroll = to;
        note(|| format!("scrolled to {to} of {}", self.tall - self.view));
        if let Err(e) = self.go().and_then(|_| self.fill()).and_then(|_| self.show_bar()) {
            elog!("quick look: {}", e.message());
        }
    }

    fn go(&self) -> Result<()> {
        let a = self.sheet.kit.compositor.CreateScalarKeyFrameAnimation()?;
        let ease = self.sheet.kit.compositor.CreateCubicBezierEasingFunction(Vector2 { X: 0.2, Y: 0.8 }, Vector2 { X: 0.3, Y: 1.0 })?;
        a.InsertKeyFrameWithEasingFunction(1.0, -self.scroll, &ease)?;
        a.SetDuration(timespan(if crate::prefs::get().motion == 2 { 1.0 } else { 170.0 }))?;
        self.moving.StartAnimation(&HSTRING::from("Offset.Y"), &a)
    }

    /// Where it's scrolled to, for a moment, as a Mac shows it.
    fn show_bar(&self) -> Result<()> {
        if self.tall <= self.view + 1.0 {
            return self.bar.SetOpacity(0.0);
        }
        let s = self.sheet.scale;
        let (edge, thick) = (3.0 * s, 6.0 * s);
        // Clear of the glass's round corner at the bottom.
        let room = self.view - edge - RADIUS * 0.6 * s;
        let h = (room * self.view / self.tall).max(28.0 * s);
        let y = edge + (room - h) * self.scroll / (self.tall - self.view);
        let surface = self.sheet.kit.surface(thick, h)?;
        let dark = self.sheet.palette.dark;
        paint(&surface, |dc| unsafe {
            let b = dc.CreateSolidColorBrush(&if dark { rgba(1.0, 1.0, 1.0, 0.45) } else { rgba(0.0, 0.0, 0.0, 0.4) }, None)?;
            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: 0.0, top: 0.0, right: thick, bottom: h.floor() }, radiusX: thick / 2.0, radiusY: thick / 2.0 }, &b);
            Ok(())
        })?;
        self.bar.SetBrush(&self.sheet.kit.picture(&surface)?)?;
        self.bar.SetSize(Vector2 { X: thick, Y: h })?;
        self.bar.SetOffset(Vector3 { X: self.piece.w - thick - edge, Y: y.round(), Z: 0.0 })?;
        let a = self.sheet.kit.compositor.CreateScalarKeyFrameAnimation()?;
        for (t, v) in [(0.0, 1.0), (0.75, 1.0), (1.0, 0.0)] {
            a.InsertKeyFrame(t, v)?;
        }
        a.SetDuration(timespan(1400.0))?;
        self.bar.StartAnimation(&HSTRING::from("Opacity"), &a)
    }

    // ---- films and sounds ----

    fn film_said(&mut self, turn: usize, what: FilmSaid) {
        if !self.on || turn != self.turn {
            if let FilmSaid::Here(p) = what {
                let _ = p.Close();
            }
            return;
        }
        match what {
            FilmSaid::Here(player) => self.now.film = Some(Film { player, surface: None, size: (0, 0), long: 0, opened: false, bad: false, ended: false }),
            FilmSaid::None => {
                self.now.sight = Some(Sight::Plain);
                // No player at all: the card, without its buttons.
                self.now.late = true;
                self.update();
            }
            FilmSaid::Opened => {
                let Some(f) = self.now.film.as_mut() else { return };
                if let Ok(p) = f.player.PlaybackSession() {
                    f.size = (p.NaturalVideoWidth().unwrap_or(0), p.NaturalVideoHeight().unwrap_or(0));
                    f.long = p.NaturalDuration().map_or(0, |t| t.Duration);
                }
                f.opened = true;
                let _ = f.player.Play();
                unsafe { SetTimer(self.sheet.hwnd, TICK, TICK_MS, None) };
                self.touched = Instant::now();
                self.update();
            }
            FilmSaid::Failed => {
                if let Some(f) = self.now.film.as_mut() {
                    f.bad = true;
                }
                self.update();
            }
            FilmSaid::Ended => {
                if let Some(f) = self.now.film.as_mut() {
                    f.ended = true;
                }
                self.touched = Instant::now();
                self.tick();
            }
        }
    }

    fn show_film(&mut self, size: (f32, f32), w: f32) -> Result<()> {
        let c = self.sheet.kit.compositor.clone();
        let view = self.view;
        let Some(f) = self.now.film.as_mut() else { return Ok(()) };
        if f.surface.is_none() {
            f.player.SetSurfaceSize(Size { Width: size.0, Height: size.1 })?;
            f.surface = Some(f.player.GetSurface(&c)?);
        }
        if let Some(sf) = &f.surface {
            let b = c.CreateSurfaceBrushWithSurface(&sf.CompositionSurface()?)?;
            b.SetStretch(CompositionStretch::Fill)?;
            self.screen.SetBrush(&b)?;
            self.screen.SetSize(Vector2 { X: size.0, Y: size.1 })?;
            self.screen.SetOffset(Vector3 { X: ((w - size.0) / 2.0).round(), Y: ((view - size.1) / 2.0).round(), Z: 0.0 })?;
        }
        Ok(())
    }

    /// The buttons' place in the piece, px.
    fn pill_rect(&self) -> D2D_RECT_F {
        let s = self.sheet.scale;
        let w = (PILL.0 * s).min(self.piece.w - 32.0 * s).round();
        let h = (PILL.1 * s).round();
        let (x, y) = (((self.piece.w - w) / 2.0).round(), self.piece.h - h - (14.0 * s).round());
        D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
    }

    /// How far along the line x px (in the piece) is.
    fn track(&self) -> (f32, f32) {
        let r = self.pill_rect();
        let s = self.sheet.scale;
        (r.left + 92.0 * s, r.right - 62.0 * s)
    }

    fn film_on(&self) -> bool {
        self.on && self.now.film.as_ref().is_some_and(|f| f.opened && !f.bad)
    }

    fn playing(&self) -> bool {
        self.now.film.as_ref().and_then(|f| f.player.PlaybackSession().ok()?.PlaybackState().ok()).is_some_and(|p| p == MediaPlaybackState::Playing)
    }

    /// Time goes on; and buttons nobody uses go away from over a film.
    fn tick(&mut self) {
        if !self.film_on() {
            return;
        }
        if let Err(e) = self.pill() {
            elog!("quick look: {}", e.message());
        }
    }

    fn pill(&mut self) -> Result<()> {
        if !self.film_on() {
            self.pill_shown = false;
            self.over.StopAnimation(&HSTRING::from("Opacity"))?;
            return self.over.SetOpacity(0.0);
        }
        let playing = self.playing();
        let wanted = self.card || !playing || self.touched.elapsed() < PILL_FOR || self.seeking || matches!(self.hot, Some(Hit::Play | Hit::Track));
        if wanted != self.pill_shown {
            self.pill_shown = wanted;
            let a = self.sheet.kit.compositor.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrame(1.0, if wanted { 1.0 } else { 0.0 })?;
            a.SetDuration(timespan(180.0))?;
            self.over.StartAnimation(&HSTRING::from("Opacity"), &a)?;
        }
        if !wanted {
            return Ok(());
        }
        let Some(f) = &self.now.film else { return Ok(()) };
        let at = f.player.PlaybackSession().and_then(|p| p.Position()).map_or(0, |t| t.Duration);
        let s = self.sheet.scale;
        let r = self.pill_rect();
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let (a, b) = self.track();
        let (a, b) = (a - r.left, b - r.left);
        let kit = &self.sheet.kit;
        let small = kit.format(11.5 * s, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let (gone, gone_w) = kit.text(&clock(at), &small, 60.0 * s, h)?;
        let (left, _) = kit.text(&format!("-{}", clock((f.long - at).max(0))), &small, 60.0 * s, h)?;
        let part = if f.long > 0 { (at as f32 / f.long as f32).clamp(0.0, 1.0) } else { 0.0 };
        let surface = kit.surface(w, h)?;
        let on_card = self.card;
        let dark = self.sheet.palette.dark || !on_card;
        paint(&surface, |dc| unsafe {
            let base = if !on_card { rgba(0.08, 0.08, 0.09, 0.72) } else if dark { rgba(1.0, 1.0, 1.0, 0.10) } else { rgba(0.0, 0.0, 0.0, 0.07) };
            let back = dc.CreateSolidColorBrush(&base, None)?;
            let white = if dark { 1.0 } else { 0.0 };
            let ink = dc.CreateSolidColorBrush(&rgba(white, white, white, 0.92), None)?;
            let faint = dc.CreateSolidColorBrush(&rgba(white, white, white, 0.26), None)?;
            let round = |x0: f32, y0: f32, x1: f32, y1: f32, r: f32| D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x0, top: y0, right: x1, bottom: y1 }, radiusX: r, radiusY: r };
            dc.FillRoundedRectangle(&round(0.0, 0.0, w, h, h / 2.0), &back);
            let p = Pen { dc, s, x: 0.0, y: 0.0 };
            let (cx, cy) = (25.0, h / s / 2.0);
            if playing {
                p.round(cx - 5.5, cy - 7.0, 4.0, 14.0, 1.2, &ink);
                p.round(cx + 1.5, cy - 7.0, 4.0, 14.0, 1.2, &ink);
            } else {
                p.shape(&[(cx - 4.5, cy - 7.0), (cx - 4.5, cy + 7.0), (cx + 7.5, cy)], &ink)?;
            }
            dc.DrawTextLayout(D2D_POINT_2F { x: a - 10.0 * s - gone_w, y: 0.0 }, &gone, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE);
            dc.DrawTextLayout(D2D_POINT_2F { x: b + 10.0 * s, y: 0.0 }, &left, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE);
            let (t, y) = (4.0 * s, h / 2.0);
            dc.FillRoundedRectangle(&round(a, y - t / 2.0, b, y + t / 2.0, t / 2.0), &faint);
            let x = a + (b - a) * part;
            dc.FillRoundedRectangle(&round(a, y - t / 2.0, x.max(a + t), y + t / 2.0, t / 2.0), &ink);
            dc.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: 6.0 * s, radiusY: 6.0 * s }, &ink);
            Ok(())
        })?;
        self.over.SetBrush(&kit.picture(&surface)?)?;
        self.over.SetSize(Vector2 { X: w, Y: h })?;
        self.over.SetOffset(Vector3 { X: r.left, Y: r.top, Z: 0.0 })
    }

    fn play_or_pause(&mut self) {
        let playing = self.playing();
        note(|| if playing { "pause" } else { "play" }.into());
        if let Some(f) = self.now.film.as_mut() {
            if playing {
                let _ = f.player.Pause();
            } else {
                if std::mem::take(&mut f.ended) {
                    let _ = f.player.PlaybackSession().and_then(|p| p.SetPosition(TimeSpan { Duration: 0 }));
                }
                let _ = f.player.Play();
            }
        }
        self.touched = Instant::now();
    }

    fn seek(&mut self, x: f32) {
        let (a, b) = self.track();
        let part = ((x - a) / (b - a).max(1.0)).clamp(0.0, 1.0);
        note(|| format!("seek to {:.0}%", part * 100.0));
        if let Some(f) = self.now.film.as_mut() {
            f.ended = false;
            let _ = f.player.PlaybackSession().and_then(|p| p.SetPosition(TimeSpan { Duration: (f.long as f64 * part as f64) as i64 }));
        }
        self.tick();
    }

    // ---- the window ----

    /// The "Open" button in the piece, px, and what's on it.
    fn open_button(&self) -> Option<(D2D_RECT_F, String)> {
        self.now.item.as_ref().filter(|i| i.real)?;
        let s = self.sheet.scale;
        let words = match self.now.facts.as_ref().and_then(|f| f.app.as_ref()) {
            Some(app) => format!("Open with {app}"),
            None => "Open".into(),
        };
        let f = self.sheet.kit.format(12.0 * s, DWRITE_FONT_WEIGHT_MEDIUM).ok()?;
        let (_, wide) = self.sheet.kit.text(&words, &f, 400.0 * s, 24.0 * s).ok()?;
        // A little over: words cut by a hair end in three dots.
        let (w, h) = ((wide.min(230.0 * s) + 24.0 * s).ceil(), (24.0 * s).round());
        let (x, y) = (self.piece.w - w - (10.0 * s).round(), ((TITLE * s - h) / 2.0).round());
        Some((D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, words))
    }

    /// What's at x, y px in the window.
    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let (x, y) = (x - self.piece.x, y - self.piece.y);
        if x < 0.0 || y < 0.0 || x >= self.piece.w || y >= self.piece.h {
            return None;
        }
        let s = self.sheet.scale;
        if y >= (TITLE * s).round() {
            if self.film_on() {
                let r = self.pill_rect();
                if x >= r.left && x < r.right && y >= r.top && y < r.bottom {
                    let (a, b) = self.track();
                    return Some(if x > a - 8.0 * s && x < b + 8.0 * s { Hit::Track } else { Hit::Play });
                }
            }
            return Some(Hit::Body);
        }
        if x < 36.0 * s {
            return Some(Hit::Close);
        }
        if self.items.len() > 1 {
            if x < 64.0 * s {
                return Some(Hit::Back);
            }
            if x < 92.0 * s {
                return Some(Hit::Next);
            }
        }
        if let Some((r, _)) = self.open_button() {
            if x >= r.left && x < r.right && y >= r.top && y < r.bottom {
                return Some(Hit::Open);
            }
        }
        Some(Hit::Title)
    }

    fn draw(&self) {
        if let Err(e) = self.put() {
            elog!("quick look: {}", e.message());
        }
    }

    /// The title, and the card if that's what there is.
    fn put(&self) -> Result<()> {
        let (s, p) = (self.sheet.scale, self.piece);
        let kit = &self.sheet.kit;
        let palette = self.sheet.palette;
        let many = self.items.len() > 1;
        let name = self.now.item.as_ref().map_or("", |i| i.name.as_str());
        let count = if many { format!("{} of {}", self.at + 1, self.items.len()) } else { String::new() };
        let button = self.open_button();
        let bold = kit.format(13.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let plain = kit.format(12.0 * s, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let title = TITLE * s;
        let from = if many { 98.0 } else { 42.0 } * s;
        let to = button.as_ref().map_or(p.w - 14.0 * s, |b| b.0.left - 12.0 * s);
        let (count_l, count_w) = kit.text(&count, &plain, 120.0 * s, title)?;
        let after = if many { count_w + 10.0 * s } else { 0.0 };
        let (name_l, name_w) = kit.text(name, &bold, (to - from - after).max(1.0), title)?;
        let name_w = name_w.min((to - from - after).max(1.0));
        let open = match &button {
            Some((r, words)) => Some((*r, kit.text(words, &plain, r.right - r.left - 20.0 * s, r.bottom - r.top)?.0)),
            None => None,
        };
        let shade = |hot: bool, on: f32, off: f32| {
            let a = if hot { on } else { off };
            if palette.dark { rgba(1.0, 1.0, 1.0, a) } else { rgba(0.0, 0.0, 0.0, a * 0.7) }
        };
        let card = if self.card { Some(self.card_words()?) } else { None };
        self.sheet.draw(|dc| unsafe {
            dc.SetTransform(&{
                let mut t = windows::Foundation::Numerics::Matrix3x2::default();
                dc.GetTransform(&mut t);
                t.M31 += p.x;
                t.M32 += p.y;
                t
            });
            let ink = dc.CreateSolidColorBrush(&palette.label, None)?;
            let soft = dc.CreateSolidColorBrush(&palette.secondary, None)?;
            let pen = Pen { dc, s, x: 0.0, y: 0.0 };
            let mid = TITLE / 2.0;
            let is = |h| self.hot == Some(h);
            // Close.
            let round = dc.CreateSolidColorBrush(&shade(is(Hit::Close), 0.30, 0.15), None)?;
            pen.disc(22.0, mid, 9.0, &round);
            let a = 3.1;
            pen.line(22.0 - a, mid - a, 22.0 + a, mid + a, 1.5, &ink);
            pen.line(22.0 - a, mid + a, 22.0 + a, mid - a, 1.5, &ink);
            if many {
                for (hit, x, dir) in [(Hit::Back, 50.0, -1.0), (Hit::Next, 78.0, 1.0)] {
                    let b = dc.CreateSolidColorBrush(&shade(is(hit), 0.26, 0.11), None)?;
                    pen.disc(x, mid, 11.0, &b);
                    pen.line(x - 2.0 * dir, mid - 4.2, x + 2.2 * dir, mid, 1.7, &ink);
                    pen.line(x + 2.2 * dir, mid, x - 2.0 * dir, mid + 4.2, 1.7, &ink);
                }
            }
            dc.DrawTextLayout(D2D_POINT_2F { x: from, y: 0.0 }, &name_l, &ink, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            if many {
                dc.DrawTextLayout(D2D_POINT_2F { x: from + name_w + 10.0 * s, y: 0.0 }, &count_l, &soft, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            }
            if let Some((r, l)) = &open {
                let b = dc.CreateSolidColorBrush(&shade(is(Hit::Open), 0.28, 0.15), None)?;
                let h = r.bottom - r.top;
                dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: *r, radiusX: h / 2.0, radiusY: h / 2.0 }, &b);
                dc.DrawTextLayout(D2D_POINT_2F { x: r.left + 11.0 * s, y: r.top }, l, &ink, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            }
            if let Some(words) = &card {
                let (x, y) = (22.0 * s, title + 10.0 * s);
                let side = CARD_ICON * s;
                if let Some(k) = self.now.icon.as_ref().filter(|k| !k.bgra.is_empty()) {
                    let what = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
                    let b = dc.CreateBitmap2(D2D_SIZE_U { width: k.size, height: k.size }, Some(k.bgra.as_ptr() as *const _), k.size * 4, &what)?;
                    dc.DrawBitmap2(&b, Some(&D2D_RECT_F { left: x.round(), top: y.round(), right: x.round() + side.round(), bottom: y.round() + side.round() }), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
                }
                let mut at = y + (side - words.iter().map(|w| w.1).sum::<f32>()).max(0.0) / 2.0;
                for (l, h, strong) in words {
                    dc.DrawTextLayout(D2D_POINT_2F { x: x + side + 24.0 * s, y: at }, l, if *strong { &ink } else { &soft }, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                    at += h;
                }
            }
            Ok(())
        })
    }

    /// The card's lines: each with its height, and whether it stands out.
    fn card_words(&self) -> Result<Vec<(IDWriteTextLayout, f32, bool)>> {
        let s = self.sheet.scale;
        let kit = &self.sheet.kit;
        let w = self.piece.w - (22.0 + CARD_ICON + 24.0 + 20.0) * s;
        let mut out = Vec::new();
        let mut line = |text: &str, size: f32, weight, h: f32, strong| -> Result<()> {
            let f = kit.format(size * s, weight)?;
            out.push((kit.text(text, &f, w, h * s)?.0, h * s, strong));
            Ok(())
        };
        let name = self.now.item.as_ref().map_or("", |i| i.name.as_str());
        line(name, 17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, 26.0, true)?;
        if let Some(p) = &self.now.facts {
            let of = |what: &str| p.facts.iter().find(|f| f.0 == what).map(|f| f.1.clone());
            let much = of("Size").or_else(|| of("Items").map(|n| if n == "1" { "1 item".into() } else { format!("{n} items") }));
            let kind = match much {
                Some(m) => format!("{} \u{2014} {m}", p.kind),
                None => p.kind.clone(),
            };
            line(&kind, 13.0, DWRITE_FONT_WEIGHT_NORMAL, 24.0, false)?;
            for what in ["Created", "Modified"] {
                if let Some(v) = of(what) {
                    line(&format!("{what}  {v}"), 12.0, DWRITE_FONT_WEIGHT_NORMAL, 19.0, false)?;
                }
            }
        }
        let note = match (&self.now.sight, &self.now.film) {
            (Some(Sight::Cloud), _) => "It's kept in the cloud. Open it to download it.",
            (_, Some(f)) if f.bad => "Windows can't play this one here.",
            _ => "",
        };
        if !note.is_empty() {
            line(note, 12.0, DWRITE_FONT_WEIGHT_MEDIUM, 24.0, true)?;
        }
        Ok(out)
    }

    fn hover(&mut self, hit: Option<Hit>) {
        if self.hot != hit {
            self.hot = hit;
            self.draw();
        }
    }

    /// It's away: nothing of the file stays in memory.
    fn forget(&mut self) {
        self.now = Now::default();
        self.items.clear();
        self.rest.clear();
        for b in self.blocks.drain(..) {
            if let (Some(v), Ok(all)) = (b.visual, self.moving.Children()) {
                let _ = all.Remove(&v);
            }
        }
        for v in [&self.bar, &self.over, &self.screen] {
            let _ = v.SetBrush(None);
        }
        self.hot = None;
        self.down = None;
        crate::kit::tidy();
    }
}

enum FilmSaid {
    Here(MediaPlayer),
    /// It can't be played at all.
    None,
    Opened,
    Failed,
    Ended,
}

/// Get a film ready on another thread; what comes of it is told to `hwnd`
/// with `turn`.
fn film(path: String, hwnd: HWND, turn: usize) {
    let hwnd = hwnd.0;
    let tell = move |what: FilmSaid| {
        let p = Box::into_raw(Box::new(what));
        unsafe {
            if !PostMessageW(HWND(hwnd), WM_LOOK_FILM, WPARAM(turn), LPARAM(p as isize)).as_bool() {
                drop(Box::from_raw(p));
            }
        }
    };
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let make = || -> Result<()> {
            let file = windows::Storage::StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_str()))?.get()?;
            let source = MediaSource::CreateFromStorageFile(&file)?;
            let player = MediaPlayer::new()?;
            // Not on the lock screen, nor in Control Center's Now Playing.
            player.CommandManager()?.SetIsEnabled(false)?;
            if crate::on_stage() {
                player.SetIsMuted(true)?;
            }
            player.MediaOpened(&TypedEventHandler::new(move |_, _| {
                tell(FilmSaid::Opened);
                Ok(())
            }))?;
            player.MediaFailed(&TypedEventHandler::new(move |_, _| {
                tell(FilmSaid::Failed);
                Ok(())
            }))?;
            player.MediaEnded(&TypedEventHandler::new(move |_, _| {
                tell(FilmSaid::Ended);
                Ok(())
            }))?;
            tell(FilmSaid::Here(player.clone()));
            player.SetSource(&source)
        };
        if let Err(e) = make() {
            elog!("quick look: no player ({:#x})", e.code().0);
            tell(FilmSaid::None);
        }
    });
}

/// The pointer is followed outside the window too. Not on the stage, where
/// it isn't the pointer that's moving.
fn hold(hwnd: HWND) {
    if !crate::on_stage() {
        unsafe { SetCapture(hwnd) };
    }
}

unsafe extern "system" fn look_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            let (x, y) = crate::mouse(lparam);
            with(|l| {
                let hit = l.hit(x, y);
                l.down = hit;
                match hit {
                    Some(Hit::Title) => {
                        l.drag = Some((x as i32, y as i32));
                        hold(hwnd);
                    }
                    Some(Hit::Track) => {
                        l.seeking = true;
                        hold(hwnd);
                        l.seek(x - l.piece.x);
                    }
                    _ => {}
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = crate::mouse(lparam);
            /// The button is down (MK_LBUTTON).
            const LEFT: usize = 1;
            with(|l| {
                // Windows also tells of a pointer that only lies there while
                // the window moves under it.
                if (l.drag.is_some() || l.seeking) && wparam.0 & LEFT == 0 {
                    return;
                }
                if !l.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    l.tracking = TrackMouseEvent(&mut t).as_bool();
                }
                l.touched = Instant::now();
                if let Some((gx, gy)) = l.drag {
                    let (dx, dy) = (x as i32 - gx, y as i32 - gy);
                    let w = &mut l.sheet.window;
                    (w.left, w.right, w.top, w.bottom) = (w.left + dx, w.right + dx, w.top + dy, w.bottom + dy);
                    l.nudge = (l.nudge.0 + dx, l.nudge.1 + dy);
                    l.sheet.moved();
                } else if l.seeking {
                    l.seek(x - l.piece.x);
                } else {
                    let hit = l.hit(x, y);
                    l.hover(hit);
                    if !l.pill_shown {
                        l.tick();
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(|l| {
                l.tracking = false;
                l.hover(None);
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            let act = with(|l| {
                let held = l.drag.take().is_some() | std::mem::take(&mut l.seeking);
                if held {
                    note(|| format!("let go at {} {}", l.nudge.0, l.nudge.1));
                    ReleaseCapture();
                }
                let hit = l.hit(x, y);
                let same = l.down.take() == hit;
                hit.filter(|_| same && !held)
            })
            .flatten();
            match act {
                Some(Hit::Close) => close(),
                Some(Hit::Back) => turn(false),
                Some(Hit::Next) => turn(true),
                Some(Hit::Open) => open(),
                Some(Hit::Play | Hit::Body) => {
                    with(|l| {
                        if l.film_on() {
                            l.play_or_pause();
                            l.tick();
                        }
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            with(|l| {
                l.drag = None;
                l.seeking = false;
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let turned = (wparam.0 >> 16 & 0xFFFF) as i16 as f32 / 120.0;
            with(|l| l.wheel(turned));
            LRESULT(0)
        }
        WM_LOOK_GLASS => {
            with(|l| l.sheet.frame());
            LRESULT(0)
        }
        WM_LOOK_FOUND => {
            found(*Box::from_raw(lparam.0 as *mut Found));
            LRESULT(0)
        }
        WM_LOOK_SEEN => {
            let s = *Box::from_raw(lparam.0 as *mut helper::Seen);
            with(|l| l.seen(s));
            LRESULT(0)
        }
        WM_LOOK_FACTS => {
            let f = *Box::from_raw(lparam.0 as *mut Preview);
            with(|l| {
                if l.on && f.path == l.now.path() {
                    let shown = l.sheet.open && l.now.asked.is_none();
                    l.now.facts = Some(f);
                    // The title's button says which app; a card says it all.
                    if shown && !l.card {
                        l.draw();
                    } else {
                        l.update();
                    }
                }
            });
            LRESULT(0)
        }
        WM_LOOK_ICON => {
            let p = *Box::from_raw(lparam.0 as *mut Pixels);
            with(|l| {
                if l.on && matches!(&p.icon, Icon::File(f) if f == l.now.path()) {
                    let shown = l.sheet.open && l.now.asked.is_none();
                    l.now.icon = Some(p);
                    if !shown || l.card {
                        l.update();
                    }
                }
            });
            LRESULT(0)
        }
        WM_LOOK_FILM => {
            let what = *Box::from_raw(lparam.0 as *mut FilmSaid);
            with(|l| l.film_said(wparam.0, what));
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == WAIT => {
            with(|l| {
                KillTimer(hwnd, WAIT);
                l.now.late = true;
                l.update();
                l.now.late = false;
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == MORE => {
            with(|l| l.more());
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TICK => {
            with(|l| l.tick());
            LRESULT(0)
        }
        WM_TIMER => {
            with(|l| {
                l.sheet.timer(wparam.0);
                if !l.on && !l.sheet.open && !IsWindowVisible(hwnd).as_bool() {
                    l.forget();
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_in_parts_is_the_same_text() {
        let long: String = (0..500).map(|i| format!("line {i} {}\n", "x".repeat(i % 90))).collect();
        let all = parts(&long);
        assert!(all.len() > 10);
        assert_eq!(all.iter().map(|p| p.as_str()).collect::<Vec<_>>().join("\n"), long.trim_end_matches('\n'));
        assert!(all.iter().all(|p| p.lines().count() <= PART_LINES && p.len() <= PART_LETTERS * 2));
        // One line without an end, with letters of two bytes.
        let endless = "aü".repeat(9000);
        assert_eq!(parts(&endless).iter().cloned().collect::<String>(), endless);
        assert_eq!(parts(""), VecDeque::from([String::new()]));
        assert_eq!(parts("a\n\n\nb").len(), 1);
        assert_eq!(parts("a\n\n\nb")[0], "a\n\n\nb");
    }

    #[test]
    fn times_read_as_in_a_player() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(7 * 10_000_000), "0:07");
        assert_eq!(clock(754 * 10_000_000), "12:34");
        assert_eq!(clock(3723 * 10_000_000), "1:02:03");
        assert_eq!(clock(-5), "0:00");
    }

    #[test]
    fn it_scrolls_no_further_than_there_is() {
        assert_eq!(scrolled(-50.0, 1000.0, 400.0), 0.0);
        assert_eq!(scrolled(5000.0, 1000.0, 400.0), 600.0);
        assert_eq!(scrolled(120.4, 1000.0, 400.0), 120.0);
        assert_eq!(scrolled(50.0, 300.0, 400.0), 0.0);
    }

    #[test]
    fn content_fits_its_room() {
        assert_eq!(fit(4000, 2000, (1000.0, 800.0)), (1000.0, 500.0));
        assert_eq!(fit(100, 50, (1000.0, 800.0)), (100.0, 50.0));
        assert_eq!(fit(0, 0, (1000.0, 800.0)), (1.0, 1.0));
    }

    #[test]
    fn it_waits_for_what_it_needs() {
        let item = Item { path: "C:\\a.bin".into(), name: "a.bin".into(), real: true };
        let mut n = Now { item: Some(item), ..Default::default() };
        assert!(!n.ready());
        n.sight = Some(Sight::Plain);
        assert!(!n.ready());
        n.facts = Some(Preview::default());
        n.icon = Some(Pixels { icon: Icon::Own, size: 0, bgra: Vec::new() });
        assert!(n.ready());
        n.sight = Some(Sight::Words { text: "a".into(), code: false });
        n.facts = None;
        assert!(n.ready());
        n.sight = None;
        assert!(!n.ready());
        n.late = true;
        assert!(n.ready());
    }
}
