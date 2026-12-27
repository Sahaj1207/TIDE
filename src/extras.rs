//! Background apps' icons, in the Menu Bar as a Mac's menu extras are.
//!
//! They come from the taskbar's stand-in (standin.rs) while Windows'
//! taskbar is hidden. Those Windows keeps on the taskbar stand in the bar;
//! the others are behind the arrow beside them, by name. Settings > Menu
//! Bar changes which is which (extras.tsv). A click goes to the app just as
//! the taskbar would send it, and the app shows its own window or menu.

use crate::standin::{self, Said};
use crate::{info, only_staged, tasks};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use windows::core::GUID;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Shell::{NIF_GUID, NIF_ICON, NIF_MESSAGE, NIF_STATE, NIF_TIP, NIM_DELETE, NIM_SETVERSION, NIN_SELECT, NIS_HIDDEN};
use windows::Win32::UI::WindowsAndMessaging::*;

/// An icon's picture: premultiplied BGRA, `size` x `size`.
#[derive(PartialEq)]
pub struct Picture {
    pub size: u32,
    pub bgra: Vec<u8>,
    /// One colour, black or white: drawn in the bar's own ink, as a Mac's
    /// are, or it would vanish on a wallpaper as bright as itself.
    pub plain: bool,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Picture({})", self.size)
    }
}

/// Which program an icon is of.
type App = String;

#[derive(Clone, Debug)]
pub struct Extra {
    /// TIDE's own number for it.
    pub id: u32,
    pub name: String,
    pub picture: Arc<Picture>,
    /// Stands in the bar, not behind the arrow.
    pub kept: bool,
    pub app: App,
}

#[cfg(test)]
impl Extra {
    pub fn blank() -> Extra {
        Extra { id: 0, name: String::new(), picture: Arc::new(Picture { size: 1, bgra: vec![0; 4], plain: false }), kept: false, app: String::new() }
    }
}

/// An icon as its program last told it.
#[derive(Default)]
struct Icon {
    id: u32,
    hwnd: u32,
    uid: u32,
    guid: u128,
    callback: u32,
    version: u32,
    tip: String,
    hidden: bool,
    picture: Option<Arc<Picture>>,
    app: App,
    /// Windows keeps it on the taskbar.
    promoted: bool,
    /// Where it's drawn, desktop px.
    at: Option<RECT>,
}

#[derive(Default)]
struct Known {
    icons: Vec<Icon>,
    next: u32,
    /// Programs' names, once looked up.
    names: HashMap<App, String>,
    /// What the user chose: in the bar or not.
    chosen: Option<HashMap<App, bool>>,
    tell: Option<(isize, u32)>,
    told: bool,
    /// The stage's own.
    pretend: bool,
}

static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

fn known() -> MutexGuard<'static, Option<Known>> {
    let mut k = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    k.get_or_insert_with(Known::default);
    k
}

fn with<R>(f: impl FnOnce(&mut Known) -> R) -> R {
    f(known().as_mut().unwrap())
}

impl Known {
    /// Tell the Menu Bar, once until it looks.
    fn say(&mut self) {
        if let (Some((hwnd, message)), false) = (self.tell, self.told) {
            self.told = true;
            unsafe { PostMessageW(HWND(hwnd), message, WPARAM(0), LPARAM(0)) };
        }
    }

    fn find(&self, s: &Said) -> Option<usize> {
        self.icons.iter().position(|i| if s.guid != 0 && i.guid != 0 { s.guid == i.guid } else { s.hwnd == i.hwnd && s.uid == i.uid })
    }

    fn chosen(&mut self) -> &mut HashMap<App, bool> {
        let pretend = self.pretend;
        self.chosen.get_or_insert_with(|| if pretend { HashMap::new() } else { parse(&std::fs::read_to_string(file()).unwrap_or_default()) })
    }

    fn list(&mut self) -> Vec<Extra> {
        let chosen = self.chosen().clone();
        let mut all: Vec<Extra> = self
            .icons
            .iter()
            .filter(|i| !i.hidden && i.callback != 0)
            .filter_map(|i| {
                let app = self.names.get(&i.app).cloned();
                let name = title(&i.tip, app.as_deref(), &i.app);
                Some(Extra { id: i.id, name, picture: i.picture.clone()?, kept: chosen.get(&i.app).copied().unwrap_or(i.promoted), app: i.app.clone() })
            })
            .collect();
        // The same place every day, whichever app starts first.
        all.sort_by(|a, b| (&a.app, a.id).cmp(&(&b.app, b.id)));
        all
    }
}

/// An icon's name in the menu: the first line of what the app says about
/// it, as pointing at it on the taskbar shows, or the app's own name.
fn title(tip: &str, app: Option<&str>, exe: &str) -> String {
    let first = tip.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let stem = || exe.rsplit('\\').next().unwrap_or(exe).trim_end_matches(".exe").to_string();
    let name = if first.is_empty() { app.map(String::from).unwrap_or_else(stem) } else { first.to_string() };
    if name.chars().count() <= 60 { name } else { name.chars().take(59).chain(['…']).collect() }
}

/// Windows' own icons that the Menu Bar and Control Center have already:
/// volume, network, power, and Windows' health (7820ae73 to 76).
fn have_already(guid: u128) -> bool {
    (0x7820_ae73..=0x7820_ae76).any(|n| guid == memory(GUID::from_values(n, 0x23e3, 0x4229, [0x82, 0xc1, 0xe4, 0x1c, 0xb6, 0x7d, 0x5b, 0x9c])))
}

/// A program told something about its icon; it waits while this runs.
pub fn news(what: u32, s: Said) {
    if what == NIM_DELETE.0 {
        with(|k| {
            if let Some(i) = k.find(&s) {
                k.icons.remove(i);
                k.say();
            }
        });
        return;
    }
    let has = |f: u32| s.flags & f != 0;
    // The slow part, before anyone else has to wait.
    let picture = (has(NIF_ICON.0) && s.icon != 0).then(|| picture_of(HICON(s.icon as i32 as isize))).flatten();
    let look_up = with(|k| {
        let (at, new) = match k.find(&s) {
            Some(i) => (i, false),
            None if what == NIM_SETVERSION.0 || s.hwnd == 0 || have_already(s.guid) => return None,
            None => {
                k.next += 1;
                k.icons.push(Icon { id: k.next, hwnd: s.hwnd, uid: s.uid, ..Default::default() });
                (k.icons.len() - 1, true)
            }
        };
        let i = &mut k.icons[at];
        if what == NIM_SETVERSION.0 {
            i.version = if s.version <= 4 { s.version } else { i.version };
            return None;
        }
        let mut seen = new;
        if s.hwnd != 0 {
            (i.hwnd, i.uid) = (s.hwnd, s.uid);
        }
        if has(NIF_GUID.0) {
            i.guid = s.guid;
        }
        if has(NIF_MESSAGE.0) {
            i.callback = s.callback;
        }
        if has(NIF_TIP.0) && i.tip != s.tip {
            i.tip = s.tip.clone();
            seen = true;
        }
        if has(NIF_STATE.0) && s.state_mask & NIS_HIDDEN.0 != 0 {
            let hidden = s.state & NIS_HIDDEN.0 != 0;
            seen |= hidden != i.hidden;
            i.hidden = hidden;
        }
        if let Some(p) = picture {
            if i.picture.as_deref() != Some(&p) {
                i.picture = Some(Arc::new(p));
                seen = true;
            }
        }
        let id = i.id;
        if seen {
            k.say();
        }
        new.then_some((id, s.hwnd, s.uid, s.guid))
    });
    if let Some((id, hwnd, uid, guid)) = look_up {
        std::thread::spawn(move || {
            let app = tasks::program_of(HWND(hwnd as isize)).unwrap_or_default();
            let promoted = promoted(&app, uid, guid);
            let named = with(|k| k.names.contains_key(&app));
            let name = if named { None } else { tasks::described(&app) };
            with(|k| {
                if let Some(n) = name {
                    k.names.insert(app.clone(), n);
                }
                if let Some(i) = k.icons.iter_mut().find(|i| i.id == id) {
                    (i.app, i.promoted) = (app, promoted);
                }
                k.say();
            });
        });
    }
}

/// Where an icon is, for the app that asks: its top left, or its size.
pub fn place(which: u32, s: &Said) -> Option<(i32, i32)> {
    let r = with(|k| k.find(s).and_then(|i| k.icons[i].at))?;
    match which {
        1 => Some((r.left, r.top)),
        2 => Some((r.right - r.left, r.bottom - r.top)),
        _ => None,
    }
}

/// The Menu Bar drew them here (and those behind the arrow at the arrow).
pub fn placed(at: &[(u32, RECT)]) {
    with(|k| {
        for i in &mut k.icons {
            i.at = at.iter().find(|a| a.0 == i.id).map(|a| a.1);
        }
    });
}

/// Every icon there is to show, in order.
pub fn list() -> Vec<Extra> {
    with(|k| {
        k.told = false;
        k.list()
    })
}

/// Who's told when they change.
pub fn tell(hwnd: HWND, message: u32) {
    with(|k| {
        k.tell = (hwnd.0 != 0).then_some((hwnd.0, message));
        k.told = false;
    });
}

/// TIDE is quitting: the taskbar takes over again.
pub fn quit() {
    standin::end();
}

/// None are known any more.
pub fn clear() {
    with(|k| {
        if !k.pretend {
            k.icons.clear();
            k.say();
        }
    });
}

/// Apps that ended without taking their icon along.
pub fn prune() {
    with(|k| {
        let n = k.icons.len();
        if !k.pretend {
            k.icons.retain(|i| unsafe { IsWindow(HWND(i.hwnd as isize)) }.as_bool());
        }
        if k.icons.len() != n {
            k.say();
        }
    });
}

/// Stand in for the taskbar if there's use for it: it's hidden, and the
/// Menu Bar has the icons in its place.
pub fn follow() {
    let p = crate::prefs::get();
    if crate::on_stage() {
        return;
    }
    if p.menu_bar && p.extras && crate::taskbar::wanted() {
        // After what's under way with the taskbar.
        crate::taskbar::then(standin::start);
    } else {
        crate::taskbar::then(standin::stop);
    }
}

// Which stand in the bar.

fn file() -> std::path::PathBuf {
    crate::index::usage_path().with_file_name("extras.tsv")
}

fn parse(text: &str) -> HashMap<App, bool> {
    text.lines().filter_map(|l| l.split_once('\t')).filter_map(|(app, v)| Some((app.to_string(), match v.trim() { "1" => true, "0" => false, _ => return None }))).collect()
}

fn write(chosen: &HashMap<App, bool>) -> String {
    let mut lines: Vec<String> = chosen.iter().map(|(app, on)| format!("{app}\t{}\n", *on as u8)).collect();
    lines.sort();
    format!("# TIDE: background apps in the Menu Bar (1), or behind its arrow (0)\n{}", lines.concat())
}

/// The programs with an icon now: a name, and whether it's in the bar.
pub fn apps() -> Vec<(App, String, bool)> {
    with(|k| {
        let mut out: Vec<(App, String, bool)> = Vec::new();
        for e in k.list() {
            if !out.iter().any(|o| o.0 == e.app) {
                let name = k.names.get(&e.app).cloned().unwrap_or(e.name);
                out.push((e.app, name, e.kept));
            }
        }
        out.sort_by_key(|o| o.1.to_lowercase());
        out
    })
}

pub fn keep(app: &str, on: bool) {
    let text = with(|k| {
        k.chosen().insert(app.to_string(), on);
        k.say();
        let text = write(k.chosen());
        (!k.pretend).then_some(text)
    });
    if let Some(t) = text {
        if let Err(e) = std::fs::write(file(), t) {
            crate::elog!("background apps: {e}");
        }
    }
}

/// Does Windows keep this icon on the taskbar? It notes that by the
/// program's path and the icon's number or GUID.
fn promoted(app: &str, uid: u32, guid: u128) -> bool {
    use windows::Win32::System::Registry::*;
    const KEY: &str = "Control Panel\\NotifyIconSettings";
    let wide = |s: &str| windows::core::HSTRING::from(s);
    let mut all = Vec::new();
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &wide(KEY), 0, KEY_READ, &mut root).is_err() {
            return false;
        }
        for i in 0..2000 {
            let (mut name, mut n) = ([0u16; 64], 64u32);
            if RegEnumKeyExW(root, i, windows::core::PWSTR(name.as_mut_ptr()), &mut n, None, windows::core::PWSTR::null(), None, None).is_err() {
                break;
            }
            let key = wide(&format!("{KEY}\\{}", String::from_utf16_lossy(&name[..n as usize])));
            let word = |what: &str| {
                let (mut v, mut size) = (0u32, 4u32);
                RegGetValueW(HKEY_CURRENT_USER, &key, &wide(what), RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as *mut _), Some(&mut size)).is_ok().then_some(v)
            };
            let text = |what: &str| {
                let (mut v, mut size) = ([0u16; 600], 1200u32);
                RegGetValueW(HKEY_CURRENT_USER, &key, &wide(what), RRF_RT_REG_SZ, None, Some(v.as_mut_ptr() as *mut _), Some(&mut size)).is_ok().then(|| words(&v))
            };
            all.push(Noted { path: text("ExecutablePath").unwrap_or_default().to_lowercase(), uid: word("UID"), guid: text("IconGuid").and_then(|g| guid_of(&g)), on: word("IsPromoted") == Some(1) });
        }
        RegCloseKey(root);
    }
    noted(&all, app, uid, guid)
}

fn words(v: &[u16]) -> String {
    String::from_utf16_lossy(&v[..v.iter().position(|c| *c == 0).unwrap_or(v.len())])
}

struct Noted {
    path: String,
    uid: Option<u32>,
    guid: Option<u128>,
    on: bool,
}

fn noted(all: &[Noted], app: &str, uid: u32, guid: u128) -> bool {
    // Known folders are written as "{GUID}\rest".
    let same = |p: &str| !p.is_empty() && !app.is_empty() && (p == app || (p.starts_with('{') && p.find('}').is_some_and(|i| p.len() > i + 2 && app.ends_with(&p[i + 1..]))));
    let of_app: Vec<&Noted> = all.iter().filter(|n| same(&n.path)).collect();
    let this = of_app.iter().find(|n| if guid != 0 { n.guid == Some(guid) } else { n.uid == Some(uid) && n.guid.is_none() });
    match this {
        Some(n) => n.on,
        // Some programs number their icon anew each time.
        None => of_app.iter().any(|n| n.on),
    }
}

/// "{7820AE73-23E3-...}" as it is in memory.
fn guid_of(s: &str) -> Option<u128> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let v = u128::from_str_radix(&hex, 16).ok().filter(|_| hex.len() == 32)?;
    Some(memory(GUID::from_u128(v)))
}

fn memory(g: GUID) -> u128 {
    let mut b = [0u8; 16];
    b[..4].copy_from_slice(&g.data1.to_le_bytes());
    b[4..6].copy_from_slice(&g.data2.to_le_bytes());
    b[6..8].copy_from_slice(&g.data3.to_le_bytes());
    b[8..].copy_from_slice(&g.data4);
    u128::from_le_bytes(b)
}

// Clicks.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    Down,
    Double,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// What the taskbar sends an app for a press, by the version it asked for.
fn events(b: Button, p: Press, version: u32) -> Vec<u32> {
    let one = match (b, p) {
        (Button::Left, Press::Down) => WM_LBUTTONDOWN,
        (Button::Left, Press::Double) => WM_LBUTTONDBLCLK,
        (Button::Left, Press::Up) => WM_LBUTTONUP,
        (Button::Right, Press::Down) => WM_RBUTTONDOWN,
        (Button::Right, Press::Double) => WM_RBUTTONDBLCLK,
        (Button::Right, Press::Up) => WM_RBUTTONUP,
        (Button::Middle, Press::Down) => WM_MBUTTONDOWN,
        (Button::Middle, Press::Double) => WM_MBUTTONDBLCLK,
        (Button::Middle, Press::Up) => WM_MBUTTONUP,
    };
    match (b, p) {
        (Button::Left, Press::Up) if version >= 3 => vec![one, NIN_SELECT],
        (Button::Right, Press::Up) if version >= 3 => vec![one, WM_CONTEXTMENU],
        _ => vec![one],
    }
}

/// How the event is packed: before version 4 the icon's number and the
/// event; from then on where the pointer is, and both together.
fn packed(version: u32, uid: u32, event: u32, (x, y): (i32, i32)) -> (usize, isize) {
    if version >= 4 {
        ((x as u16 as u32 | (y as u16 as u32) << 16) as usize, (event & 0xFFFF | (uid & 0xFFFF) << 16) as i32 as isize)
    } else {
        (uid as usize, event as isize)
    }
}

/// Press the icon for its app. The app does what it does on the taskbar.
pub fn press(id: u32, b: Button, p: Press) {
    if only_staged(&format!("send a background app a click ({b:?} {p:?})")) {
        return;
    }
    let Some((hwnd, callback, version, uid)) = with(|k| k.icons.iter().find(|i| i.id == id).map(|i| (HWND(i.hwnd as isize), i.callback, i.version, i.uid))) else { return };
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return prune();
        }
        let (mut at, mut pid) = (POINT::default(), 0);
        GetCursorPos(&mut at);
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        // So its window or menu may come to the front.
        AllowSetForegroundWindow(pid);
        for e in events(b, p, version) {
            let (w, l) = packed(version, uid, e, (at.x, at.y));
            if !SendNotifyMessageW(hwnd, callback, WPARAM(w), LPARAM(l)).as_bool() {
                info!("background apps: a click didn't get there: {}", windows::core::Error::from_win32().message());
            }
        }
    }
}

/// Press and let go: chosen in the arrow's menu.
pub fn click(id: u32, b: Button) {
    press(id, b, Press::Down);
    press(id, b, Press::Up);
}

// Pictures.

/// An icon's pixels: drawn on black and on white, which tells how much of
/// what's behind shows through, whatever kind of icon it is.
fn picture_of(icon: HICON) -> Option<Picture> {
    unsafe {
        let mut about = ICONINFO::default();
        if !GetIconInfo(icon, &mut about).as_bool() {
            return None;
        }
        let mut b = BITMAP::default();
        let coloured = !about.hbmColor.is_invalid();
        GetObjectW(if coloured { about.hbmColor } else { about.hbmMask }, std::mem::size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as *mut _));
        DeleteObject(about.hbmColor);
        DeleteObject(about.hbmMask);
        let n = b.bmWidth.clamp(0, 64);
        if n == 0 {
            return None;
        }
        let on = |colour: u8| -> Option<Vec<u8>> {
            let dc = CreateCompatibleDC(None);
            let head = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: n, biHeight: -n, biPlanes: 1, biBitCount: 32, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let made = CreateDIBSection(dc, &BITMAPINFO { bmiHeader: head, ..Default::default() }, DIB_RGB_COLORS, &mut bits, None, 0);
            let out = made.ok().filter(|_| !bits.is_null()).and_then(|bitmap| {
                let len = (n * n * 4) as usize;
                let old = SelectObject(dc, bitmap);
                std::ptr::write_bytes(bits as *mut u8, colour, len);
                let drawn = DrawIconEx(dc, 0, 0, icon, n, n, 0, None, DI_NORMAL).as_bool();
                GdiFlush();
                let px = std::slice::from_raw_parts(bits as *const u8, len).to_vec();
                SelectObject(dc, old);
                DeleteObject(bitmap);
                drawn.then_some(px)
            });
            DeleteDC(dc);
            out
        };
        let (black, white) = (on(0)?, on(255)?);
        let bgra = see_through(&black, &white);
        bgra.chunks(4).any(|p| p[3] != 0).then(|| Picture { size: n as u32, plain: is_plain(&bgra), bgra })
    }
}

/// Premultiplied BGRA from the same picture on black and on white.
fn see_through(black: &[u8], white: &[u8]) -> Vec<u8> {
    black
        .chunks(4)
        .zip(white.chunks(4))
        .flat_map(|(b, w)| {
            let through = (0..3).map(|i| w[i] as i32 - b[i] as i32).max().unwrap_or(0).clamp(0, 255);
            let a = 255 - through as u8;
            [b[0].min(a), b[1].min(a), b[2].min(a), a]
        })
        .collect()
}

/// All but black, or all but white.
fn is_plain(bgra: &[u8]) -> bool {
    let (mut solid, mut dark, mut light) = (0, 0, 0);
    for p in bgra.chunks(4).filter(|p| p[3] > 60) {
        let own = |i: usize| (p[i] as u32 * 255 / p[3] as u32).min(255);
        let (low, high) = (own(0).min(own(1)).min(own(2)), own(0).max(own(1)).max(own(2)));
        solid += 1;
        dark += (high <= 75) as u32;
        light += (low >= 195) as u32;
    }
    solid > 0 && dark.max(light) * 100 >= solid * 97
}

impl Picture {
    /// Its pixels, a plain one in `ink` (0 to 1: red, green, blue, alpha).
    pub fn inked(&self, ink: [f32; 4]) -> Vec<u8> {
        if !self.plain {
            return self.bgra.clone();
        }
        self.bgra.chunks(4).flat_map(|p| { let a = p[3] as f32 * ink[3]; [(ink[2] * a) as u8, (ink[1] * a) as u8, (ink[0] * a) as u8, a as u8] }).collect()
    }
}

// The stage's.

/// Made-up apps for the stand-in desktop: no one's own are ever shown.
pub fn pretend() {
    const N: i32 = 20;
    let draw = |colour: [u8; 3], inside: fn(f32, f32) -> f32| -> Arc<Picture> {
        let mut bgra = Vec::new();
        for y in 0..N {
            for x in 0..N {
                // From -1 to 1; `inside` is above 0 within the shape.
                let at = |v: i32| (v as f32 + 0.5) / N as f32 * 2.0 - 1.0;
                let a = (inside(at(x), at(y)) * N as f32 / 2.0 + 0.5).clamp(0.0, 1.0);
                bgra.extend([colour[2], colour[1], colour[0], 255].map(|c| (c as f32 * a) as u8));
            }
        }
        Arc::new(Picture { size: N as u32, plain: is_plain(&bgra), bgra })
    };
    let ring = |x: f32, y: f32| 0.16 - ((x * x + y * y).sqrt() - 0.68).abs();
    let cloud = |x: f32, y: f32| (0.42 - (x + 0.42).hypot(y - 0.18)).max(0.55 - (x - 0.08).hypot(y + 0.08)).max(0.38 - (x - 0.52).hypot(y - 0.22)).min(0.56 - y);
    let tile = |x: f32, y: f32| 0.86 - x.abs().max(y.abs()).max((x.abs() + y.abs()) * 0.62);
    let drop = |x: f32, y: f32| if y > 0.2 { 0.6 - x.hypot(y - 0.2) } else { 0.6 - x.abs() * 1.0 - (0.2 - y) * 0.5 };
    with(|k| {
        k.pretend = true;
        k.icons.clear();
        let all = [
            ("backup.exe", "Backup", "Backup: up to date", draw([52, 199, 89], tile), false),
            ("chat.exe", "Team Chat", "Team Chat\n2 new messages", draw([88, 86, 214], |x, y| 0.85 - x.hypot(y)), true),
            ("cloud.exe", "Cloud Drive", "Cloud Drive\nEverything is saved", draw([255, 255, 255], cloud), true),
            ("ink.exe", "Color Picker", "", draw([255, 149, 0], drop), false),
            ("mouse.exe", "Mouse Tools", "Mouse Tools, battery 74%", draw([0, 0, 0], ring), false),
        ];
        for (n, (app, name, tip, picture, promoted)) in all.into_iter().enumerate() {
            k.names.insert(app.into(), name.into());
            k.icons.push(Icon { id: n as u32 + 1, hwnd: 1, uid: n as u32, callback: WM_USER, version: 4, tip: tip.into(), picture: Some(picture), app: app.into(), promoted, ..Default::default() });
        }
        k.next = 100;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short_and_never_empty() {
        assert_eq!(title("Cloud\nUp to date", Some("Cloud Drive"), "c:\\a\\cloud.exe"), "Cloud");
        assert_eq!(title(" \r\n ", Some("Cloud Drive"), "c:\\a\\cloud.exe"), "Cloud Drive");
        assert_eq!(title("", None, "c:\\a\\cloud.exe"), "cloud");
        assert_eq!(title(&"é".repeat(100), None, "").chars().count(), 60);
    }

    #[test]
    fn clicks_are_the_taskbars() {
        use Button::*;
        assert_eq!(events(Left, Press::Up, 0), [WM_LBUTTONUP]);
        assert_eq!(events(Left, Press::Up, 4), [WM_LBUTTONUP, NIN_SELECT]);
        assert_eq!(events(Right, Press::Up, 3), [WM_RBUTTONUP, WM_CONTEXTMENU]);
        assert_eq!(events(Middle, Press::Double, 4), [WM_MBUTTONDBLCLK]);
        assert_eq!(packed(0, 70000, WM_LBUTTONUP, (5, 6)), (70000, 0x202));
        // A display to the left has points below 0.
        assert_eq!(packed(4, 9, WM_CONTEXTMENU, (-2, 6)), (0x0006_FFFE, 0x0009_007B));
    }

    #[test]
    fn windows_notes_are_matched() {
        let note = |path: &str, uid, guid, on| Noted { path: path.into(), uid, guid, on };
        let all = [
            note("{6d809377-6af0-444b-8957-a3773f02200e}\\cloud\\cloud.exe", Some(1), None, true),
            note("{6d809377-6af0-444b-8957-a3773f02200e}\\cloud\\cloud.exe", Some(2), None, false),
            note("c:\\chat\\chat.exe", Some(5), Some(77), true),
            note("", Some(1), None, true),
        ];
        let cloud = "c:\\program files\\cloud\\cloud.exe";
        assert!(noted(&all, cloud, 1, 0) && !noted(&all, cloud, 2, 0));
        // An icon numbered anew, of a program that's kept.
        assert!(noted(&all, cloud, 99, 0));
        assert!(noted(&all, "c:\\chat\\chat.exe", 0, 77));
        assert!(!noted(&all, "c:\\x\\notcloud.exe", 1, 0) && !noted(&all, "", 1, 0));
    }

    #[test]
    fn windows_own_icons_are_left_out() {
        assert!(have_already(guid_of("{7820AE74-23E3-4229-82C1-E41CB67D5B9C}").unwrap()));
        // Safely Remove Hardware isn't in the bar otherwise.
        assert!(!have_already(guid_of("{7820AE78-23E3-4229-82C1-E41CB67D5B9C}").unwrap()));
        assert!(!have_already(0) && guid_of("none").is_none());
    }

    #[test]
    fn choices_read_back() {
        let mut c = HashMap::new();
        c.insert("c:\\a b\\x.exe".to_string(), true);
        c.insert("c:\\y.exe".to_string(), false);
        assert_eq!(parse(&write(&c)), c);
        assert!(parse("# x\nnonsense\nc:\\z.exe\tmaybe\n").is_empty());
    }

    #[test]
    fn pictures_keep_what_shows_through() {
        // Clear; half of white; solid red.
        let black = [0, 0, 0, 0, 128, 128, 128, 0, 0, 0, 255, 0];
        let white = [255, 255, 255, 0, 255, 255, 255, 0, 0, 0, 255, 0];
        assert_eq!(see_through(&black, &white), [0, 0, 0, 0, 128, 128, 128, 128, 0, 0, 255, 255]);
        assert!(is_plain(&[250, 250, 250, 255, 0, 0, 0, 0, 100, 100, 100, 100]));
        assert!(is_plain(&[10, 10, 10, 255]) && !is_plain(&[0, 0, 255, 255]) && !is_plain(&[0; 8]));
        let p = Picture { size: 1, plain: true, bgra: vec![200, 200, 200, 200] };
        assert_eq!(p.inked([0.0, 0.0, 0.0, 1.0]), [0, 0, 0, 200]);
    }

    #[test]
    fn a_real_icon_has_a_picture() {
        let p = picture_of(unsafe { LoadIconW(None, windows::core::PCWSTR(32516 as *const u16)) }.unwrap()).unwrap();
        assert!(p.size >= 16 && !p.plain && p.bgra.len() == (p.size * p.size * 4) as usize);
        // Round: clear in the corner, solid in the middle.
        let at = |x: u32, y: u32| p.bgra[((y * p.size + x) * 4 + 3) as usize];
        let row = |y: u32| (0..p.size).map(|x| at(x, y)).collect::<Vec<_>>();
        assert!(at(0, 0) == 0 && at(p.size / 2, p.size / 5) >= 250, "{:?} {:?}", row(0), row(p.size / 5));
    }
}
