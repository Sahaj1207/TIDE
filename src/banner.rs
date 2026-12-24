//! A banner in the top right corner, as a Mac's notifications: a small
//! picture, a title, a line of text and perhaps one button. A click
//! anywhere else on it sends it away.

use crate::bar::Palette;
use crate::dockwin::{self, StageView};
use crate::glass::{Piece, Sheet, MARGIN};
use crate::kit::{rgba, Kit};
use crate::signs::{self, Sign};
use crate::{elog, menubar, prefs};
use std::cell::RefCell;
use std::rc::Rc;
use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::{DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_BANNER_GLASS: u32 = WM_APP + 65;
const GONE: usize = 1;
/// macOS's banner, points.
const W: f32 = 344.0;
const H: f32 = 66.0;
const RADIUS: f32 = 22.0;
const EDGE: f32 = 10.0;
const PICTURE: f32 = 38.0;
const BUTTON_H: f32 = 26.0;

pub struct Banner {
    pub sign: Sign,
    pub title: String,
    pub text: String,
    pub button: Option<(&'static str, fn())>,
    /// However it goes away.
    pub closed: Option<fn()>,
    /// Seconds; None: until it's clicked.
    pub stay: Option<u32>,
}

struct Shown {
    sheet: Sheet,
    now: Option<Banner>,
    /// The button, px in the window: left, top, right, bottom.
    button: Option<(f32, f32, f32, f32)>,
}

thread_local! {
    /// Made when there's first something to say.
    static PARTS: RefCell<Option<(Kit, Palette, Option<Rc<StageView>>, bool)>> = RefCell::new(None);
    static SHOWN: RefCell<Option<Shown>> = RefCell::new(None);
}

fn with<R>(f: impl FnOnce(&mut Shown) -> R) -> Option<R> {
    SHOWN.with(|c| c.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn start(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) {
    PARTS.with(|p| *p.borrow_mut() = Some((kit.clone(), palette, stage, false)));
}

pub fn set_liquid(on: bool) {
    PARTS.with(|p| {
        if let Some(p) = p.borrow_mut().as_mut() {
            p.3 = on;
        }
    });
    with(|s| s.sheet.set_liquid(on));
}

pub fn set_palette(palette: Palette) {
    PARTS.with(|p| {
        if let Some(p) = p.borrow_mut().as_mut() {
            p.1 = palette;
        }
    });
    with(|s| {
        s.sheet.set_palette(palette);
        if s.sheet.open {
            let _ = s.draw();
        }
    });
}

/// Show it, in place of the one there was. True on the stage, where
/// nothing makes a sound.
pub fn show(b: Banner) -> bool {
    let Some((kit, palette, stage, liquid)) = PARTS.with(|p| p.borrow().clone()) else { return true };
    let staged = stage.is_some();
    if SHOWN.with(|s| s.borrow().is_none()) {
        match Sheet::new(&kit, w!("TIDE.Banner"), w!("TIDE"), Some(banner_proc), "banner", WM_BANNER_GLASS, palette, stage) {
            Ok(mut sheet) => {
                sheet.focus = false;
                sheet.set_liquid(liquid);
                unsafe {
                    let ex = GetWindowLongW(sheet.hwnd, GWL_EXSTYLE) as u32;
                    SetWindowLongW(sheet.hwnd, GWL_EXSTYLE, (ex | WS_EX_NOACTIVATE.0) as i32);
                }
                SHOWN.with(|s| *s.borrow_mut() = Some(Shown { sheet, now: None, button: None }));
            }
            Err(e) => {
                elog!("banner: {}", e.message());
                return staged;
            }
        }
    }
    with(|s| {
        let stay = b.stay;
        s.now = Some(b);
        if let Err(e) = s.open() {
            elog!("banner: {}", e.message());
        }
        unsafe {
            let _ = KillTimer(s.sheet.hwnd, GONE);
            if let Some(secs) = stay {
                SetTimer(s.sheet.hwnd, GONE, secs * 1000, None);
            }
        }
    });
    staged
}

/// Whatever it says is over.
pub fn put_away() {
    close(false);
}

/// Away with it; `pressed`: by its button.
fn close(pressed: bool) {
    let Some(b) = with(|s| {
        s.sheet.hide();
        s.now.take()
    })
    .flatten() else {
        return;
    };
    if let Some(f) = b.closed {
        f();
    }
    if let Some((_, f)) = b.button.filter(|_| pressed) {
        f();
    }
}

impl Shown {
    fn open(&mut self) -> Result<()> {
        let (monitor, s) = dockwin::main_display();
        let area = self.sheet.stage.as_ref().map_or(monitor, |st| st.area);
        let m = (MARGIN * s).round();
        let (w, h) = ((W * s).round(), (H * s).round());
        let bar = if prefs::get().menu_bar { menubar::HEIGHT } else { 0.0 };
        let right = area.right - (EDGE * s) as i32;
        let top = area.top + ((bar + EDGE) * s) as i32;
        let window = RECT { left: right - (w + m) as i32, top: top - m as i32, right: right + m as i32, bottom: top + (h + m) as i32 };
        // It comes in from the side of the screen.
        self.sheet.from = Some((m + w, m + h / 2.0));
        self.sheet.lay(window, s, vec![Piece { x: m, y: m, w, h, r: RADIUS * s }])?;
        self.draw()?;
        self.sheet.show();
        Ok(())
    }

    fn draw(&mut self) -> Result<()> {
        let Some(b) = &self.now else { return Ok(()) };
        let s = self.sheet.scale;
        let m = (MARGIN * s).round();
        let kit = &self.sheet.kit;
        let title_f = kit.format(13.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let text_f = kit.format(12.5 * s, DWRITE_FONT_WEIGHT_NORMAL)?;
        let button_f = kit.format(12.5 * s, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let (w, h) = (W * s, H * s);
        let pad = 14.0 * s;
        let word = match b.button {
            Some((t, _)) => Some(kit.text(t, &button_f, 160.0 * s, BUTTON_H * s)?),
            None => None,
        };
        self.button = word.as_ref().map(|(_, tw)| {
            let bw = tw + 24.0 * s;
            let (l, t) = (m + w - pad - bw, m + (h - BUTTON_H * s) / 2.0);
            (l, t, l + bw, t + BUTTON_H * s)
        });
        let left = m + pad + (PICTURE + 11.0) * s;
        let room = self.button.map_or(m + w - pad, |b| b.0 - 10.0 * s) - left;
        let title = kit.text(&b.title, &title_f, room, 18.0 * s)?;
        let text = kit.text(&b.text, &text_f, room, 18.0 * s)?;
        let p = self.sheet.palette;
        let (sign, button) = (b.sign, self.button);
        self.sheet.draw(|dc| unsafe {
            let label = dc.CreateSolidColorBrush(&p.label, None)?;
            let soft = dc.CreateSolidColorBrush(&p.secondary, None)?;
            signs::icon(dc, sign, (m + pad).round(), (m + (h - PICTURE * s) / 2.0).round(), (PICTURE * s).round())?;
            let top = m + (h - 37.0 * s) / 2.0;
            dc.DrawTextLayout(D2D_POINT_2F { x: left, y: top }, &title.0, &label, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP);
            dc.DrawTextLayout(D2D_POINT_2F { x: left, y: top + 18.5 * s }, &text.0, &soft, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            if let (Some((l, t, r, b)), Some((word, tw))) = (button, &word) {
                let fill = dc.CreateSolidColorBrush(&if p.dark { rgba(1.0, 1.0, 1.0, 0.16) } else { rgba(0.0, 0.0, 0.0, 0.08) }, None)?;
                let round = (b - t) / 2.0;
                dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b }, radiusX: round, radiusY: round }, &fill);
                dc.DrawTextLayout(D2D_POINT_2F { x: l + (r - l - tw) / 2.0, y: t }, word, &label, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            Ok(())
        })
    }
}

unsafe extern "system" fn banner_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            let on = with(|s| s.button.is_some_and(|b| x >= b.0 && y >= b.1 && x <= b.2 && y <= b.3)).unwrap_or(false);
            close(on);
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_BANNER_GLASS => {
            with(|s| s.sheet.frame());
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == GONE => {
            let _ = KillTimer(hwnd, GONE);
            close(false);
            LRESULT(0)
        }
        WM_TIMER => {
            with(|s| s.sheet.timer(wparam.0));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
