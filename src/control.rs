//! Control Center, from the Menu Bar: Wi-Fi, Bluetooth, what's playing,
//! the display's and the sound's levels, and a few round buttons, each a
//! piece of glass of its own, as in macOS 26.

use crate::bar::Palette;
use crate::dockwin::{self, StageView};
use crate::glass::{Piece, Sheet, MARGIN};
use crate::kit::{rgba, Kit};
use crate::menu::{self, Anchor, Pick, Row};
use crate::menubar;
use crate::system::{self, Ask, Song, Values};
use crate::elog;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("TIDE.Control");
const WM_CONTROL_GLASS: u32 = WM_APP + 60;
const WM_CONTROL_NEWS: u32 = WM_APP + 61;
/// For `tide --control` on the stage and from outside: open or close.
pub const WM_CONTROL_TOGGLE: u32 = WM_APP + 62;
const LOOK_TIMER: usize = 1;
const FADE_TIMER: usize = 2;
const CLOSE_TIMER: usize = 3;
/// How often sound and what's playing are looked at while it's open, ms.
const LOOK_MS: u32 = 1000;
const FADE_MS: f32 = 180.0;

/// A round button across, and the gap between pieces, points.
const U: f32 = 66.0;
const G: f32 = 10.0;
const W: f32 = 4.0 * U + 3.0 * G;
/// The disc in a Wi-Fi-like piece.
const DISC: f32 = 38.0;
/// From the display's edge and from the Menu Bar.
const EDGE: f32 = 10.0;
const KNOB: (f32, f32) = (24.0, 16.0);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    Wifi,
    WifiMore,
    Bluetooth,
    BluetoothMore,
    Awake,
    Previous,
    Play,
    Next,
    Dark,
    Shot,
    Display,
    Sound,
    Mute,
    Outputs,
    Overview,
    Cast,
    Phone,
    Settings,
}

type Box4 = (f32, f32, f32, f32);

fn row(n: usize) -> f32 {
    n as f32 * (U + G)
}

/// The glass pieces: x, y, width, height, corner, points. Without a
/// brightness to set, the display's piece is left out.
fn pieces(display: bool) -> Vec<(f32, f32, f32, f32, f32)> {
    let half = 2.0 * U + G;
    let round = U / 2.0;
    let mut v = vec![
        (0.0, row(0), half, U, round),
        (0.0, row(1), half, U, round),
        (half + G, row(0), half, half, 28.0),
        (0.0, row(2), half, U, round),
        (half + G, row(2), U, U, round),
        (half + G + U + G, row(2), U, U, round),
    ];
    let mut n = 3;
    for _ in 0..if display { 2 } else { 1 } {
        v.push((0.0, row(n), W, U, 26.0));
        n += 1;
    }
    for i in 0..4 {
        v.push((i as f32 * (U + G), row(n), U, U, round));
    }
    v
}

fn height(display: bool) -> f32 {
    pieces(display).iter().map(|p| p.1 + p.3).fold(0.0, f32::max)
}

/// Everything that can be pressed, in Tab's order, points. Where two
/// overlap the later one counts.
fn spots(display: bool) -> Vec<(Spot, Box4)> {
    let half = 2.0 * U + G;
    let inset = (U - DISC) / 2.0;
    let disc = |y: f32| (inset, y + inset, DISC, DISC);
    let song = half + G;
    let mut v = vec![
        (Spot::WifiMore, (0.0, row(0), half, U)),
        (Spot::Wifi, disc(row(0))),
        (Spot::BluetoothMore, (0.0, row(1), half, U)),
        (Spot::Bluetooth, disc(row(1))),
        (Spot::Previous, (song + 14.0, 94.0, 36.0, 36.0)),
        (Spot::Play, (song + 53.0, 94.0, 36.0, 36.0)),
        (Spot::Next, (song + 92.0, 94.0, 36.0, 36.0)),
        (Spot::Awake, (0.0, row(2), half, U)),
        (Spot::Dark, (half + G, row(2), U, U)),
        (Spot::Shot, (half + 2.0 * G + U, row(2), U, U)),
    ];
    let mut n = 3;
    if display {
        v.push((Spot::Display, (34.0, row(n) + 28.0, W - 68.0, 32.0)));
        n += 1;
    }
    v.push((Spot::Sound, (34.0, row(n) + 28.0, W - 68.0, 32.0)));
    v.push((Spot::Mute, (8.0, row(n) + 28.0, 26.0, 32.0)));
    v.push((Spot::Outputs, (W * 0.35, row(n) + 6.0, W * 0.65 - 8.0, 22.0)));
    for (i, s) in [Spot::Overview, Spot::Cast, Spot::Phone, Spot::Settings].into_iter().enumerate() {
        v.push((s, (i as f32 * (U + G), row(n + 1), U, U)));
    }
    v
}

fn spot(x: f32, y: f32, display: bool) -> Option<Spot> {
    spots(display).into_iter().rev().find(|(_, b)| x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3).map(|s| s.0)
}

/// A level's track: from and to, points across.
const TRACK: (f32, f32) = (42.0, W - 42.0);

fn level(x: f32) -> f32 {
    ((x - TRACK.0 - KNOB.0 / 2.0) / (TRACK.1 - TRACK.0 - KNOB.0)).clamp(0.0, 1.0)
}

struct Control {
    sheet: Sheet,
    values: Values,
    dark: bool,
    /// The level being dragged, and to where.
    held: Option<(Spot, f32)>,
    pressed: Option<Spot>,
    /// Chosen with Tab.
    chosen: Option<Spot>,
    /// How far each switch is lit, 0 to 1: Wi-Fi, Bluetooth, awake, dark.
    lit: [f32; 4],
    last_fade: Instant,
    /// Its own menu is open: not a reason to close.
    choosing: bool,
    /// Turned while open, for the wheel's small steps.
    wheel: f32,
}

thread_local! {
    static CONTROL: RefCell<Option<Control>> = RefCell::new(None);
}

fn with<R>(f: impl FnOnce(&mut Control) -> R) -> Option<R> {
    CONTROL.with(|c| c.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn start(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) -> Result<()> {
    if stage.is_some() {
        system::pretend();
    }
    let sheet = Sheet::new(kit, CLASS, w!("Control Center"), Some(control_proc), "control center", WM_CONTROL_GLASS, palette, stage)?;
    system::tell(sheet.hwnd, WM_CONTROL_NEWS);
    let control = Control { sheet, values: Values::default(), dark: palette.dark, held: None, pressed: None, chosen: None, lit: [0.0; 4], last_fade: Instant::now(), choosing: false, wheel: 0.0 };
    CONTROL.with(|c| *c.borrow_mut() = Some(control));
    Ok(())
}

pub fn set_liquid(on: bool) {
    with(|c| c.sheet.set_liquid(on));
}

pub fn set_palette(palette: Palette) {
    with(|c| {
        c.sheet.set_palette(palette);
        c.dark = c.is_dark();
        if c.sheet.open {
            c.fade();
            c.draw();
        }
    });
}

/// "2 h left", "1 h 20 min left": the minute that's begun counts.
fn left(secs: u64) -> String {
    let m = secs.div_ceil(60).max(1);
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min left"),
        (h, 0) => format!("{h} h left"),
        (h, m) => format!("{h} h {m} min left"),
    }
}

/// Something it shows was changed from elsewhere.
pub fn look_again() {
    if is_open() {
        with(|c| {
            c.fade();
            c.draw();
        });
    }
}

pub fn is_open() -> bool {
    with(|c| c.sheet.open).unwrap_or(false)
}

/// The pointer is near its button: look at the slow things already.
pub fn warm() {
    if with(|c| !c.sheet.open && !c.values.known).unwrap_or(false) {
        system::ask(Ask::All);
    }
}

pub fn toggle() {
    if is_open() {
        close(true);
    } else {
        open();
    }
}

pub fn open() {
    menu::close(false);
    let ready = with(|c| match c.open() {
        Ok(()) => Some((c.sheet.hwnd, c.sheet.stage.is_some())),
        Err(e) => {
            elog!("control center failed to open: {}", e.message());
            None
        }
    });
    if let Some(Some((hwnd, stage))) = ready {
        if !stage {
            Sheet::take_keyboard(hwnd);
        }
        menubar::controls_open(true);
        system::ask(Ask::All);
    }
}

/// `back`: give the keyboard back to the window that had it.
pub fn close(back: bool) {
    let Some(Some((hwnd, previous))) = with(|c| {
        c.held = None;
        c.pressed = None;
        c.choosing = false;
        unsafe {
            for t in [LOOK_TIMER, FADE_TIMER, CLOSE_TIMER] {
                let _ = KillTimer(c.sheet.hwnd, t);
            }
        }
        let was = c.sheet.open;
        let previous = c.sheet.hide();
        was.then_some((c.sheet.hwnd, previous))
    }) else {
        return;
    };
    menubar::controls_open(false);
    if let Some(p) = previous.filter(|_| back) {
        unsafe {
            if GetForegroundWindow() == hwnd {
                SetForegroundWindow(p);
            }
        }
    }
}

impl Control {
    fn is_dark(&self) -> bool {
        if self.sheet.stage.is_some() { self.sheet.palette.dark } else { crate::dark_theme() }
    }

    fn has_display(&self) -> bool {
        self.values.brightness.is_some()
    }

    fn open(&mut self) -> Result<()> {
        self.values = system::values();
        self.dark = self.is_dark();
        self.lit = self.goals();
        self.chosen = None;
        self.wheel = 0.0;
        self.lay()?;
        self.sheet.show();
        unsafe { SetTimer(self.sheet.hwnd, LOOK_TIMER, LOOK_MS, None) };
        Ok(())
    }

    fn lay(&mut self) -> Result<()> {
        let (monitor, s) = dockwin::main_display();
        let area = self.sheet.stage.as_ref().map_or(monitor, |st| st.area);
        let m = (MARGIN * s).round();
        let (w, h) = ((W * s).round(), (height(self.has_display()) * s).round());
        let right = area.right - (EDGE * s) as i32;
        let top = area.top + ((menubar::HEIGHT + EDGE) * s) as i32;
        let window = RECT { left: right - w as i32 - m as i32, top: top - m as i32, right: right + m as i32, bottom: top + h as i32 + m as i32 };
        let glass = pieces(self.has_display()).into_iter().map(|p| Piece { x: m + (p.0 * s).round(), y: m + (p.1 * s).round(), w: (p.2 * s).round(), h: (p.3 * s).round(), r: p.4 * s }).collect();
        let button = menubar::controls_at().unwrap_or(right - (40.0 * s) as i32);
        self.sheet.from = Some(((button - window.left) as f32, m));
        self.sheet.lay(window, s, glass)?;
        self.draw();
        Ok(())
    }

    fn goals(&self) -> [f32; 4] {
        let b = |on: bool| if on { 1.0 } else { 0.0 };
        [b(self.values.wifi == Some(true)), b(self.values.bluetooth == Some(true)), b(system::awake()), b(self.dark)]
    }

    /// Light or dim the switches on their way.
    fn fade(&mut self) {
        if self.lit == self.goals() {
            return;
        }
        self.last_fade = Instant::now();
        if crate::prefs::get().motion == 2 {
            self.lit = self.goals();
        } else {
            unsafe { SetTimer(self.sheet.hwnd, FADE_TIMER, 10, None) };
        }
    }

    fn fade_on(&mut self) {
        let step = self.last_fade.elapsed().as_secs_f32() * 1000.0 / FADE_MS;
        self.last_fade = Instant::now();
        let goals = self.goals();
        for (l, g) in self.lit.iter_mut().zip(goals) {
            *l += (g - *l).clamp(-step, step);
        }
        if self.lit == goals {
            unsafe {
                let _ = KillTimer(self.sheet.hwnd, FADE_TIMER);
            }
        }
        self.draw();
    }

    /// The worker found something, or a value was changed.
    fn news(&mut self) {
        let had = (self.has_display(), self.values.clone());
        self.values = system::values();
        if !self.sheet.open || self.values == had.1 {
            return;
        }
        if had.0 != self.has_display() {
            if let Err(e) = self.lay() {
                elog!("control center: {}", e.message());
            }
            return;
        }
        self.fade();
        self.draw();
    }

    /// (x, y) px in the window, as points from the first piece.
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let m = (MARGIN * self.sheet.scale).round();
        ((x - m) / self.sheet.scale, (y - m) / self.sheet.scale)
    }

    fn set_level(&mut self, which: Spot, v: f32) {
        self.held = Some((which, v));
        system::ask(if which == Spot::Display { Ask::Brightness(v.max(0.01)) } else { Ask::Volume(v) });
        self.values = system::values();
        self.draw();
    }

    fn press(&mut self, x: f32, y: f32) {
        let (px, py) = self.at(x, y);
        self.chosen = None;
        let Some(s) = spot(px, py, self.has_display()) else {
            return self.draw();
        };
        unsafe { SetCapture(self.sheet.hwnd) };
        self.pressed = Some(s);
        match s {
            Spot::Display | Spot::Sound => self.set_level(s, level(px)),
            _ => self.draw(),
        }
    }

    fn drag(&mut self, x: f32, y: f32) {
        if let Some((s, had)) = self.held {
            let v = level(self.at(x, y).0);
            if v != had {
                self.set_level(s, v);
            }
        }
    }

    /// The button came up: what to do, if it's still over where it went down.
    fn release(&mut self, x: f32, y: f32) -> Option<Spot> {
        self.held = None;
        let p = self.pressed.take()?;
        self.draw();
        let (px, py) = self.at(x, y);
        (spot(px, py, self.has_display()) == Some(p)).then_some(p)
    }

    /// The outputs to choose from, over the piece.
    fn outputs(&self) -> Option<(Vec<Row>, Anchor, f32)> {
        if self.values.outputs.is_empty() {
            return None;
        }
        let b = spots(self.has_display()).into_iter().find(|s| s.0 == Spot::Outputs)?.1;
        let s = self.sheet.scale;
        let mut rows = vec![Row::Title("Output".into())];
        rows.extend(self.values.outputs.iter().enumerate().map(|(i, o)| Row::check(o.1.clone(), 10 + i as u32, i == self.values.output)));
        rows.push(Row::Line);
        rows.push(Row::item("Sound Settings…", 1));
        let m = (MARGIN * s).round() as i32;
        let at = Anchor::Below(self.sheet.window.left + m + (b.0 * s) as i32, self.sheet.window.top + m + ((b.1 + b.3) * s) as i32);
        Some((rows, at, s))
    }

    /// Tab, and the arrows on a chosen level.
    fn key(&mut self, key: VIRTUAL_KEY, shift: bool) -> Option<Spot> {
        let all: Vec<Spot> = spots(self.has_display()).into_iter().map(|s| s.0).collect();
        match key {
            VK_TAB => {
                let n = all.len();
                let at = self.chosen.and_then(|c| all.iter().position(|s| *s == c));
                let next = match (at, shift) {
                    (None, false) => 0,
                    (None, true) => n - 1,
                    (Some(i), false) => (i + 1) % n,
                    (Some(i), true) => (i + n - 1) % n,
                };
                self.chosen = Some(all[next]);
                self.draw();
            }
            VK_LEFT | VK_DOWN | VK_RIGHT | VK_UP => {
                let step = if key == VK_LEFT || key == VK_DOWN { -0.05 } else { 0.05 };
                let which = self.chosen.filter(|c| *c == Spot::Display).unwrap_or(Spot::Sound);
                self.step(which, step);
            }
            VK_SPACE | VK_RETURN => return self.chosen,
            _ => {}
        }
        None
    }

    fn step(&mut self, which: Spot, by: f32) {
        let now = if which == Spot::Display { self.values.brightness } else { self.values.volume };
        if let Some(v) = now {
            self.set_level(which, (v + by).clamp(0.0, 1.0));
            self.held = None;
        }
    }

    fn wheel(&mut self, x: f32, y: f32, turned: f32) {
        let (px, py) = self.at(x, y);
        let display = self.has_display();
        let (_, top, _, _) = spots(display).into_iter().find(|s| s.0 == Spot::Sound).unwrap().1;
        let sound = top - 28.0;
        let which = if display && py >= sound - U - G && py < sound - G { Spot::Display } else { Spot::Sound };
        if (0.0..W).contains(&px) && self.held.is_none() {
            self.step(which, turned * 0.02);
        }
    }

    fn draw(&self) {
        if let Err(e) = self.paint() {
            elog!("control center drawing failed: {}", e.message());
        }
    }

    fn paint(&self) -> Result<()> {
        let s = self.sheet.scale;
        let kit = &self.sheet.kit;
        let m = (MARGIN * s).round();
        let pal = &self.sheet.palette;
        let v = &self.values;
        let bold = kit.format(13.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let small = kit.format(11.0 * s, DWRITE_FONT_WEIGHT_NORMAL)?;
        let name = kit.format(12.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        self.sheet.draw(|dc| unsafe {
            let ink = |c| dc.CreateSolidColorBrush(&c, None);
            let tone = if pal.dark { 1.0 } else { 0.0 };
            let fg = ink(pal.label)?;
            let faint = ink(pal.secondary)?;
            let off = ink(rgba(tone, tone, tone, if pal.dark { 0.16 } else { 0.09 }))?;
            let press = ink(rgba(tone, tone, tone, if pal.dark { 0.12 } else { 0.07 }))?;
            let white = ink(rgba(1.0, 1.0, 1.0, 1.0))?;
            let mut accent = pal.highlight();
            accent.a = 1.0;
            let lit = ink(accent)?;
            let p = Pen { dc, s, x: m, y: m };
            let text = |t: &str, f: &IDWriteTextFormat, x: f32, y: f32, w: f32, h: f32, b: &ID2D1SolidColorBrush| -> Result<f32> {
                let (l, wide) = kit.text(t, f, w * s, h * s)?;
                dc.DrawTextLayout(p.at(x, y), &l, b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP);
                Ok(wide / s)
            };
            let display = self.has_display();
            let glass = pieces(display);

            // The piece under the finger.
            if let Some(b) = self.pressed.filter(|s| !matches!(s, Spot::Display | Spot::Sound | Spot::Previous | Spot::Play | Spot::Next)).and_then(|s| spots(display).into_iter().find(|x| x.0 == s)) {
                let (x, y, w, h) = b.1;
                p.round(x, y, w, h, w.min(h) / 2.0, &press);
            }

            // Wi-Fi, Bluetooth, awake: a disc, a name and how it is.
            let half = 2.0 * U + G;
            let wifi = match (v.wifi, &v.network) {
                (None, _) if !v.known => "",
                (None, _) => "Not available",
                (Some(false), _) => "Off",
                (_, Some(n)) => n.as_str(),
                _ => "On",
            };
            let bluetooth = match v.bluetooth {
                None if !v.known => "",
                None => "Not available",
                Some(false) => "Off",
                Some(true) => "On",
            };
            let awake = match system::awake_left() {
                _ if !system::awake() => "Off".to_string(),
                None => "On".into(),
                Some(s) => left(s),
            };
            let awake = awake.as_str();
            for (n, (title, state)) in [("Wi-Fi", wifi), ("Bluetooth", bluetooth), ("Keep Awake", awake)].into_iter().enumerate() {
                let y = row(n);
                let (cx, cy) = (U / 2.0, y + U / 2.0);
                p.disc(cx, cy, DISC / 2.0, &off);
                lit.SetOpacity(self.lit[n]);
                p.disc(cx, cy, DISC / 2.0, &lit);
                lit.SetOpacity(1.0);
                let i = if pal.dark || self.lit[n] > 0.5 { &white } else { &fg };
                match n {
                    0 => menubar::network_icon(dc, i, i, m + cx * s, m + cy * s, s * 1.15, menubar::Net::Wifi(2))?,
                    1 => bluetooth_icon(&p, i, cx, cy)?,
                    _ => cup(&p, i, cx, cy)?,
                }
                let x = U - 6.0;
                text(title, &bold, x, cy - 17.0, half - x - 4.0, 18.0, &fg)?;
                text(state, &small, x, cy + 0.5, half - x - 12.0, 16.0, &faint)?;
            }

            // Now playing.
            let x = half + G + 14.0;
            self.song(&p, v.song.as_ref(), x, 14.0, &off, &faint)?;
            let (title, artist) = match &v.song {
                Some(s) => (s.title.as_str(), s.artist.as_str()),
                None => ("Not Playing", ""),
            };
            text(title, &name, x, 58.0, half - 28.0, 17.0, if v.song.is_some() { &fg } else { &faint })?;
            text(artist, &small, x, 74.0, half - 28.0, 16.0, &faint)?;
            for which in [Spot::Previous, Spot::Play, Spot::Next] {
                let b = spots(display).into_iter().find(|x| x.0 == which).unwrap().1;
                let (cx, cy) = (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0);
                let can = v.song.as_ref().is_some_and(|s| match which {
                    Spot::Previous => s.previous,
                    Spot::Next => s.next,
                    _ => true,
                });
                if can && self.pressed == Some(which) {
                    p.disc(cx, cy, 17.0, &press);
                }
                let i = if can { &fg } else { &faint };
                match which {
                    Spot::Play if v.song.as_ref().is_some_and(|s| s.playing) => {
                        for side in [-1.0f32, 1.0] {
                            p.round(cx + side * 4.2 - 2.2, cy - 8.0, 4.4, 16.0, 1.4, i);
                        }
                    }
                    Spot::Play => p.shape(&[(cx - 5.5, cy - 8.5), (cx + 9.0, cy), (cx - 5.5, cy + 8.5)], i)?,
                    _ => {
                        let d = if which == Spot::Next { 1.0 } else { -1.0 };
                        for k in [-1.0f32, 0.0] {
                            let l = cx + d * (k * 9.0 + 0.5);
                            p.shape(&[(l, cy - 5.6), (l + d * 9.0, cy), (l, cy + 5.6)], i)?;
                        }
                    }
                }
            }

            // Light or dark, and a picture of the screen.
            let y = row(2) + U / 2.0;
            let (x1, x2) = (half + G + U / 2.0, half + 2.0 * G + U * 1.5);
            lit.SetOpacity(1.0);
            half_moon(&p, &fg, x1, y, self.lit[3])?;
            viewfinder(&p, &fg, x2, y);

            // The levels.
            let mut n = 3;
            if display {
                let v = self.held.filter(|h| h.0 == Spot::Display).map(|h| h.1).or(v.brightness).unwrap_or(0.0);
                let y = row(n);
                text("Display", &bold, 16.0, y + 8.0, 120.0, 18.0, &fg)?;
                sun(&p, &faint, 23.0, y + 44.0, 0.72);
                sun(&p, &faint, W - 22.0, y + 44.0, 1.0);
                self.slider(&p, y + 44.0, v, &off, &lit, &white)?;
                n += 1;
            }
            let y = row(n);
            let volume = self.held.filter(|h| h.0 == Spot::Sound).map(|h| h.1).or(v.volume).unwrap_or(0.0);
            text("Sound", &bold, 16.0, y + 8.0, 100.0, 18.0, &fg)?;
            if let Some((_, to)) = v.outputs.get(v.output) {
                let room = W * 0.6;
                let (_, wide) = kit.text(to, &small, 2000.0, 20.0)?;
                let wide = (wide / s).min(room);
                let end = W - 26.0;
                text(to, &small, end - wide, y + 8.0, wide + 1.0, 18.0, &faint)?;
                for up in [-1.0f32, 1.0] {
                    let (tip, foot) = (y + 17.0 + up * 4.4, y + 17.0 + up * 1.8);
                    p.line(W - 21.0, foot, W - 18.4, tip, 1.2, &faint);
                    p.line(W - 18.4, tip, W - 15.8, foot, 1.2, &faint);
                }
            }
            speaker(&p, &faint, 21.0, y + 44.0, if v.muted { -1 } else { 0 })?;
            speaker(&p, &faint, W - 24.0, y + 44.0, 3)?;
            self.slider(&p, y + 44.0, if v.muted { 0.0 } else { volume }, &off, &lit, &white)?;

            // The round ones.
            let y = row(n + 1) + U / 2.0;
            let x = |i: usize| i as f32 * (U + G) + U / 2.0;
            overview_icon(&p, &fg, x(0), y);
            cast(&p, &fg, x(1), y)?;
            phone(&p, &fg, x(2), y)?;
            crate::kit::gear(dc, &fg, m + x(3) * s, m + y * s, 12.0 * s);

            // Chosen with the keyboard.
            if let Some(b) = self.chosen.and_then(|c| spots(display).into_iter().find(|x| x.0 == c)) {
                let (x, y, w, h) = b.1;
                let r = glass.iter().find(|g| (g.0, g.1, g.2, g.3) == b.1).map_or(w.min(h) / 2.0, |g| g.4);
                p.ring(x - 1.0, y - 1.0, w + 2.0, h + 2.0, r + 1.0, 2.5, &lit);
            }
            Ok(())
        })
    }

    unsafe fn song(&self, p: &Pen, song: Option<&Song>, x: f32, y: f32, off: &ID2D1SolidColorBrush, faint: &ID2D1SolidColorBrush) -> Result<()> {
        const SIDE: f32 = 40.0;
        let Some(px) = song.and_then(|s| s.cover.as_ref()) else {
            p.round(x, y, SIDE, SIDE, 9.0, off);
            // A note.
            let (cx, cy) = (x + SIDE / 2.0, y + SIDE / 2.0);
            p.line(cx - 3.5, cy + 6.0, cx - 3.5, cy - 8.0, 1.8, faint);
            p.line(cx + 6.0, cy + 4.0, cx + 6.0, cy - 10.0, 1.8, faint);
            p.line(cx - 4.4, cy - 7.4, cx + 6.9, cy - 9.8, 3.2, faint);
            p.disc(cx - 6.0, cy + 6.5, 3.3, faint);
            p.disc(cx + 3.5, cy + 4.5, 3.3, faint);
            return Ok(());
        };
        let n = system::COVER;
        let what = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
        let picture = p.dc.CreateBitmap2(D2D_SIZE_U { width: n, height: n }, Some(px.as_ptr() as *const _), n * 4, &what)?;
        let brush = p.dc.CreateBitmapBrush(&picture, None, None)?;
        brush.SetInterpolationMode(D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
        let o = p.at(x, y);
        let k = SIDE * p.s / n as f32;
        brush.SetTransform(&windows::Foundation::Numerics::Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: o.x, M32: o.y });
        let rect = D2D_RECT_F { left: o.x, top: o.y, right: o.x + SIDE * p.s, bottom: o.y + SIDE * p.s };
        p.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: 9.0 * p.s, radiusY: 9.0 * p.s }, &brush);
        Ok(())
    }

    unsafe fn slider(&self, p: &Pen, cy: f32, v: f32, off: &ID2D1SolidColorBrush, lit: &ID2D1SolidColorBrush, white: &ID2D1SolidColorBrush) -> Result<()> {
        let (x0, x1) = TRACK;
        let (kw, kh) = KNOB;
        let x = x0 + v.clamp(0.0, 1.0) * (x1 - x0 - kw);
        p.round(x0, cy - 2.5, x1 - x0, 5.0, 2.5, off);
        p.round(x0, cy - 2.5, x + kw / 2.0 - x0, 5.0, 2.5, lit);
        for (grow, a) in [(2.2, 0.04), (1.3, 0.06), (0.5, 0.10)] {
            let shade = p.dc.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, a), None)?;
            p.round(x - grow, cy - kh / 2.0 - grow + 0.7, kw + 2.0 * grow, kh + 2.0 * grow, kh / 2.0 + grow, &shade);
        }
        p.round(x, cy - kh / 2.0, kw, kh, kh / 2.0, white);
        Ok(())
    }
}

/// Draws in points from the first piece's corner.
pub struct Pen<'a> {
    pub dc: &'a ID2D1DeviceContext,
    pub s: f32,
    pub x: f32,
    pub y: f32,
}

impl Pen<'_> {
    pub fn at(&self, x: f32, y: f32) -> D2D_POINT_2F {
        D2D_POINT_2F { x: self.x + x * self.s, y: self.y + y * self.s }
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
        let (a, b) = (self.at(x, y), self.at(x + w, y + h));
        D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: a.x, top: a.y, right: b.x, bottom: b.y }, radiusX: r * self.s, radiusY: r * self.s }
    }

    pub fn round(&self, x: f32, y: f32, w: f32, h: f32, r: f32, b: &ID2D1SolidColorBrush) {
        unsafe { self.dc.FillRoundedRectangle(&self.rect(x, y, w, h, r), b) };
    }

    pub fn ring(&self, x: f32, y: f32, w: f32, h: f32, r: f32, thick: f32, b: &ID2D1SolidColorBrush) {
        unsafe { self.dc.DrawRoundedRectangle(&self.rect(x, y, w, h, r), b, thick * self.s, None) };
    }

    pub fn disc(&self, x: f32, y: f32, r: f32, b: &ID2D1SolidColorBrush) {
        unsafe { self.dc.FillEllipse(&D2D1_ELLIPSE { point: self.at(x, y), radiusX: r * self.s, radiusY: r * self.s }, b) };
    }

    pub fn circle(&self, x: f32, y: f32, r: f32, thick: f32, b: &ID2D1SolidColorBrush) {
        unsafe { self.dc.DrawEllipse(&D2D1_ELLIPSE { point: self.at(x, y), radiusX: r * self.s, radiusY: r * self.s }, b, thick * self.s, None) };
    }

    /// With round ends, as Apple's symbols have.
    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, thick: f32, b: &ID2D1SolidColorBrush) {
        unsafe {
            let style = self.dc.GetFactory().ok().and_then(|f| {
                f.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND, ..Default::default() }, None).ok()
            });
            self.dc.DrawLine(self.at(x0, y0), self.at(x1, y1), b, thick * self.s, style.as_ref());
        }
    }

    /// A filled shape with slightly rounded corners.
    pub fn shape(&self, points: &[(f32, f32)], b: &ID2D1SolidColorBrush) -> Result<()> {
        unsafe {
            let f = self.dc.GetFactory()?;
            let path = f.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(self.at(points[0].0, points[0].1), D2D1_FIGURE_BEGIN_FILLED);
            for q in &points[1..] {
                sink.AddLine(self.at(q.0, q.1));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            let round = f.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES { lineJoin: D2D1_LINE_JOIN_ROUND, ..Default::default() }, None)?;
            self.dc.FillGeometry(&path, b, None);
            // A half-clear brush would show the overlap.
            if b.GetColor().a > 0.8 {
                self.dc.DrawGeometry(&path, b, 1.4 * self.s, &round);
            }
            Ok(())
        }
    }

    /// Part of a circle, from one angle to another (degrees, clockwise from
    /// the right).
    pub fn arc(&self, x: f32, y: f32, r: f32, from: f32, to: f32, thick: f32, b: &ID2D1SolidColorBrush) -> Result<()> {
        unsafe {
            let f = self.dc.GetFactory()?;
            let path = f.CreatePathGeometry()?;
            let sink = path.Open()?;
            let on = |a: f32| self.at(x + r * a.to_radians().cos(), y + r * a.to_radians().sin());
            sink.BeginFigure(on(from), D2D1_FIGURE_BEGIN_HOLLOW);
            let size = D2D_SIZE_F { width: r * self.s, height: r * self.s };
            let big = if to - from > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL };
            sink.AddArc(&D2D1_ARC_SEGMENT { point: on(to), size, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE, arcSize: big });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            let round = f.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND, ..Default::default() }, None)?;
            self.dc.DrawGeometry(&path, b, thick * self.s, &round);
            Ok(())
        }
    }
}

pub fn bluetooth_icon(p: &Pen, b: &ID2D1SolidColorBrush, x: f32, y: f32) -> Result<()> {
    let (w, h) = (4.6, 9.0);
    for (x0, y0, x1, y1) in [(0.0, -h, 0.0, h), (0.0, -h, w, -h / 2.0), (w, -h / 2.0, -w, h / 2.0), (0.0, h, w, h / 2.0), (w, h / 2.0, -w, -h / 2.0)] {
        p.line(x + x0, y + y0, x + x1, y + y1, 1.7, b);
    }
    Ok(())
}

/// A phone, its screen's arrow pointing down into it.
pub fn phone(p: &Pen, b: &ID2D1SolidColorBrush, x: f32, y: f32) -> Result<()> {
    p.ring(x - 6.6, y - 11.0, 13.2, 22.0, 3.6, 1.9, b);
    p.line(x - 1.5, y - 7.9, x + 1.5, y - 7.9, 1.5, b);
    p.line(x, y - 3.8, x, y + 4.6, 1.9, b);
    p.line(x, y + 4.9, x - 3.0, y + 1.9, 1.9, b);
    p.line(x, y + 4.9, x + 3.0, y + 1.9, 1.9, b);
    Ok(())
}

/// A cup of coffee, for staying awake.
pub fn cup(p: &Pen, b: &ID2D1SolidColorBrush, x: f32, y: f32) -> Result<()> {
    p.round(x - 8.5, y - 3.0, 13.0, 10.5, 3.4, b);
    p.round(x - 8.5, y - 3.0, 13.0, 4.0, 0.6, b);
    p.arc(x + 4.8, y + 1.4, 3.3, -80.0, 80.0, 1.7, b)?;
    for dx in [-5.0f32, -1.8, 1.4] {
        p.line(x + dx, y - 6.0, x + dx, y - 8.8, 1.5, b);
    }
    Ok(())
}

/// Half light, half dark; the filled half turns as `on` goes to 1.
pub fn half_moon(p: &Pen, b: &ID2D1SolidColorBrush, x: f32, y: f32, on: f32) -> Result<()> {
    let r = 10.5;
    p.circle(x, y, r, 1.8, b);
    unsafe {
        let f = p.dc.GetFactory()?;
        let path = f.CreatePathGeometry()?;
        let sink = path.Open()?;
        let a = (90.0 + 180.0 * on).to_radians();
        let end = |a: f32| p.at(x + r * a.cos(), y + r * a.sin());
        sink.BeginFigure(end(a + std::f32::consts::PI), D2D1_FIGURE_BEGIN_FILLED);
        let size = D2D_SIZE_F { width: r * p.s, height: r * p.s };
        sink.AddArc(&D2D1_ARC_SEGMENT { point: end(a), size, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE, arcSize: D2D1_ARC_SIZE_SMALL });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        p.dc.FillGeometry(&path, b, None);
    }
    Ok(())
}

/// Four corners around a circle: a picture of the screen.
pub fn viewfinder(p: &Pen, b: &ID2D1SolidColorBrush, x: f32, y: f32) {
    let (w, h, l) = (11.0, 9.0, 4.5);
    for sx in [-1.0f32, 1.0] {
        for sy in [-1.0f32, 1.0] {
            p.line(x + sx * w, y + sy * h, x + sx * (w - l), y + sy * h, 1.8, b);
            p.line(x + sx * w, y + sy * h, x + sx * w, y + sy * (h - l), 1.8, b);
        }
    }
    p.disc(x, y, 4.0, b);
}

/// The display's sun, its rays longer when brighter.
pub fn sun(p: &Pen, b: &ID2D1SolidColorBrush, x: f32, y: f32, k: f32) {
    p.disc(x, y, 3.6 * k, b);
    for i in 0..8 {
        let (s, c) = (i as f32 * 45.0f32).to_radians().sin_cos();
        p.line(x + c * 6.0 * k, y + s * 6.0 * k, x + c * 8.0 * k, y + s * 8.0 * k, 1.5 * k, b);
    }
}

/// A speaker with `waves`, or crossed out when fewer than none.
pub fn speaker(p: &Pen, b: &ID2D1SolidColorBrush, x: f32, y: f32, waves: i32) -> Result<()> {
    p.shape(&[(x - 5.0, y - 2.2), (x - 2.4, y - 2.2), (x + 1.4, y - 5.6), (x + 1.4, y + 5.6), (x - 2.4, y + 2.2), (x - 5.0, y + 2.2)], b)?;
    for i in 0..waves.max(0) {
        let r = 3.4 + i as f32 * 3.0;
        p.arc(x + 1.6, y, r, -42.0, 42.0, 1.4, b)?;
    }
    if waves < 0 {
        p.line(x - 6.5, y - 6.5, x + 6.0, y + 6.5, 1.5, b);
    }
    Ok(())
}

/// Windows side by side: the overview.
pub fn overview_icon(p: &Pen, b: &ID2D1SolidColorBrush, x: f32, y: f32) {
    p.ring(x - 11.0, y - 8.5, 13.0, 8.0, 2.2, 1.7, b);
    p.ring(x + 5.0, y - 8.5, 6.5, 8.0, 2.2, 1.7, b);
    p.ring(x - 11.0, y + 2.5, 6.5, 6.5, 2.0, 1.7, b);
    p.ring(x - 1.5, y + 2.5, 13.0, 6.5, 2.0, 1.7, b);
}

/// Two screens, one behind the other: show this one elsewhere.
pub fn cast(p: &Pen, b: &ID2D1SolidColorBrush, x: f32, y: f32) -> Result<()> {
    p.ring(x - 6.0, y - 3.0, 17.0, 11.5, 2.6, 1.7, b);
    p.line(x - 9.5, y + 4.0, x - 9.9, y + 4.0, 1.7, b);
    p.line(x - 11.0, y + 2.4, x - 11.0, y - 5.9, 1.7, b);
    p.arc(x - 8.4, y - 5.9, 2.6, 180.0, 270.0, 1.7, b)?;
    p.line(x - 8.4, y - 8.5, x + 3.4, y - 8.5, 1.7, b);
    p.arc(x + 3.4, y - 5.9, 2.6, 270.0, 355.0, 1.7, b)
}

pub fn padlock(p: &Pen, b: &ID2D1SolidColorBrush, x: f32, y: f32) -> Result<()> {
    p.round(x - 7.5, y - 1.5, 15.0, 11.5, 2.8, b);
    p.arc(x, y - 4.6, 4.8, 180.0, 360.0, 2.0, b)?;
    p.line(x - 4.8, y - 4.6, x - 4.8, y - 1.0, 2.0, b);
    p.line(x + 4.8, y - 4.6, x + 4.8, y - 1.0, 2.0, b);
    Ok(())
}

/// Do what a press asks for, outside any use of the panel.
fn act(s: Spot) {
    let staged = with(|c| c.sheet.stage.is_some()).unwrap_or(true);
    let v = with(|c| c.values.clone()).unwrap_or_default();
    // Things that open something else: the panel goes first.
    let away = |f: &dyn Fn()| {
        close(true);
        if !staged {
            f();
        }
    };
    match s {
        Spot::Wifi if v.wifi.is_some() => system::ask(Ask::Wifi(v.wifi != Some(true))),
        Spot::Bluetooth if v.bluetooth.is_some() => system::ask(Ask::Bluetooth(v.bluetooth != Some(true))),
        Spot::Wifi | Spot::WifiMore => away(&|| crate::launch("ms-availablenetworks:".into())),
        Spot::Bluetooth | Spot::BluetoothMore => away(&|| crate::launch("ms-settings:bluetooth".into())),
        Spot::Awake => {
            system::keep_awake(!system::awake());
            look_again();
        }
        Spot::Previous => system::ask(Ask::Previous),
        Spot::Play => system::ask(Ask::PlayPause),
        Spot::Next => system::ask(Ask::Next),
        Spot::Dark => {
            let dark = with(|c| {
                c.dark = !c.dark;
                c.fade();
                c.draw();
                c.dark
            });
            system::ask(Ask::Dark(dark.unwrap_or(false)));
        }
        Spot::Shot => away(&|| crate::launch("ms-screenclip:".into())),
        Spot::Mute => system::ask(Ask::Muted(!v.muted)),
        Spot::Outputs => {
            let what = with(|c| {
                c.choosing = c.values.outputs.len() > 0;
                c.outputs()
            });
            if let Some(Some((rows, at, scale))) = what {
                menu::open(rows, at, scale, on_pick);
            }
        }
        Spot::Overview => away(&crate::show_overview),
        Spot::Cast => away(&|| menubar::win_plus(VIRTUAL_KEY(b'K' as u16))),
        Spot::Phone => {
            close(true);
            crate::phonedrop::open();
        }
        Spot::Settings => {
            close(false);
            crate::settings::open(crate::settings::GENERAL);
        }
        Spot::Display | Spot::Sound => {}
    }
}

fn on_pick(p: Pick) {
    if let Pick::Item(id) = p {
        if id == 1 {
            close(false);
            if !with(|c| c.sheet.stage.is_some()).unwrap_or(true) {
                crate::launch("ms-settings:sound".into());
            }
        } else if let Some(Some(o)) = with(|c| c.values.outputs.get((id - 10) as usize).cloned()) {
            system::ask(Ask::Output(o.0));
        }
    }
    // See soon whether the keyboard came back here or went elsewhere.
    with(|c| unsafe {
        if c.sheet.open {
            SetTimer(c.sheet.hwnd, CLOSE_TIMER, 80, None);
        }
    });
}

unsafe extern "system" fn control_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = crate::mouse(lparam);
            with(|c| c.press(x, y));
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = crate::mouse(lparam);
            with(|c| c.drag(x, y));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            let s = with(|c| c.release(x, y)).flatten();
            let _ = ReleaseCapture();
            if let Some(s) = s {
                act(s);
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            with(|c| {
                if c.pressed.take().is_some() | c.held.take().is_some() {
                    c.draw();
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let mut p = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: (lparam.0 >> 16 & 0xFFFF) as i16 as i32 };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut p);
            let turned = (wparam.0 >> 16 & 0xFFFF) as i16 as f32 / 120.0;
            with(|c| c.wheel(p.x as f32, p.y as f32, turned));
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = VIRTUAL_KEY(wparam.0 as u16);
            if key == VK_ESCAPE {
                close(true);
            } else if let Some(s) = with(|c| c.key(key, GetKeyState(VK_SHIFT.0 as i32) < 0)).flatten() {
                act(s);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let left = (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE;
            if left && with(|c| c.sheet.open && !c.choosing && c.sheet.stage.is_none()).unwrap_or(false) {
                close(false);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                LOOK_TIMER => system::ask(Ask::Quick),
                FADE_TIMER => {
                    with(|c| c.fade_on());
                }
                CLOSE_TIMER => {
                    let _ = KillTimer(hwnd, CLOSE_TIMER);
                    let gone = with(|c| {
                        c.choosing = menu::is_open();
                        !c.choosing && c.sheet.stage.is_none() && GetForegroundWindow() != hwnd
                    });
                    if gone == Some(true) {
                        close(false);
                    }
                }
                id => {
                    with(|c| c.sheet.timer(id));
                }
            }
            LRESULT(0)
        }
        WM_CONTROL_GLASS => {
            with(|c| c.sheet.frame());
            LRESULT(0)
        }
        WM_CONTROL_NEWS => {
            with(|c| c.news());
            crate::system_news();
            LRESULT(0)
        }
        WM_CONTROL_TOGGLE => {
            toggle();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_left() {
        let all = [(7199, "2 h left"), (7100, "1 h 59 min left"), (3599, "1 h left"), (90, "2 min left"), (1, "1 min left"), (0, "1 min left")];
        for (secs, says) in all {
            assert_eq!(super::left(secs), says);
        }
    }

    #[test]
    fn pieces_keep_apart_and_line_up() {
        for display in [true, false] {
            let all = pieces(display);
            for (i, a) in all.iter().enumerate() {
                assert!(a.0 >= 0.0 && a.0 + a.2 <= W + 0.01);
                for b in &all[i + 1..] {
                    let apart = a.0 + a.2 + G <= b.0 + 0.01 || b.0 + b.2 + G <= a.0 + 0.01 || a.1 + a.3 + G <= b.1 + 0.01 || b.1 + b.3 + G <= a.1 + 0.01;
                    assert!(apart, "{a:?} {b:?}");
                }
            }
            assert!(all.len() <= crate::lens::MOST);
        }
        assert_eq!(height(true) - height(false), U + G);
    }

    #[test]
    fn everything_pressed_is_on_glass() {
        for display in [true, false] {
            let all = pieces(display);
            for (s, b) in spots(display) {
                assert!(all.iter().any(|p| b.0 >= p.0 && b.1 >= p.1 && b.0 + b.2 <= p.0 + p.2 + 0.01 && b.1 + b.3 <= p.1 + p.3 + 0.01), "{s:?}");
            }
        }
        assert_eq!(spot(33.0, 33.0, true), Some(Spot::Wifi));
        assert_eq!(spot(100.0, 33.0, true), Some(Spot::WifiMore));
        assert_eq!(spot(W / 2.0, row(3) + 44.0, true), Some(Spot::Display));
        assert_eq!(spot(W / 2.0, row(3) + 44.0, false), Some(Spot::Sound));
        assert_eq!(spot(W - 1.0, row(5) + 33.0, true), Some(Spot::Settings));
        assert_eq!(spot(2.0 * U + G + 5.0, 10.0, true), None);
    }

    #[test]
    fn a_level_runs_its_whole_track() {
        assert_eq!(level(TRACK.0), 0.0);
        assert_eq!(level(TRACK.1), 1.0);
        assert!((level((TRACK.0 + TRACK.1) / 2.0) - 0.5).abs() < 1e-4);
    }
}
