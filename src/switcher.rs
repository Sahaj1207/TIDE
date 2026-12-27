//! The app switcher: Alt+Tab as a Mac's Cmd+Tab. One big icon for each open
//! app, the one used last first, on a piece of glass in the middle of the
//! screen. Letting Alt go brings all of the chosen app's windows forward.
//!
//! The keys come from `keys.rs`. The panel never takes the keyboard, so the
//! app in front stays in front until another is chosen.

use crate::bar::Palette;
use crate::dock::on_grid;
use crate::dockwin::{self, OpenApp, StageView};
use crate::glass::{Piece, Sheet, MARGIN};
use crate::index::{Icon, Pixels, Worker};
use crate::keys::{self, Say};
use crate::kit::{rgba, Kit};
use crate::{elog, info, overview, prefs, tasks};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_MEDIUM;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("TIDE.Switcher");
const WM_SWITCHER_GLASS: u32 = WM_APP + 72;
const WM_SWITCHER_ICON: u32 = WM_APP + 73;
/// Alt+Tab let go sooner than this just goes there, ms: no panel flashes up.
const UP: usize = 1;
const UP_MS: u32 = 120;
/// Is Alt still held?
const HELD: usize = 2;
const HELD_MS: u32 = 300;

/// An icon's square, points; its drawn part is 824/1024 of that.
const SLOT: f32 = 128.0;
const SMALLEST: f32 = 40.0;
/// Around the row, and the name under it.
const PAD: f32 = 20.0;
const NAME_H: f32 = 26.0;
const NAME: f32 = 14.0;
const RADIUS: f32 = 38.0;
/// What's behind the chosen icon, of its square: its size and roundness.
const MARK: f32 = 0.985;
const MARK_R: f32 = 0.215;
/// The most of the screen's width it takes.
const WIDEST: f32 = 0.94;

struct Switcher {
    sheet: Sheet,
    worker: Worker,
    apps: Vec<OpenApp>,
    at: usize,
    /// Chosen with Alt still held; the panel may not be up yet.
    on: bool,
    /// The first app is the one in front.
    first_in_front: bool,
    icons: HashMap<Icon, Pixels>,
    asked: HashSet<Icon>,
    /// The pointer, when the panel came up under it.
    pointer: POINT,
    asked_at: Instant,
}

thread_local! {
    static SWITCHER: RefCell<Option<Switcher>> = RefCell::new(None);
}

fn with<R>(f: impl FnOnce(&mut Switcher) -> R) -> Option<R> {
    SWITCHER.with(|c| c.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn start(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) -> Result<()> {
    let mut sheet = Sheet::new(kit, CLASS, w!("TIDE"), Some(switcher_proc), "switcher", WM_SWITCHER_GLASS, palette, stage)?;
    sheet.focus = false;
    unsafe {
        let ex = GetWindowLongW(sheet.hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(sheet.hwnd, GWL_EXSTYLE, (ex | WS_EX_NOACTIVATE.0) as i32);
    }
    let worker = Worker::icons_only(sheet.hwnd, WM_SWITCHER_ICON);
    let now = Instant::now();
    SWITCHER.with(|s| {
        *s.borrow_mut() = Some(Switcher {
            sheet,
            worker,
            apps: Vec::new(),
            at: 0,
            on: false,
            first_in_front: false,
            icons: HashMap::new(),
            asked: HashSet::new(),
            pointer: POINT::default(),
            asked_at: now,
        })
    });
    Ok(())
}

pub fn set_liquid(on: bool) {
    with(|s| s.sheet.set_liquid(on));
}

pub fn set_palette(palette: Palette) {
    with(|s| {
        s.sheet.set_palette(palette);
        s.draw();
    });
}

/// Icons look another way from now on.
pub fn restyle() {
    with(|s| {
        s.icons.clear();
        s.asked.clear();
    });
    follow();
}

pub fn is_open() -> bool {
    with(|s| s.on).unwrap_or(false)
}

/// Apps opened or closed. Their icons are read now, so they're there when
/// they're wanted.
pub fn follow() {
    if !prefs::get().switcher {
        with(|s| {
            s.icons.clear();
            s.asked.clear();
        });
        return;
    }
    let apps = dockwin::open_apps();
    let gone = with(|s| {
        s.ask(&apps);
        s.on && {
            s.keep_up(apps);
            s.apps.is_empty()
        }
    });
    if gone == Some(true) {
        end();
    }
}

/// A key was pressed (or on the stage, `tide --press`).
pub fn say(what: Say) {
    match what {
        Say::Next | Say::Back | Say::NextHeld | Say::BackHeld => {
            let forward = matches!(what, Say::Next | Say::NextHeld);
            if !is_open() {
                return begin(forward);
            }
            with(|s| {
                s.at = step(s.at, s.apps.len(), forward, matches!(what, Say::NextHeld | Say::BackHeld));
                // A second press: it's being looked through.
                s.come_up();
                s.draw();
            });
        }
        Say::Done => done(),
        Say::Cancel => end(),
        Say::Quit => {
            if let Some(wins) = chosen() {
                tasks::quit(&wins);
            }
        }
        Say::Hide => {
            if let Some(wins) = chosen() {
                dockwin::hide_windows(&wins);
            }
        }
        Say::Windows => {
            let wins = chosen();
            end();
            if let Some(wins) = wins {
                tasks::earn_front();
                overview::open(Some(wins));
            }
        }
        Say::NextWindow | Say::BackWindow => tasks::next_window(&dockwin::front_windows(), what == Say::NextWindow),
        _ => {}
    }
}

/// The place after `at` of `n`: around the end, but a key held down stops
/// there.
fn step(at: usize, n: usize, forward: bool, held: bool) -> usize {
    match (n, forward) {
        (0, _) => 0,
        (_, true) if at + 1 < n => at + 1,
        (_, false) if at > 0 => at - 1,
        _ if held => at,
        (_, true) => 0,
        (_, false) => n - 1,
    }
}

/// Which app Alt+Tab goes to first: the one before the app in front, or the
/// last one used if none is (the desktop).
fn first(n: usize, in_front: bool, forward: bool) -> usize {
    match (n, forward) {
        (0 | 1, _) => 0,
        (_, false) => n - 1,
        (_, true) => in_front as usize,
    }
}

fn chosen() -> Option<Vec<HWND>> {
    with(|s| s.on.then(|| s.apps.get(s.at).map(|a| a.wins.clone())).flatten()).flatten()
}

fn begin(forward: bool) {
    let apps = dockwin::open_apps();
    if apps.is_empty() {
        keys::switching(false);
        return;
    }
    crate::menu::close(false);
    with(|s| {
        s.first_in_front = apps[0].in_front;
        s.at = first(apps.len(), s.first_in_front, forward);
        s.ask(&apps);
        s.apps = apps;
        s.on = true;
        s.asked_at = Instant::now();
        unsafe {
            SetTimer(s.sheet.hwnd, UP, UP_MS, None);
            if s.sheet.stage.is_none() {
                SetTimer(s.sheet.hwnd, HELD, HELD_MS, None);
            }
        }
    });
}

/// Go to the chosen app.
fn done() {
    let Some((wins, name, there)) = with(|s| s.on.then(|| s.apps.get(s.at).map(|a| (a.wins.clone(), a.name.clone(), s.at == 0 && s.first_in_front))).flatten()).flatten() else {
        return end();
    };
    end();
    // Back where it began: nothing moves, unless it was hidden meanwhile.
    if there && wins.iter().any(|w| !tasks::is_minimized(*w)) {
        return;
    }
    if crate::on_stage() {
        info!("switcher: would go to {name}, {} windows", wins.len());
    }
    tasks::earn_front();
    tasks::bring_forward(&wins);
}

/// Away, with nothing chosen.
fn end() {
    with(|s| {
        s.on = false;
        unsafe {
            let _ = KillTimer(s.sheet.hwnd, UP);
            let _ = KillTimer(s.sheet.hwnd, HELD);
        }
        s.sheet.hide();
    });
    keys::switching(false);
}

/// The row, points: an icon's square for `n` apps, and the whole width.
fn row(n: usize, room: f32) -> (f32, f32) {
    let n = n.max(1) as f32;
    let slot = ((room * WIDEST - 2.0 * PAD) / n).min(SLOT).max(SMALLEST);
    (slot, n * slot + 2.0 * PAD)
}

impl Switcher {
    /// px an icon is asked for: the panel shows them no bigger.
    fn size(&self) -> u32 {
        let (_, s) = dockwin::main_display();
        (SLOT * s).round() as u32
    }

    fn ask(&mut self, apps: &[OpenApp]) {
        let size = self.size();
        self.icons.retain(|i, p| p.size == size && apps.iter().any(|a| a.icon.as_ref() == Some(i)));
        for icon in apps.iter().filter_map(|a| a.icon.clone()) {
            if self.icons.contains_key(&icon) {
                continue;
            }
            if icon == Icon::Own {
                if let Ok(bgra) = crate::style::settings_icon(&self.sheet.kit, size) {
                    self.icons.insert(icon.clone(), Pixels { icon, size, bgra });
                }
            } else if self.asked.insert(icon.clone()) {
                self.worker.icon(icon, size);
            }
        }
    }

    /// Apps closed or opened with the panel up: the others stay where they
    /// are, and so does the choice.
    fn keep_up(&mut self, now: Vec<OpenApp>) {
        let was = self.apps.get(self.at).map(|a| a.key.clone());
        let mut left: Vec<OpenApp> = Vec::new();
        for a in &self.apps {
            left.extend(now.iter().find(|n| n.key == a.key).cloned());
        }
        for n in now {
            if !left.iter().any(|a| a.key == n.key) {
                left.push(n);
            }
        }
        if left.first().map(|a| &a.key) != self.apps.first().map(|a| &a.key) {
            self.first_in_front = false;
        }
        let same = left.len() == self.apps.len();
        self.apps = left;
        self.at = was.and_then(|k| self.apps.iter().position(|a| a.key == k)).unwrap_or(self.at).min(self.apps.len().saturating_sub(1));
        if self.sheet.open && !self.apps.is_empty() {
            if !same {
                if let Err(e) = self.lay() {
                    elog!("switcher: {}", e.message());
                }
                self.sheet.moved();
            }
            self.draw();
        }
    }

    fn lay(&mut self) -> Result<()> {
        let (monitor, s) = dockwin::main_display();
        let area = self.sheet.stage.as_ref().map_or(monitor, |st| st.area);
        let (_, w) = row(self.apps.len(), (area.right - area.left) as f32 / s);
        let (slot, _) = row(self.apps.len(), (area.right - area.left) as f32 / s);
        let (w, h) = ((w * s).round(), ((slot + 2.0 * PAD + NAME_H - 6.0) * s).round());
        let m = (MARGIN * s).round();
        let left = area.left + ((area.right - area.left) as f32 / 2.0 - w / 2.0) as i32 - m as i32;
        let top = area.top + ((area.bottom - area.top) as f32 / 2.0 - h / 2.0) as i32 - m as i32;
        let window = RECT { left, top, right: left + (w + 2.0 * m) as i32, bottom: top + (h + 2.0 * m) as i32 };
        self.sheet.from = None;
        let r = (RADIUS * s).min(h / 2.0 * 0.45);
        self.sheet.lay(window, s, vec![Piece { x: m, y: m, w, h, r }])
    }

    /// Show the panel, if it isn't up.
    fn come_up(&mut self) {
        unsafe {
            let _ = KillTimer(self.sheet.hwnd, UP);
        }
        if self.sheet.open || !self.on {
            return;
        }
        if let Err(e) = self.lay() {
            return elog!("switcher: {}", e.message());
        }
        self.pointer = crate::cursor();
        self.draw();
        self.sheet.show();
        info!("switcher: {} apps, up {:.0} ms after the key", self.apps.len(), self.asked_at.elapsed().as_secs_f32() * 1000.0);
    }

    /// The app at x, y px in the window.
    fn app_at(&self, x: f32, y: f32) -> Option<usize> {
        let p = self.sheet_piece()?;
        let s = self.sheet.scale;
        let slot = (p.w - 2.0 * PAD * s) / self.apps.len().max(1) as f32;
        let i = ((x - p.x - PAD * s) / slot).floor();
        (y >= p.y && y < p.y + p.h && i >= 0.0 && (i as usize) < self.apps.len()).then_some(i as usize)
    }

    fn sheet_piece(&self) -> Option<Piece> {
        let w = self.sheet.window;
        let m = (MARGIN * self.sheet.scale).round();
        (w.right > w.left).then(|| Piece { x: m, y: m, w: (w.right - w.left) as f32 - 2.0 * m, h: (w.bottom - w.top) as f32 - 2.0 * m, r: 0.0 })
    }

    fn draw(&self) {
        if !self.on || self.apps.is_empty() {
            return;
        }
        if let Err(e) = self.put() {
            elog!("switcher: {}", e.message());
        }
    }

    fn put(&self) -> Result<()> {
        let Some(p) = self.sheet_piece() else { return Ok(()) };
        let s = self.sheet.scale;
        let n = self.apps.len();
        let slot = (p.w - 2.0 * PAD * s) / n as f32;
        let top = p.y + PAD * s;
        let left = |i: usize| p.x + PAD * s + slot * i as f32;
        let kit = &self.sheet.kit;
        let f = kit.format(NAME * s, DWRITE_FONT_WEIGHT_MEDIUM)?;
        // As wide as it needs, but inside the glass.
        let most = p.w - 2.0 * PAD * s;
        let (name, wide) = kit.text(self.apps.get(self.at).map_or("", |a| &a.name), &f, most, NAME_H * s)?;
        let wide = wide.min(most);
        let name_x = (left(self.at) + slot / 2.0 - wide / 2.0).clamp(p.x + PAD * s, (p.x + p.w - PAD * s - wide).max(p.x + PAD * s));
        let palette = self.sheet.palette;
        self.sheet.draw(|dc| unsafe {
            let mark = dc.CreateSolidColorBrush(&if palette.dark { rgba(1.0, 1.0, 1.0, 0.17) } else { rgba(0.0, 0.0, 0.0, 0.11) }, None)?;
            let ink = dc.CreateSolidColorBrush(&palette.label, None)?;
            let inset = slot * (1.0 - MARK) / 2.0;
            let r = slot * MARK_R;
            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: left(self.at) + inset, top: top + inset, right: left(self.at) + slot - inset, bottom: top + slot - inset }, radiusX: r, radiusY: r }, &mark);
            for (i, app) in self.apps.iter().enumerate() {
                let hidden = !app.wins.is_empty() && app.wins.iter().all(|w| tasks::is_minimized(*w));
                let clear = if hidden { 0.55 } else { 1.0 };
                match app.icon.as_ref().and_then(|k| self.icons.get(k)).filter(|k| !k.bgra.is_empty()) {
                    Some(k) => {
                        let (from, to) = on_grid(&k.bgra, k.size, slot);
                        let what = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
                        let b = dc.CreateBitmap2(D2D_SIZE_U { width: k.size, height: k.size }, Some(k.bgra.as_ptr() as *const _), k.size * 4, &what)?;
                        let to = D2D_RECT_F { left: left(i) + to.left, top: top + to.top, right: left(i) + to.right, bottom: top + to.bottom };
                        dc.DrawBitmap2(&b, Some(&to), clear, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, Some(&from), None);
                    }
                    None => {
                        // Its icon isn't in yet: a plain tile holds its place.
                        let e = slot * 0.0977;
                        let r = slot * 0.18;
                        dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: left(i) + e, top: top + e, right: left(i) + slot - e, bottom: top + slot - e }, radiusX: r, radiusY: r }, &mark);
                    }
                }
            }
            dc.DrawTextLayout(D2D_POINT_2F { x: name_x.round(), y: (top + slot + 1.0 * s).round() }, &name, &ink, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            Ok(())
        })
    }
}

unsafe extern "system" fn switcher_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            let (x, y) = crate::mouse(lparam);
            let now = crate::cursor();
            with(|s| {
                // It came up under the pointer: that chooses nothing.
                let still = crate::on_stage() || (now.x - s.pointer.x).abs() + (now.y - s.pointer.y).abs() > 2;
                if let Some(i) = s.app_at(x, y).filter(|i| still && *i != s.at) {
                    s.at = i;
                    s.draw();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            if with(|s| s.app_at(x, y).map(|i| s.at = i)).flatten().is_some() {
                done();
            }
            LRESULT(0)
        }
        WM_SWITCHER_GLASS => {
            with(|s| s.sheet.frame());
            LRESULT(0)
        }
        WM_SWITCHER_ICON => {
            let p = *Box::from_raw(lparam.0 as *mut Pixels);
            with(|s| {
                s.asked.remove(&p.icon);
                s.icons.insert(p.icon.clone(), p);
                if s.sheet.open {
                    s.draw();
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == UP => {
            with(|s| s.come_up());
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == HELD => {
            // Alt went up where nothing hears it (the lock screen).
            if GetAsyncKeyState(VK_MENU.0 as i32) >= 0 {
                end();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            with(|s| s.sheet.timer(wparam.0));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_around_but_stops_when_held() {
        assert_eq!(step(0, 4, true, false), 1);
        assert_eq!(step(3, 4, true, false), 0);
        assert_eq!(step(3, 4, true, true), 3);
        assert_eq!(step(0, 4, false, false), 3);
        assert_eq!(step(0, 4, false, true), 0);
        assert_eq!(step(2, 4, false, false), 1);
        assert_eq!(step(0, 1, true, false), 0);
        assert_eq!(step(0, 0, true, false), 0);
    }

    #[test]
    fn first_goes_to_the_app_before() {
        assert_eq!(first(5, true, true), 1);
        // From the desktop, to the last app used.
        assert_eq!(first(5, false, true), 0);
        assert_eq!(first(5, true, false), 4);
        assert_eq!(first(1, true, true), 0);
        assert_eq!(first(0, false, true), 0);
    }

    #[test]
    fn a_long_row_still_fits() {
        assert_eq!(row(4, 1512.0), (SLOT, 4.0 * SLOT + 2.0 * PAD));
        for n in 1..34 {
            let (slot, w) = row(n, 1512.0);
            assert!(slot >= SMALLEST && slot <= SLOT);
            assert!(w <= 1512.0 * WIDEST + 0.01, "{n} apps: {w}");
        }
    }
}
