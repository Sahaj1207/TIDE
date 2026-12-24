//! The welcome at TIDE's first start, as macOS greets with: what there is,
//! then the few choices worth making at once. Nothing is changed before
//! "Start Using TIDE" is pressed. `tide --welcome` shows it again.

use crate::bar::Palette;
use crate::dockwin::{self, StageView};
use crate::glass::{Piece, Sheet, MARGIN};
use crate::kit::{self, rgba, Kit};
use crate::signs::{self, Sign};
use crate::spring::Spring;
use crate::{elog, info, login, prefs, settings, taskbar, Pump};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;
use windows::core::{w, Result};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_WELCOME_GLASS: u32 = WM_APP + 66;
const WM_WELCOME_FRAME: u32 = WM_APP + 67;
const WM_MOUSELEAVE: u32 = 0x02A3;

/// Points.
const W: f32 = 560.0;
const H: f32 = 566.0;
const RADIUS: f32 = 32.0;
const ICON: f32 = 78.0;
const ICON_Y: f32 = 34.0;
const TITLE_Y: f32 = 122.0;
const SUBTITLE_Y: f32 = 160.0;
const ROWS_Y: f32 = 206.0;
const ROW_H: f32 = 67.0;
const LEFT: f32 = 58.0;
const PICTURE: f32 = 38.0;
const TEXT_X: f32 = LEFT + PICTURE + 16.0;
const SWITCH: (f32, f32) = (38.0, 18.0);
const BUTTON: (f32, f32) = (210.0, 36.0);
const BUTTON_Y: f32 = H - 30.0 - BUTTON.1;
/// How far a page moves as it comes and goes.
const SLIDE: f32 = 90.0;

struct Row {
    sign: Sign,
    title: &'static str,
    text: String,
}

fn row(sign: Sign, title: &'static str, text: impl Into<String>) -> Row {
    Row { sign, title, text: text.into() }
}

/// What the first page says.
fn features(shortcut: &str, overview: Option<&str>) -> [Row; 4] {
    [
        row(Sign::Search, "Search does it", format!("{shortcut} finds apps, files and sums, and does what you type: \u{201C}volume 40\u{201D}, \u{201C}left half\u{201D}, \u{201C}timer 10 min\u{201D}.")),
        row(Sign::Apps, "The Dock, just as on a Mac", "Rest the pointer on the bottom edge. Right-click an app for its windows and to keep it there."),
        row(Sign::Controls, "Menu Bar and Control Center", "The app\u{2019}s menus on the left. Wi-Fi, sound, brightness and what\u{2019}s playing on the right."),
        row(
            Sign::Overview,
            "Every window at a glance",
            match overview {
                Some(keys) => format!("{keys} spreads them all out. Ctrl+Alt and an arrow key puts a window on its half."),
                None => "Search \u{201C}all windows\u{201D} spreads them all out. Ctrl+Alt and an arrow key puts a window on its half.".into(),
            },
        ),
    ]
}

/// The second page's choices, by `CHOICES`.
fn choices() -> [Row; 4] {
    [
        row(Sign::Place(3), "Hide the Windows taskbar", "The Dock takes its place. The taskbar comes back whenever TIDE quits."),
        row(Sign::Sun, "Open TIDE at login", "So it\u{2019}s there when you are."),
        row(Sign::Clipboard, "Remember what you copy", "The last 8 hours, in memory only, never written to disk. Find it in Search."),
        row(Sign::Camera, "Show TIDE in screen recordings", "Windows leaves Liquid glass out of them. This uses Frosted glass, which shows."),
    ]
}

/// The settings behind the choices, and what on and off are.
const CHOICES: [(&str, f32, f32); 4] = [("taskbar", 1.0, 0.0), ("login", 1.0, 0.0), ("clips", 2.0, 0.0), ("glass", 1.0, 0.0)];

struct Welcome {
    sheet: Sheet,
    pump: Pump,
    last: Instant,
    /// 0 the first page, 1 the second.
    page: Spring,
    on: [bool; 4],
    knobs: [Spring; 4],
    over: bool,
    down: bool,
    tracking: bool,
}

struct Parts {
    kit: Kit,
    palette: Palette,
    stage: Option<Rc<StageView>>,
    liquid: bool,
}

thread_local! {
    static PARTS: RefCell<Option<Parts>> = RefCell::new(None);
    static WELCOME: RefCell<Option<Welcome>> = RefCell::new(None);
}

fn with<R>(f: impl FnOnce(&mut Welcome) -> R) -> Option<R> {
    WELCOME.with(|c| c.try_borrow_mut().ok()?.as_mut().map(f))
}

fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("TIDE"))
}

/// Whether TIDE was never here before, as nothing of its has been kept.
/// Asked before anything is.
pub fn brand_new() -> bool {
    folder().map_or(false, |d| !["dock.tsv", "prefs.tsv", "usage.tsv"].iter().any(|f| d.join(f).exists()))
}

/// Said already?
pub fn seen() -> bool {
    folder().map_or(true, |d| d.join("welcome").exists())
}

pub fn start(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) {
    PARTS.with(|p| *p.borrow_mut() = Some(Parts { kit: kit.clone(), palette, stage, liquid: false }));
}

pub fn set_liquid(on: bool) {
    PARTS.with(|p| {
        if let Some(p) = p.borrow_mut().as_mut() {
            p.liquid = on;
        }
    });
    with(|w| w.sheet.set_liquid(on));
}

pub fn set_palette(palette: Palette) {
    PARTS.with(|p| {
        if let Some(p) = p.borrow_mut().as_mut() {
            p.palette = palette;
        }
    });
    with(|w| {
        w.sheet.set_palette(palette);
        w.draw();
    });
}

/// Show it. `new`: with TIDE's own choices made; otherwise as things are.
pub fn open(new: bool) {
    if with(|w| w.sheet.open).unwrap_or(false) {
        return;
    }
    let made = PARTS.with(|p| {
        p.borrow().as_ref().map(|p| -> Result<Welcome> {
            let mut sheet = Sheet::new(&p.kit, w!("TIDE.Welcome"), w!("Welcome to TIDE"), Some(welcome_proc), "welcome", WM_WELCOME_GLASS, p.palette, p.stage.clone())?;
            sheet.set_liquid(p.liquid);
            sheet.denser = 0.42;
            let pump = Pump::start(sheet.hwnd, WM_WELCOME_FRAME);
            let now = prefs::get();
            let on = if new { [true, true, false, false] } else { [taskbar::wanted(), p.stage.is_none() && login::tide_is_on(), now.clips != 0, now.glass == 1] };
            let knob = |on: bool| {
                let mut s = Spring::new(0.22, 0.9).fine();
                s.snap(if on { 1.0 } else { 0.0 });
                s
            };
            Ok(Welcome { sheet, pump, last: Instant::now(), page: Spring::new(0.42, 0.92).fine(), on, knobs: on.map(knob), over: false, down: false, tracking: false })
        })
    });
    match made {
        Some(Ok(w)) => {
            let hwnd = w.sheet.hwnd;
            WELCOME.with(|c| *c.borrow_mut() = Some(w));
            let quiet = with(|w| {
                w.place();
                w.draw();
                w.sheet.show();
                w.sheet.stage.is_some()
            });
            if quiet == Some(false) {
                Sheet::take_keyboard(hwnd);
            }
            info!("welcome");
        }
        Some(Err(e)) => elog!("welcome: {}", e.message()),
        None => {}
    }
}

/// Away with it, for good.
fn close() {
    let Some((hwnd, previous, stage)) = with(|w| {
        w.pump.run(false);
        (w.sheet.hwnd, w.sheet.hide(), w.sheet.stage.is_some())
    }) else {
        return;
    };
    unsafe {
        if let (Some(p), false) = (previous, stage) {
            SetForegroundWindow(p);
        }
        SetTimer(hwnd, DONE, 400, None);
    }
    if !stage {
        if let Some(d) = folder() {
            let _ = std::fs::create_dir_all(&d);
            let _ = std::fs::write(d.join("welcome"), env!("CARGO_PKG_VERSION"));
        }
    }
}

const DONE: usize = 1;

/// The button: on to the choices, then make them so.
fn onward() {
    let Some((second, on, stage)) = with(|w| (w.page.target == 1.0, w.on, w.sheet.stage.is_some())) else { return };
    if !second {
        with(|w| {
            w.page.target = 1.0;
            w.over = false;
            w.go();
        });
        return;
    }
    close();
    let now = prefs::get();
    let was = [taskbar::wanted(), !stage && login::tide_is_on(), now.clips != 0, now.glass == 1];
    for (i, (name, yes, no)) in CHOICES.into_iter().enumerate() {
        if on[i] != was[i] {
            settings::set(name, if on[i] { yes } else { no }, false);
        }
    }
    // There it is.
    dockwin::try_out(false);
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

impl Welcome {
    fn place(&mut self) {
        let (monitor, s) = dockwin::main_display();
        let area = self.sheet.stage.as_ref().map_or(monitor, |st| st.area);
        let m = (MARGIN * s).round();
        let (w, h) = ((W * s).round(), (H * s).round());
        let left = (area.left + area.right) / 2 - (w / 2.0 + m) as i32;
        let top = area.top + ((area.bottom - area.top) as f32 * 0.44 - h / 2.0 - m) as i32;
        let window = RECT { left, top, right: left + (w + 2.0 * m) as i32, bottom: top + (h + 2.0 * m) as i32 };
        self.sheet.from = Some((m + w / 2.0, m + h / 2.0));
        if let Err(e) = self.sheet.lay(window, s, vec![Piece { x: m, y: m, w, h, r: RADIUS * s }]) {
            elog!("welcome: {}", e.message());
        }
    }

    fn go(&mut self) {
        if prefs::get().motion == 2 {
            self.page.snap(self.page.target);
            for k in &mut self.knobs {
                k.snap(k.target);
            }
            return self.draw();
        }
        if !self.pump.running() {
            self.last = Instant::now();
            self.pump.run(true);
        }
    }

    fn frame(&mut self) {
        let now = self.pump.beat();
        let dt = now.saturating_duration_since(self.last).as_secs_f32().clamp(0.001, 0.05);
        self.last = now;
        self.page.step(dt);
        for k in &mut self.knobs {
            k.step(dt);
        }
        if !self.page.moving() && !self.knobs.iter().any(|k| k.moving()) {
            self.pump.run(false);
        }
        self.draw();
    }

    /// A point in the window, in points from the glass's top left.
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let s = self.sheet.scale;
        let m = (MARGIN * s).round();
        ((x - m) / s, (y - m) / s)
    }

    fn on_button(&self, x: f32, y: f32) -> bool {
        let left = (W - BUTTON.0) / 2.0;
        (left..left + BUTTON.0).contains(&x) && (BUTTON_Y..BUTTON_Y + BUTTON.1).contains(&y)
    }

    fn choice_at(&self, x: f32, y: f32) -> Option<usize> {
        let i = ((y - ROWS_Y) / ROW_H).floor();
        (self.page.target == 1.0 && (LEFT - 14.0..W - LEFT + 14.0).contains(&x) && (0.0..4.0).contains(&i)).then_some(i as usize)
    }

    fn draw(&self) {
        if let Err(e) = self.paint() {
            elog!("welcome: {}", e.message());
        }
    }

    fn paint(&self) -> Result<()> {
        let s = self.sheet.scale;
        let m = (MARGIN * s).round();
        let k = &self.sheet.kit;
        let p = self.sheet.palette;
        let centred = |f: IDWriteTextFormat| -> Result<IDWriteTextFormat> {
            unsafe { f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)? };
            Ok(f)
        };
        let title_f = centred(k.format_in(w!("Segoe UI Variable Display"), 28.0 * s, DWRITE_FONT_WEIGHT_BOLD)?)?;
        let subtitle_f = centred(k.format(14.0 * s, DWRITE_FONT_WEIGHT_REGULAR)?)?;
        let button_f = centred(k.format(14.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?)?;
        let head_f = k.format(13.5 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let text_f = k.format(12.5 * s, DWRITE_FONT_WEIGHT_REGULAR)?;
        unsafe {
            text_f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            text_f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
        }
        let now = prefs::get();
        let staged = self.sheet.stage.is_some();
        let keys = if staged { Some(now.shortcut) } else { crate::shortcut() };
        let overview = if staged { false } else { crate::keys_taken().0 };
        let overview = prefs::OVERVIEW.get(now.overview as usize).copied().filter(|k| !overview && *k != "None");
        let first = features(keys.and_then(|n| prefs::SHORTCUT.get(n as usize).copied()).unwrap_or("Search"), overview);
        let second = choices();
        let t = self.page.value.clamp(0.0, 1.0);
        self.sheet.draw(|dc| unsafe {
            let ink = |c: D2D1_COLOR_F| dc.CreateSolidColorBrush(&c, None);
            let label = ink(p.label)?;
            let soft = ink(p.secondary)?;
            let accent = ink(D2D1_COLOR_F { a: 1.0, ..p.highlight() })?;
            let white = ink(rgba(1.0, 1.0, 1.0, 1.0))?;
            let well = ink(if p.dark { rgba(1.0, 1.0, 1.0, 0.20) } else { rgba(0.0, 0.0, 0.0, 0.14) })?;
            // The picture may lie anywhere on its surface.
            let mut was = Matrix3x2::default();
            dc.GetTransform(&mut was);
            dc.SetTransform(&(Matrix3x2::translation(m, m) * was));
            let px = |r: D2D_RECT_F| D2D_RECT_F { left: r.left * s, top: r.top * s, right: r.right * s, bottom: r.bottom * s };
            let round = |r: D2D_RECT_F, c: f32| D2D1_ROUNDED_RECT { rect: px(r), radiusX: c * s, radiusY: c * s };
            let text = |words: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, b: &ID2D1SolidColorBrush| -> Result<()> {
                let (l, _) = k.text(words, f, (r.right - r.left) * s, (r.bottom - r.top) * s)?;
                dc.DrawTextLayout(D2D_POINT_2F { x: (r.left * s).round(), y: (r.top * s).round() }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                Ok(())
            };
            kit::tide_icon(dc, ((W - ICON) / 2.0 * s).round(), (ICON_Y * s).round(), (ICON * s).round())?;

            for (n, rows) in [&first, &second].into_iter().enumerate() {
                // How much of this page there is: it goes before the other
                // comes, so words never lie over words.
                let here = if n == 0 { 1.0 - t } else { t };
                let clear = ((here - 0.45) / 0.55).clamp(0.0, 1.0);
                if clear <= 0.0 {
                    continue;
                }
                let x = if n == 0 { -SLIDE * t } else { SLIDE * (1.0 - t) };
                let layer = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: px(rect(-SLIDE, 0.0, W + 2.0 * SLIDE, H)),
                    geometricMask: std::mem::ManuallyDrop::new(None),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: clear,
                    opacityBrush: std::mem::ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                dc.PushLayer2(&layer, None);
                let drawn = (|| -> Result<()> {
                    let (title, subtitle) = if n == 0 { ("Welcome to TIDE", "Your PC, with the calm of a Mac.") } else { ("Make It Yours", "All of this can be changed later in TIDE Settings.") };
                    text(title, &title_f, rect(x, TITLE_Y, W, 38.0), &label)?;
                    text(subtitle, &subtitle_f, rect(x, SUBTITLE_Y, W, 22.0), &soft)?;
                    for (i, r) in rows.iter().enumerate() {
                        let y = ROWS_Y + i as f32 * ROW_H;
                        signs::icon(dc, r.sign, ((LEFT + x) * s).round(), ((y + 6.0) * s).round(), (PICTURE * s).round())?;
                        let right = if n == 0 { W - LEFT + 14.0 } else { W - LEFT - SWITCH.0 - 18.0 };
                        text(r.title, &head_f, rect(TEXT_X + x, y, right - TEXT_X, 20.0), &label)?;
                        text(&r.text, &text_f, rect(TEXT_X + x, y + 21.0, right - TEXT_X, 38.0), &soft)?;
                        if n == 1 {
                            let k = self.knobs[i].value.clamp(0.0, 1.0);
                            let (sw, sh) = SWITCH;
                            let (sx, sy) = (W - LEFT - sw + x, y + 16.0);
                            dc.FillRoundedRectangle(&round(rect(sx, sy, sw, sh), sh / 2.0), &well);
                            accent.SetOpacity(k);
                            dc.FillRoundedRectangle(&round(rect(sx, sy, sw, sh), sh / 2.0), &accent);
                            accent.SetOpacity(1.0);
                            let (kw, kh) = (22.0, sh - 4.0);
                            dc.FillRoundedRectangle(&round(rect(sx + 2.0 + k * (sw - 4.0 - kw), sy + 2.0, kw, kh), kh / 2.0), &white);
                        }
                    }
                    Ok(())
                })();
                dc.PopLayer();
                drawn?;
            }

            let button = round(rect((W - BUTTON.0) / 2.0, BUTTON_Y, BUTTON.0, BUTTON.1), BUTTON.1 / 2.0);
            dc.FillRoundedRectangle(&button, &accent);
            if self.over || self.down {
                let c = if self.down { rgba(0.0, 0.0, 0.0, 0.14) } else { rgba(1.0, 1.0, 1.0, 0.12) };
                dc.FillRoundedRectangle(&button, &ink(c)?);
            }
            let word = if self.page.target == 1.0 { "Start Using TIDE" } else { "Continue" };
            text(word, &button_f, rect((W - BUTTON.0) / 2.0, BUTTON_Y - 0.5, BUTTON.0, BUTTON.1), &white)?;
            dc.SetTransform(&was);
            Ok(())
        })
    }
}

unsafe extern "system" fn welcome_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let (x, y) = crate::mouse(lparam);
            with(|w| {
                if !w.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    w.tracking = TrackMouseEvent(&mut t).as_bool();
                }
                let (x, y) = w.at(x, y);
                let over = w.on_button(x, y);
                if over != w.over {
                    w.over = over;
                    w.draw();
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(|w| {
                w.tracking = false;
                if std::mem::take(&mut w.over) | std::mem::take(&mut w.down) {
                    w.draw();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = crate::mouse(lparam);
            with(|w| {
                let (x, y) = w.at(x, y);
                if w.on_button(x, y) {
                    w.down = true;
                    w.draw();
                } else if let Some(i) = w.choice_at(x, y) {
                    w.on[i] = !w.on[i];
                    w.knobs[i].target = if w.on[i] { 1.0 } else { 0.0 };
                    w.go();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            let pressed = with(|w| {
                let (x, y) = w.at(x, y);
                let pressed = std::mem::take(&mut w.down) && w.on_button(x, y);
                w.draw();
                pressed
            });
            if pressed == Some(true) {
                onward();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            match VIRTUAL_KEY(wparam.0 as u16) {
                VK_RETURN | VK_SPACE => onward(),
                VK_ESCAPE => close(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_WELCOME_GLASS => {
            with(|w| w.sheet.frame());
            LRESULT(0)
        }
        WM_WELCOME_FRAME => {
            with(|w| {
                w.pump.handled();
                if w.pump.running() {
                    w.frame();
                }
            });
            LRESULT(0)
        }
        // It's shown once: its memory goes with it.
        WM_TIMER if wparam.0 == DONE => {
            let _ = KillTimer(hwnd, DONE);
            if let Some(w) = WELCOME.with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.take())) {
                drop(w);
                DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            with(|w| w.sheet.timer(wparam.0));
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            with(|w| {
                if w.sheet.open {
                    w.place();
                    w.draw();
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
    fn every_choice_is_a_setting() {
        assert_eq!(choices().len(), CHOICES.len());
        for (name, yes, no) in CHOICES {
            assert_ne!(yes, no);
            if name != "taskbar" && name != "login" {
                assert!(prefs::Prefs::default().set(name, yes), "{name}");
            }
        }
    }

    #[test]
    fn rows_end_above_the_button() {
        assert!(ROWS_Y + 4.0 * ROW_H <= BUTTON_Y);
        assert!(features("Alt+Space", Some("Ctrl+Win+\u{2191}")).iter().all(|r| r.text.chars().count() < 130));
    }
}
