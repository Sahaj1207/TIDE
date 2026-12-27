//! Phone Drop: files between this PC and a phone, with nothing to install
//! on the phone and no account. The panel shows a code; the phone's camera
//! opens the page behind it (beam.html), which sends and saves files over
//! the network both are on. beam.rs carries them; this is the panel.
//!
//! The PC only listens while the panel is open, or until what's on its way
//! has arrived. Every opening has a code of its own.

use crate::bar::Palette;
use crate::beam::{self, Beam, Group, Now, Offered, Scene, Setup};
use crate::control::Pen;
use crate::dockwin::{self, StageView, WM_MOUSELEAVE};
use crate::drops::{self, Drag};
use crate::glass::{Piece, Sheet, MARGIN};
use crate::helper::{self, What};
use crate::kit::{rgba, Kit};
use crate::net::{self, Door};
use crate::preview::size_text;
use crate::qr::{self, Qr};
use crate::sight::Sight;
use crate::signs::{self, Sign};
use crate::spring::Spring;
use crate::{banner, elog, info, prefs, Pump};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{w, Result, PCWSTR, PWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("TIDE.PhoneDrop");
const WM_DROP_GLASS: u32 = WM_APP + 84;
const WM_DROP_FRAME: u32 = WM_APP + 85;
/// Something changed in the engine.
const WM_DROP_NEWS: u32 = WM_APP + 86;
/// Where phones find this PC, as a `Box<Ground>`.
const WM_DROP_GROUND: u32 = WM_APP + 87;
/// A small picture, as a `Box<helper::Seen>`.
const WM_DROP_SEEN: u32 = WM_APP + 88;
/// Chosen files, as a `Box<Vec<PathBuf>>`.
const WM_DROP_CHOSEN: u32 = WM_APP + 89;
/// `tide --phone N`, on the stage.
pub const WM_DROP_TEST: u32 = WM_APP + 90;

/// Look at how far things are.
const LOOK: usize = 1;
const LOOK_MS: u32 = 100;
/// Look at the network, and whether anyone's still there.
const WATCH: usize = 2;
const WATCH_MS: u32 = 4000;
/// It has faded: its memory goes.
const DONE: usize = 3;

/// With nothing happening this long, it closes by itself.
const IDLE: Duration = Duration::from_secs(600);
/// Closed by the user, and the phone went away in the middle.
const GIVE_UP: Duration = Duration::from_secs(120);

/// Points.
const W: f32 = 340.0;
const H: f32 = 474.0;
const RADIUS: f32 = 30.0;
/// Down to here it's dragged by.
const TOP: f32 = 60.0;
const CLOSE: (f32, f32, f32) = (28.0, 30.0, 12.0);
const CARD: f32 = 208.0;
const CARD_Y: f32 = 70.0;
const LIST: (f32, f32) = (64.0, H - 66.0);
const ROW: f32 = 54.0;
const HEAD: f32 = 30.0;
const PAD: f32 = 14.0;
const PICTURE: f32 = 36.0;
const BUTTON_H: f32 = 34.0;
const BUTTON_Y: f32 = H - 18.0 - BUTTON_H;
/// A small picture's side, px.
const SMALL: u32 = 72;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    Close,
    Add,
    /// Show the code again, or go back.
    Code,
    /// Have Windows let phones in.
    Allow,
    Row(usize),
    /// A row's own button.
    Act(usize),
}

/// A row in the list.
#[derive(Clone, Debug)]
enum Line {
    Lot(Group),
    Head,
    Offer(Offered),
}

impl Line {
    fn height(&self) -> f32 {
        if matches!(self, Line::Head) { HEAD } else { ROW }
    }
}

/// The newest first, then what waits to be saved.
fn lines(s: &Scene) -> Vec<Line> {
    let mut v: Vec<Line> = s.lots.iter().rev().cloned().map(Line::Lot).collect();
    if !s.offers.is_empty() {
        v.push(Line::Head);
        v.extend(s.offers.iter().cloned().map(Line::Offer));
    }
    v
}

/// Where phones find this PC.
struct Ground {
    at: Option<Ipv4Addr>,
    door: Door,
    /// Windows was asked, and answered.
    asked: bool,
}

/// How far a lot is, as it's shown.
struct Bar {
    shown: Spring,
    heard: VecDeque<(Instant, u64)>,
}

impl Bar {
    fn new() -> Bar {
        Bar { shown: Spring::new(0.45, 1.0).fine(), heard: VecDeque::new() }
    }

    fn hear(&mut self, now: Instant, done: u64) {
        self.heard.push_back((now, done));
        while self.heard.len() > 2 && now.duration_since(self.heard[1].0) > Duration::from_secs(3) {
            self.heard.pop_front();
        }
    }

    /// Bytes a second, over the last seconds.
    fn speed(&self) -> Option<f64> {
        let (a, b) = (self.heard.front()?, self.heard.back()?);
        let t = b.0.duration_since(a.0).as_secs_f64();
        (t > 0.7 && b.1 > a.1).then(|| (b.1 - a.1) as f64 / t)
    }
}

struct Panel {
    sheet: Sheet,
    pump: Pump,
    last: Instant,
    beam: Option<Beam>,
    /// It couldn't start: nobody can come in.
    broken: bool,
    ground: Option<Ground>,
    /// The network's being looked at, or Windows asked.
    looking: bool,
    asking: bool,
    /// The code, and the address it's for.
    code: Option<(Ipv4Addr, Qr)>,
    /// Dropped before the engine was up.
    early: Vec<PathBuf>,
    scene: Scene,
    bars: HashMap<u32, Bar>,
    /// Small pictures by path, `SMALL` px square; which file an offer is.
    small: HashMap<PathBuf, Vec<u8>>,
    asked: HashSet<PathBuf>,
    files: HashMap<u32, PathBuf>,
    /// 0 the code, 1 the list.
    page: Spring,
    /// The user wants the code, though there's a list.
    again: bool,
    /// Files are held over it.
    ring: Spring,
    scroll: Spring,
    over: Option<Spot>,
    down: Option<Spot>,
    tracking: bool,
    /// The panel was closed while something was still on its way.
    finishing: bool,
    /// Something last happened then.
    stirred: Instant,
    slowest: f32,
}

struct Parts {
    kit: Kit,
    palette: Palette,
    stage: Option<Rc<StageView>>,
    liquid: bool,
    /// Where the user put it, from its display's top left.
    put: Option<(i32, i32)>,
    /// What the banner's button shows.
    came: Vec<PathBuf>,
}

thread_local! {
    static PARTS: RefCell<Option<Parts>> = RefCell::new(None);
    static PANEL: RefCell<Option<Panel>> = RefCell::new(None);
}

fn with<R>(f: impl FnOnce(&mut Panel) -> R) -> Option<R> {
    PANEL.with(|c| c.try_borrow_mut().ok()?.as_mut().map(f))
}

fn parts<R>(f: impl FnOnce(&mut Parts) -> R) -> Option<R> {
    PARTS.with(|p| p.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn start(kit: &Kit, palette: Palette, stage: Option<Rc<StageView>>) {
    PARTS.with(|p| *p.borrow_mut() = Some(Parts { kit: kit.clone(), palette, stage, liquid: false, put: None, came: Vec::new() }));
}

pub fn set_liquid(on: bool) {
    parts(|p| p.liquid = on);
    with(|p| p.sheet.set_liquid(on));
}

pub fn set_palette(palette: Palette) {
    parts(|p| p.palette = palette);
    with(|p| {
        p.sheet.set_palette(palette);
        p.draw();
    });
}

/// Phones can come in now.
pub fn is_on() -> bool {
    with(|p| p.sheet.open || p.finishing).unwrap_or(false)
}

/// Open it, or bring it back.
pub fn open() {
    show(Vec::new(), false);
}

/// Files were dropped on the Dock, or chosen in Search.
pub fn send(files: Vec<PathBuf>, from_dock: bool) {
    show(files, from_dock);
}

pub fn toggle() {
    if with(|p| p.sheet.open).unwrap_or(false) { close() } else { open() }
}

fn show(files: Vec<PathBuf>, from_dock: bool) {
    let fresh = PANEL.with(|c| c.try_borrow().map(|c| c.is_none()).unwrap_or(false));
    if fresh {
        match PARTS.with(|p| p.borrow().as_ref().map(make)) {
            Some(Ok(p)) => {
                let hwnd = p.sheet.hwnd;
                PANEL.with(|c| *c.borrow_mut() = Some(p));
                drops::accept(hwnd, dragged);
                info!("phone drop: open");
            }
            Some(Err(e)) => return elog!("phone drop: {}", e.message()),
            None => return,
        }
    }
    let keyboard = with(|p| {
        p.finishing = false;
        p.stirred = Instant::now();
        unsafe {
            let _ = KillTimer(p.sheet.hwnd, DONE);
            SetTimer(p.sheet.hwnd, WATCH, WATCH_MS, None);
        }
        p.survey();
        p.add(files);
        if !p.sheet.open {
            p.place(from_dock);
            p.draw();
            p.sheet.show();
            return (p.sheet.stage.is_none()).then_some(p.sheet.hwnd);
        }
        p.draw();
        None
    });
    if let Some(Some(hwnd)) = keyboard {
        Sheet::take_keyboard(hwnd);
    }
    dockwin::phone_changed();
}

fn make(p: &Parts) -> Result<Panel> {
    let mut sheet = Sheet::new(&p.kit, CLASS, w!("Phone Drop"), Some(panel_proc), "phone drop", WM_DROP_GLASS, p.palette, p.stage.clone())?;
    sheet.set_liquid(p.liquid);
    sheet.denser = 0.40;
    let pump = Pump::start(sheet.hwnd, WM_DROP_FRAME);
    Ok(Panel {
        sheet,
        pump,
        last: Instant::now(),
        beam: None,
        broken: false,
        ground: None,
        looking: false,
        asking: false,
        code: None,
        early: Vec::new(),
        scene: Scene::default(),
        bars: HashMap::new(),
        small: HashMap::new(),
        asked: HashSet::new(),
        files: HashMap::new(),
        page: Spring::new(0.40, 0.94).fine(),
        again: false,
        ring: Spring::new(0.24, 1.0).fine(),
        scroll: Spring::new(0.28, 1.0),
        over: None,
        down: None,
        tracking: false,
        finishing: false,
        stirred: Instant::now(),
        slowest: 0.0,
    })
}

/// The user closes it. What's on its way still arrives.
pub fn close() {
    let Some((previous, stage, finishing)) = with(|p| {
        if !p.sheet.open {
            return None;
        }
        let going = p.scene.lots.iter().any(|g| g.now == Now::Going);
        p.finishing = going;
        p.over = None;
        p.down = None;
        p.pump.run(false);
        Some((p.sheet.hide(), p.sheet.stage.is_some(), going))
    })
    .flatten() else {
        return;
    };
    if let (Some(w), false) = (previous, stage) {
        unsafe { SetForegroundWindow(w) };
    }
    info!("phone drop: closed{}", if finishing { ", the rest still comes" } else { "" });
    if !finishing {
        end();
    }
}

/// No phone can come in any more. Also when TIDE quits.
pub fn end() {
    let Some((beam, hwnd)) = with(|p| {
        p.finishing = false;
        p.pump.run(false);
        p.sheet.hide();
        unsafe {
            let _ = KillTimer(p.sheet.hwnd, LOOK);
            let _ = KillTimer(p.sheet.hwnd, WATCH);
            // Once it has faded.
            SetTimer(p.sheet.hwnd, DONE, 500, None);
        }
        (p.beam.take(), p.sheet.hwnd)
    }) else {
        return;
    };
    drops::refuse(hwnd);
    if let Some(b) = beam {
        b.end();
        info!("phone drop: over");
    }
    dockwin::phone_changed();
}

/// Everything that was on its way when it was closed is here, or won't come.
fn settled() {
    let came = with(|p| {
        let here: Vec<&Group> = p.scene.lots.iter().filter(|g| g.here && g.across > 0).collect();
        let n: usize = here.iter().map(|g| g.across).sum();
        let name = here.last().map(|g| g.name.clone()).unwrap_or_default();
        let paths: Vec<PathBuf> = here.iter().flat_map(|g| g.paths.clone()).collect();
        let lost = p.scene.lots.iter().any(|g| g.now == Now::Going);
        (n, name, paths, lost)
    });
    end();
    let Some((n, name, paths, lost)) = came else { return };
    let (title, text, button): (String, &str, Option<(&'static str, fn())>) = match n {
        0 if lost => ("The phone went away".into(), "Not everything came across.", None),
        0 => return,
        1 => (name, "From your phone, in Downloads", Some(("Show", show_last))),
        n => (format!("{} files received", crate::preview::group(n as u64)), "From your phone, in Downloads", Some(("Show", show_last))),
    };
    parts(|p| p.came = paths);
    banner::show(banner::Banner { sign: Sign::Phone, title, text: text.into(), button, closed: None, stay: Some(10) });
}

fn show_last() {
    if let Some(Some(path)) = parts(|p| p.came.last().cloned()) {
        reveal(&path);
    }
}

fn reveal(path: &Path) {
    crate::launch_with("explorer.exe".into(), format!("/select,\"{}\"", path.display()));
}

/// Programs aren't started from here, only shown.
fn runs(path: &Path) -> bool {
    let e = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["exe", "msi", "msix", "appx", "bat", "cmd", "com", "scr", "ps1", "vbs", "js", "jse", "wsf", "hta", "lnk", "url", "reg", "jar", "cpl", "pif"].contains(&e.as_str())
}

/// Where what comes in goes.
fn inbox(staged: bool) -> PathBuf {
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KNOWN_FOLDER_FLAG};
    if staged {
        return std::env::var_os("TIDE_STAGE_INBOX").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("tide-stage-inbox"));
    }
    let known = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Downloads, KNOWN_FOLDER_FLAG(0), HANDLE(0)).ok().and_then(|p| {
            let text = p.to_string().ok();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
            text
        })
    };
    known.map(PathBuf::from).or_else(|| std::env::var_os("USERPROFILE").map(|u| PathBuf::from(u).join("Downloads"))).unwrap_or_else(std::env::temp_dir)
}

fn pc_name(staged: bool) -> String {
    use windows::Win32::System::SystemInformation::{ComputerNamePhysicalDnsHostname, GetComputerNameExW};
    let mut name = [0u16; 256];
    let mut n = name.len() as u32;
    let known = !staged && unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, PWSTR(name.as_mut_ptr()), &mut n).as_bool() };
    if known && n > 0 { String::from_utf16_lossy(&name[..n as usize]) } else { "This PC".into() }
}

/// The middle of a picture as a square of `n` px.
fn square(bgra: &[u8], w: u32, h: u32, n: u32) -> Option<Vec<u8>> {
    let (w, h, n) = (w as usize, h as usize, n as usize);
    let side = w.min(h);
    if side == 0 || bgra.len() < w * h * 4 {
        return None;
    }
    let (x0, y0) = ((w - side) / 2, (h - side) / 2);
    let span = |i: usize| (i * side / n, ((i + 1) * side / n).max(i * side / n + 1));
    let mut out = Vec::with_capacity(n * n * 4);
    for j in 0..n {
        let (a, b) = span(j);
        for i in 0..n {
            let (c, d) = span(i);
            let mut sum = [0u32; 4];
            for y in a..b {
                let row = &bgra[((y0 + y) * w + x0 + c) * 4..((y0 + y) * w + x0 + d) * 4];
                for p in row.chunks_exact(4) {
                    for k in 0..4 {
                        sum[k] += p[k] as u32;
                    }
                }
            }
            let count = ((b - a) * (d - c)) as u32;
            out.extend(sum.map(|s| (s / count) as u8));
        }
    }
    Some(out)
}

/// Whether the reader makes a picture of it.
fn pictured(path: &Path) -> bool {
    let e = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["jpg", "jpeg", "png", "gif", "bmp", "webp", "heic", "heif", "avif", "tif", "tiff", "dng", "pdf"].contains(&e.as_str())
}

/// "48 MB/s · 14 s left".
fn pace(speed: Option<f64>, left: u64) -> String {
    let Some(v) = speed else { return "Starting\u{2026}".into() };
    let secs = (left as f64 / v).ceil() as u64;
    let time = match secs {
        0..=1 => "almost done".into(),
        2..=99 => format!("{secs} s left"),
        s if s < 5940 => format!("{} min left", (s + 30) / 60),
        _ => "a while left".into(),
    };
    format!("{}/s \u{b7} {time}", size_text(v as u64))
}

fn files_text(n: usize) -> String {
    if n == 1 { "1 file".into() } else { format!("{} files", crate::preview::group(n as u64)) }
}

/// A lot's two lines.
fn say(g: &Group, speed: Option<f64>) -> (String, String) {
    let many = g.count > 1;
    let what = match (many, g.here) {
        (true, _) => files_text(g.count),
        (_, false) if g.name == beam::ALL => "All files".into(),
        _ => g.name.clone(),
    };
    let title = match (g.now, many, g.here) {
        (Now::Going, true, true) => format!("Receiving {what}"),
        (Now::Going, true, false) => format!("Sending {what}"),
        _ => what,
    };
    let sub = match g.now {
        Now::Going if g.waiting => format!("Waiting for the {}\u{2026}", g.phone),
        Now::Going => pace(speed, g.size - g.done),
        Now::Off if g.full => "Not enough room on this PC".into(),
        Now::Off => "Stopped".into(),
        Now::Done if g.full => format!("No room for the rest \u{b7} {}", size_text(g.size)),
        Now::Done if g.here => format!("From {} \u{b7} {}", g.phone, size_text(g.size)),
        Now::Done => format!("Sent to {} \u{b7} {}", g.phone, size_text(g.size)),
    };
    (title, sub)
}

/// Files held over the panel.
fn dragged(hwnd: HWND, d: Drag) -> bool {
    match d {
        Drag::At(..) | Drag::Out => {
            // On the panel itself, not in the shadow around it.
            let place = if let Drag::At(x, y) = d { Some(POINT { x, y }) } else { None };
            return with(|p| {
                let on = place.is_some_and(|mut at| {
                    unsafe { ScreenToClient(hwnd, &mut at) };
                    let (x, y) = p.at(at.x as f32, at.y as f32);
                    inside(x, y, (0.0, 0.0, W, H))
                });
                let to = if on { 1.0 } else { 0.0 };
                if p.ring.target != to {
                    p.ring.target = to;
                    p.go();
                }
                on
            })
            .unwrap_or(false);
        }
        Drag::Dropped(files) => {
            with(|p| {
                p.ring.target = 0.0;
                if !crate::only_staged("offer dropped files") {
                    p.again = false;
                    p.add(files);
                }
                p.go();
                p.draw();
            });
        }
    }
    true
}

/// Windows' own dialog, for as many files as wanted.
fn choose(hwnd: isize) {
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH};
    std::thread::spawn(move || {
        let files = if crate::on_stage() {
            stage_files()
        } else {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                (|| -> Result<Vec<PathBuf>> {
                    let ask: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                    ask.SetTitle(w!("Send to Phone"))?;
                    ask.SetOkButtonLabel(w!("Add"))?;
                    ask.SetOptions(FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_ALLOWMULTISELECT)?;
                    ask.Show(HWND(hwnd))?;
                    let all = ask.GetResults()?;
                    let mut out = Vec::new();
                    for i in 0..all.GetCount()? {
                        let p = all.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                        out.extend(p.to_string().ok().map(PathBuf::from));
                        CoTaskMemFree(Some(p.0 as _));
                    }
                    Ok(out)
                })()
                .unwrap_or_default()
            }
        };
        if !files.is_empty() {
            unsafe { PostMessageW(HWND(hwnd), WM_DROP_CHOSEN, WPARAM(0), LPARAM(Box::into_raw(Box::new(files)) as isize)) };
        }
    });
}

/// The stage's made-up files.
fn stage_files() -> Vec<PathBuf> {
    let Some(dir) = std::env::var_os("TIDE_STAGE_FILES") else { return Vec::new() };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// Look at the network and the firewall on the side: either can take a
/// moment. `ask`: have Windows let phones in first.
fn survey(hwnd: isize, staged: bool, ask: bool) {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    static LET_IN: AtomicBool = AtomicBool::new(false);
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        if ask {
            let yes = net::ask_to_open(HWND(hwnd));
            if staged {
                LET_IN.store(yes, SeqCst);
            }
        }
        let g = if staged {
            let state = std::env::var("TIDE_STAGE_DOOR").unwrap_or_default();
            let door = match state.as_str() {
                "shut" if !LET_IN.load(SeqCst) => Door::Shut,
                "barred" => Door::Barred,
                _ => Door::Open,
            };
            Ground { at: (state != "none").then_some(Ipv4Addr::LOCALHOST), door, asked: ask }
        } else {
            Ground { at: net::here(), door: net::door(), asked: ask }
        };
        unsafe { PostMessageW(HWND(hwnd), WM_DROP_GROUND, WPARAM(0), LPARAM(Box::into_raw(Box::new(g)) as isize)) };
    });
}

fn inside(x: f32, y: f32, r: (f32, f32, f32, f32)) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

impl Panel {
    fn staged(&self) -> bool {
        self.sheet.stage.is_some()
    }

    fn survey(&mut self) {
        if !self.looking && !self.asking {
            self.looking = true;
            survey(self.sheet.hwnd.0, self.staged(), false);
        }
    }

    /// What was found out about the network.
    fn grounded(&mut self, g: Ground) {
        if g.asked {
            self.asking = false;
        } else {
            self.looking = false;
        }
        if g.door == Door::Open && g.at.is_some() && self.beam.is_none() && !self.broken {
            self.begin();
        }
        match (g.at, &self.beam) {
            (Some(at), Some(b)) if self.code.as_ref().map(|c| c.0) != Some(at) => {
                self.code = qr::make("http://", &format!("{at}:{}/{}", b.port, b.key())).map(|q| (at, q));
            }
            (None, _) => self.code = None,
            _ => {}
        }
        let same = self.ground.as_ref().is_some_and(|o| o.at == g.at && o.door == g.door);
        self.ground = Some(g);
        if !same || self.sheet.open {
            self.draw();
        }
    }

    fn begin(&mut self) {
        let staged = self.staged();
        let (hwnd, posted) = (self.sheet.hwnd.0, Arc::new(AtomicBool::new(false)));
        NEWS.with(|n| *n.borrow_mut() = Some(posted.clone()));
        let told = Box::new(move || {
            // One at a time: what's new is looked up when it's handled.
            if !posted.swap(true, SeqCst) {
                unsafe { PostMessageW(HWND(hwnd), WM_DROP_NEWS, WPARAM(0), LPARAM(0)) };
            }
        });
        let setup = Setup {
            at: if staged { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED },
            port: if staged { std::env::var("TIDE_STAGE_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(0) } else { beam::PORT },
            inbox: inbox(staged),
            pc: pc_name(staged),
            told,
        };
        match Beam::start(setup) {
            Ok(b) => {
                if staged {
                    if let Some(p) = std::env::var_os("TIDE_STAGE_ADDRESS") {
                        let _ = std::fs::write(p, format!("http://127.0.0.1:{}/{}", b.port, b.key()));
                    }
                }
                self.beam = Some(b);
                let early = std::mem::take(&mut self.early);
                self.add(early);
            }
            Err(e) => {
                elog!("phone drop: can't listen ({:?})", e.kind());
                self.broken = true;
            }
        }
    }

    /// Offer files to the phone.
    fn add(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        self.stirred = Instant::now();
        let Some(b) = &self.beam else {
            self.early.extend(files);
            return;
        };
        // The same file twice is offered once.
        let new: Vec<PathBuf> = files.into_iter().filter(|f| !self.files.values().any(|o| o == f)).collect();
        for (id, path) in b.offer(&new) {
            if pictured(&path) {
                self.ask_small(&path);
            }
            self.files.insert(id, path);
        }
        self.look();
    }

    fn ask_small(&mut self, path: &Path) {
        if !self.small.contains_key(path) && self.asked.insert(path.into()) {
            helper::ask(What::Look { path: path.to_string_lossy().into_owned(), page: 0, room: (480, 480) }, self.sheet.hwnd, WM_DROP_SEEN);
        }
    }

    /// A small picture came.
    fn seen(&mut self, s: helper::Seen) {
        let path = PathBuf::from(&s.path);
        let (Sight::Picture { w, h, bgra } | Sight::Page { w, h, bgra, .. }) = s.sight else { return };
        if let Some(b) = &self.beam {
            for (id, _) in self.files.iter().filter(|(_, p)| **p == path) {
                match crate::clips::to_jpeg(&bgra, w, h) {
                    Ok(j) => b.picture(*id, j),
                    Err(e) => elog!("phone drop: no small picture ({})", e.message()),
                }
            }
        }
        if let Some(px) = square(&bgra, w, h, SMALL) {
            self.small.insert(path, px);
            self.draw();
        }
    }

    /// How things are in the engine now.
    fn look(&mut self) {
        let Some(b) = &self.beam else { return };
        let scene = b.look();
        let now = Instant::now();
        let moved = |s: &Scene| (s.phones.len(), s.offers.len(), s.lots.iter().map(|g| (g.id, g.done, g.across)).collect::<Vec<_>>());
        if moved(&scene) != moved(&self.scene) {
            self.stirred = now;
        }
        if scene.phones.len() > self.scene.phones.len() {
            info!("phone drop: a phone is here");
            self.again = false;
        }
        for g in &scene.lots {
            let bar = self.bars.entry(g.id).or_insert_with(Bar::new);
            if g.now == Now::Going {
                bar.hear(now, g.done);
            }
            bar.shown.target = if g.now == Now::Done { 1.0 } else { g.done as f32 / g.size.max(1) as f32 };
        }
        self.bars.retain(|id, _| scene.lots.iter().any(|g| g.id == *id));
        self.files.retain(|id, _| scene.offers.iter().any(|o| o.id == *id));
        let last: Vec<PathBuf> = scene.lots.iter().filter(|g| g.here && g.now == Now::Done).filter_map(|g| g.paths.last().cloned()).filter(|p| pictured(p)).collect();
        for path in last {
            self.ask_small(&path);
        }
        let going = scene.lots.iter().any(|g| g.now == Now::Going);
        unsafe {
            if going {
                SetTimer(self.sheet.hwnd, LOOK, LOOK_MS, None);
                // The PC doesn't fall asleep in the middle.
                use windows::Win32::System::Power::{SetThreadExecutionState, ES_SYSTEM_REQUIRED};
                SetThreadExecutionState(ES_SYSTEM_REQUIRED);
            } else {
                let _ = KillTimer(self.sheet.hwnd, LOOK);
            }
        }
        let listed = scene.phones.len() + scene.lots.len() > 0;
        self.scene = scene;
        self.page.target = if listed && !self.again { 1.0 } else { 0.0 };
        self.scroll.target = self.scroll.target.clamp(0.0, self.most_scroll());
        if self.sheet.open {
            self.go();
            self.draw();
        }
    }

    /// Whether it's time to go, now it was closed or forgotten.
    fn over_now(&self) -> bool {
        let going = self.scene.lots.iter().any(|g| g.now == Now::Going);
        let still = self.stirred.elapsed();
        if self.finishing { !going || still > GIVE_UP } else { self.sheet.open && !self.asking && still > IDLE }
    }

    fn place(&mut self, from_dock: bool) {
        let (monitor, s) = dockwin::main_display();
        let area = self.sheet.stage.as_ref().map_or(monitor, |st| st.area);
        let m = (MARGIN * s).round();
        let (w, h) = ((W * s).round(), (H * s).round());
        let (mut left, mut top) = ((area.left + area.right) / 2 - (w / 2.0 + m) as i32, area.top + ((area.bottom - area.top) as f32 * 0.46 - h / 2.0 - m) as i32);
        if let Some(Some((x, y))) = parts(|p| p.put) {
            // Where it was put, as long as that's on the display.
            left = (area.left + x).clamp(area.left - m as i32, area.right - (w + m) as i32);
            top = (area.top + y).clamp(area.top - m as i32, area.bottom - (h + m) as i32);
        }
        let window = RECT { left, top, right: left + (w + 2.0 * m) as i32, bottom: top + (h + 2.0 * m) as i32 };
        self.sheet.from = Some((m + w / 2.0, if from_dock { 2.0 * m + h } else { m + h / 2.0 }));
        if let Err(e) = self.sheet.lay(window, s, vec![Piece { x: m, y: m, w, h, r: RADIUS * s }]) {
            elog!("phone drop: {}", e.message());
        }
    }

    fn go(&mut self) {
        if prefs::get().motion == 2 {
            for s in [&mut self.page, &mut self.ring, &mut self.scroll].into_iter().chain(self.bars.values_mut().map(|b| &mut b.shown)) {
                s.snap(s.target);
            }
            return self.draw();
        }
        if self.sheet.open && !self.pump.running() && self.moving() {
            self.last = Instant::now();
            self.pump.run(true);
        }
    }

    fn moving(&self) -> bool {
        self.page.moving() || self.ring.moving() || self.scroll.moving() || self.bars.values().any(|b| b.shown.moving())
    }

    fn frame(&mut self) {
        let now = self.pump.beat();
        let dt = now.saturating_duration_since(self.last).as_secs_f32().clamp(0.001, 0.05);
        self.last = now;
        for s in [&mut self.page, &mut self.ring, &mut self.scroll].into_iter().chain(self.bars.values_mut().map(|b| &mut b.shown)) {
            s.step(dt);
        }
        if !self.moving() {
            self.pump.run(false);
            if self.slowest > 6.0 {
                info!("phone drop: longest frame's work {:.1} ms", self.slowest);
            }
            self.slowest = 0.0;
        }
        let t = Instant::now();
        self.draw();
        self.slowest = self.slowest.max(t.elapsed().as_secs_f32() * 1000.0);
    }

    fn most_scroll(&self) -> f32 {
        let all: f32 = lines(&self.scene).iter().map(Line::height).sum();
        (all - (LIST.1 - LIST.0)).max(0.0)
    }

    /// A point in the window, in points from the glass's top left.
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let s = self.sheet.scale;
        let m = (MARGIN * s).round();
        ((x - m) / s, (y - m) / s)
    }

    /// The buttons at the bottom: what they are, their place, their words,
    /// and whether it's the main one.
    fn buttons(&self) -> Vec<(Spot, (f32, f32, f32, f32), &'static str, bool)> {
        let door = self.ground.as_ref().map(|g| g.door);
        if self.page.target == 0.0 && self.beam.is_none() {
            if door == Some(Door::Shut) {
                let words = if self.asking { "Waiting for Windows\u{2026}" } else { "Allow\u{2026}" };
                return vec![(Spot::Allow, ((W - 190.0) / 2.0, BUTTON_Y, 190.0, BUTTON_H), words, !self.asking)];
            }
            return Vec::new();
        }
        let listed = self.scene.phones.len() + self.scene.lots.len() > 0;
        if !listed {
            return vec![(Spot::Add, ((W - 150.0) / 2.0, BUTTON_Y, 150.0, BUTTON_H), "Add Files\u{2026}", false)];
        }
        let w = (W - 2.0 * 18.0 - 10.0) / 2.0;
        let code = if self.page.target == 1.0 { "Show Code" } else { "Done" };
        vec![(Spot::Code, (18.0, BUTTON_Y, w, BUTTON_H), code, false), (Spot::Add, (18.0 + w + 10.0, BUTTON_Y, w, BUTTON_H), "Add Files\u{2026}", true)]
    }

    /// What's at (x, y), points.
    fn spot(&self, x: f32, y: f32) -> Option<Spot> {
        if (x - CLOSE.0).hypot(y - CLOSE.1) <= CLOSE.2 + 3.0 {
            return Some(Spot::Close);
        }
        if let Some(b) = self.buttons().into_iter().find(|b| inside(x, y, b.1)) {
            return Some(b.0).filter(|s| *s != Spot::Allow || !self.asking);
        }
        if self.page.target == 1.0 && inside(x, y, (PAD - 6.0, LIST.0, W - 2.0 * PAD + 12.0, LIST.1 - LIST.0)) {
            let mut top = LIST.0 - self.scroll.value;
            for (i, l) in lines(&self.scene).iter().enumerate() {
                let h = l.height();
                if y >= top && y < top + h {
                    let on_button = x >= W - PAD - 34.0;
                    return match l {
                        Line::Head => None,
                        Line::Offer(_) => on_button.then_some(Spot::Act(i)),
                        Line::Lot(g) if g.now == Now::Going => on_button.then_some(Spot::Act(i)),
                        Line::Lot(g) if g.here && !g.paths.is_empty() => Some(if on_button { Spot::Act(i) } else { Spot::Row(i) }),
                        Line::Lot(_) => on_button.then_some(Spot::Act(i)),
                    };
                }
                top += h;
            }
        }
        None
    }

    fn draw(&self) {
        if let Err(e) = self.paint() {
            elog!("phone drop: {}", e.message());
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
        let title_f = centred(k.format(15.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?)?;
        let status_f = centred(k.format(11.5 * s, DWRITE_FONT_WEIGHT_REGULAR)?)?;
        let head_f = centred(k.format_in(w!("Segoe UI Variable Display"), 17.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?)?;
        let text_f = centred(k.format(12.5 * s, DWRITE_FONT_WEIGHT_REGULAR)?)?;
        let button_f = centred(k.format(13.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?)?;
        let badge_f = centred(k.format(10.0 * s, DWRITE_FONT_WEIGHT_BOLD)?)?;
        let hint_f = centred(k.format(12.5 * s, DWRITE_FONT_WEIGHT_REGULAR)?)?;
        let row_f = k.format(13.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let sub_f = k.format(11.5 * s, DWRITE_FONT_WEIGHT_REGULAR)?;
        let group_f = k.format(11.5 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        unsafe {
            text_f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            text_f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
        }
        let t = self.page.value.clamp(0.0, 1.0);
        self.sheet.draw(|dc| unsafe {
            let ink = |c: D2D1_COLOR_F| dc.CreateSolidColorBrush(&c, None);
            let label = ink(p.label)?;
            let soft = ink(p.secondary)?;
            let accent = ink(D2D1_COLOR_F { a: 1.0, ..p.highlight() })?;
            let white = ink(rgba(1.0, 1.0, 1.0, 1.0))?;
            let green = ink(rgba(0.19, 0.78, 0.35, 1.0))?;
            let fill = |a: f32| ink(if p.dark { rgba(1.0, 1.0, 1.0, a) } else { rgba(0.0, 0.0, 0.0, a * 0.62) });
            let well = fill(0.15)?;
            let lit = fill(0.25)?;
            let faint = fill(0.09)?;
            let pen = Pen { dc, s, x: m, y: m };
            let text = |words: &str, f: &IDWriteTextFormat, r: (f32, f32, f32, f32), b: &ID2D1SolidColorBrush| -> Result<f32> {
                let (l, w) = k.text(words, f, r.2 * s, r.3 * s)?;
                let at = pen.at(r.0, r.1);
                dc.DrawTextLayout(D2D_POINT_2F { x: at.x.round(), y: at.y.round() }, &l, b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                Ok(w / s)
            };

            // The top: close, the name, who's here.
            pen.disc(CLOSE.0, CLOSE.1, CLOSE.2, if self.over == Some(Spot::Close) { &lit } else { &well });
            for d in [-1.0f32, 1.0] {
                pen.line(CLOSE.0 - 3.6, CLOSE.1 - 3.6 * d, CLOSE.0 + 3.6, CLOSE.1 + 3.6 * d, 1.7, &soft);
            }
            text("Phone Drop", &title_f, (50.0, 14.0, W - 100.0, 20.0), &label)?;
            let status = match (self.scene.phones.as_slice(), self.ring.target == 1.0) {
                (_, true) => "Drop to send to your phone".to_string(),
                ([], _) if self.scene.lots.is_empty() => "Send and receive files".to_string(),
                ([], _) => "The phone is away".to_string(),
                ([one], _) => format!("{one} connected"),
                (all, _) => format!("{} phones connected", all.len()),
            };
            let wide = text(&status, &status_f, (40.0, 34.0, W - 80.0, 17.0), &soft)?;
            if !self.scene.phones.is_empty() && self.ring.target == 0.0 {
                pen.disc(W / 2.0 - wide / 2.0 - 9.0, 43.0, 3.2, &green);
            }

            for page in [0, 1] {
                // One goes before the other comes, so words never lie over
                // words.
                let here = if page == 0 { 1.0 - t } else { t };
                let clear = ((here - 0.45) / 0.55).clamp(0.0, 1.0);
                if clear <= 0.0 {
                    continue;
                }
                let all = D2D_RECT_F { left: m, top: m + LIST.0 * s, right: m + W * s, bottom: m + LIST.1 * s };
                let layer = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: all,
                    geometricMask: std::mem::ManuallyDrop::new(None),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: clear,
                    opacityBrush: std::mem::ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                dc.PushLayer2(&layer, None);
                let drawn = (|| -> Result<()> {
                    if page == 1 {
                        let rows = lines(&self.scene);
                        if rows.is_empty() {
                            // A phone, and nothing on its way yet.
                            let (x, y, w, h) = (26.0, LIST.0 + 14.0, W - 52.0, LIST.1 - LIST.0 - 30.0);
                            pen.round(x, y, w, h, 20.0, &faint);
                            signs::icon(dc, Sign::Phone, (m + (W / 2.0 - 32.0) * s).round(), (m + (y + 74.0) * s).round(), (64.0 * s).round())?;
                            let phone = self.scene.phones.first().copied().unwrap_or("Your phone");
                            text(&format!("{phone} is here"), &head_f, (x, y + 154.0, w, 24.0), &label)?;
                            text("Drop files on this window to send them. What the phone sends lands in Downloads.", &text_f, (x + 26.0, y + 182.0, w - 52.0, 54.0), &soft)?;
                            return Ok(());
                        }
                        let mut y = LIST.0 - self.scroll.value;
                        for (i, l) in rows.iter().enumerate() {
                            let h = l.height();
                            if y + h > LIST.0 && y < LIST.1 {
                                self.row(&pen, i, l, y, (&row_f, &sub_f, &group_f, &badge_f), (&label, &soft, &accent, &white, &green, &well, &lit, &faint), &text)?;
                            }
                            y += h;
                        }
                        let left = LIST.1 - 10.0 - (y + 12.0);
                        if left > 70.0 {
                            pen.round(PAD, y + 12.0, W - 2.0 * PAD, left, 18.0, &faint);
                            text("Drop files here to send them", &hint_f, (PAD, y + 12.0, W - 2.0 * PAD, left), &soft)?;
                        }
                        return Ok(());
                    }
                    let ground = self.ground.as_ref();
                    let trouble = match ground {
                        _ if self.broken => Some(("Phone Drop Can\u{2019}t Start", "Another program may be using its place on the network. Restart TIDE and try again.")),
                        Some(g) if g.door == Door::Barred => Some(("Windows Keeps Phones Out", "\u{201C}Block all incoming connections\u{201D} is on in Windows Security, so no phone can reach this PC.")),
                        Some(g) if g.at.is_none() => Some(("Not on a Network", "Connect this PC to the Wi-Fi your phone is on, or to your phone\u{2019}s own hotspot.")),
                        Some(g) if g.door == Door::Shut => Some(("Let Your Phone In", "Windows asks you once. Only TIDE is let through, and only for devices on your own network.")),
                        _ => None,
                    };
                    if let Some((title, words)) = trouble {
                        signs::icon(dc, Sign::Phone, (m + (W / 2.0 - 40.0) * s).round(), (m + 128.0 * s).round(), (80.0 * s).round())?;
                        text(title, &head_f, (20.0, 230.0, W - 40.0, 24.0), &label)?;
                        text(words, &text_f, (44.0, 260.0, W - 88.0, 72.0), &soft)?;
                        return Ok(());
                    }
                    // The code, always dark on white: cameras want that.
                    let qr = self.code.as_ref().map(|c| &c.1);
                    let side = qr.map_or(29, |q| q.side);
                    // With the empty edge of four the readers look for.
                    let dot = (CARD * s / (side + 8) as f32).floor();
                    let card = dot * (side + 8) as f32;
                    let (left, top) = ((m + (W * s - card) / 2.0).round(), (m + CARD_Y * s).round());
                    let box_ = |x: f32, y: f32, w: f32, h: f32, r: f32| D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r };
                    dc.FillRoundedRectangle(&box_(left, top, card, card, 24.0 * s), &white);
                    if let Some(q) = qr {
                        code(dc, q, left + 4.0 * dot, top + 4.0 * dot, dot)?;
                    }
                    let below = CARD_Y + card / s;
                    text("Scan With Your Phone\u{2019}s Camera", &head_f, (16.0, below + 14.0, W - 32.0, 24.0), &label)?;
                    let n = self.scene.offers.len() + self.early.len();
                    if n > 0 {
                        let size: u64 = self.scene.offers.iter().map(|o| o.size).sum();
                        let words = if size > 0 { format!("{} ready to save \u{b7} {}", files_text(n), size_text(size)) } else { format!("{} ready to save", files_text(n)) };
                        text(&words, &text_f, (24.0, below + 41.0, W - 48.0, 20.0), &label)?;
                        text("Keep both on the same Wi-Fi.", &text_f, (24.0, below + 60.0, W - 48.0, 20.0), &soft)?;
                    } else {
                        text("Keep both on the same Wi-Fi. Files go straight across, never through the internet.", &text_f, (44.0, below + 41.0, W - 88.0, 40.0), &soft)?;
                    }
                    Ok(())
                })();
                dc.PopLayer();
                drawn?;
            }

            for (spot, r, words, main) in self.buttons() {
                let (over, down) = (self.over == Some(spot), self.down == Some(spot) && self.over == Some(spot));
                pen.round(r.0, r.1, r.2, r.3, r.3 / 2.0, if main { &accent } else if over { &lit } else { &well });
                if main && (over || down) {
                    pen.round(r.0, r.1, r.2, r.3, r.3 / 2.0, &ink(if down { rgba(0.0, 0.0, 0.0, 0.14) } else { rgba(1.0, 1.0, 1.0, 0.12) })?);
                }
                text(words, &button_f, (r.0 + 6.0, r.1 - 0.5, r.2 - 12.0, r.3), if main { &white } else { &label })?;
            }

            let ring = self.ring.value.clamp(0.0, 1.0);
            if ring > 0.0 {
                accent.SetOpacity(ring);
                pen.ring(4.0, 4.0, W - 8.0, H - 8.0, RADIUS - 4.0, 3.0, &accent);
                accent.SetOpacity(0.10 * ring);
                pen.round(4.0, 4.0, W - 8.0, H - 8.0, RADIUS - 4.0, &accent);
                accent.SetOpacity(1.0);
            }
            Ok(())
        })
    }

    /// One row, its top at `y`.
    #[allow(clippy::type_complexity)]
    fn row(
        &self,
        pen: &Pen,
        i: usize,
        l: &Line,
        y: f32,
        fonts: (&IDWriteTextFormat, &IDWriteTextFormat, &IDWriteTextFormat, &IDWriteTextFormat),
        inks: (&ID2D1SolidColorBrush, &ID2D1SolidColorBrush, &ID2D1SolidColorBrush, &ID2D1SolidColorBrush, &ID2D1SolidColorBrush, &ID2D1SolidColorBrush, &ID2D1SolidColorBrush, &ID2D1SolidColorBrush),
        text: &dyn Fn(&str, &IDWriteTextFormat, (f32, f32, f32, f32), &ID2D1SolidColorBrush) -> Result<f32>,
    ) -> Result<()> {
        let (row_f, sub_f, group_f, badge_f) = fonts;
        let (label, soft, accent, white, green, well, lit, faint) = inks;
        let (title, sub, path, name) = match l {
            Line::Head => {
                text("Ready to Save on the Phone", group_f, (PAD + 4.0, y + 8.0, W - 2.0 * PAD, 18.0), soft)?;
                return Ok(());
            }
            Line::Lot(g) => {
                let (title, sub) = say(g, self.bars.get(&g.id).and_then(Bar::speed));
                // What it was sent from has a picture too.
                let sent = || self.files.values().find(|f| f.file_name().is_some_and(|n| n.to_string_lossy() == g.name.as_str())).cloned();
                (title, sub, if g.here { g.paths.last().cloned() } else { sent() }, g.name.clone())
            }
            Line::Offer(o) => (o.name.clone(), size_text(o.size), self.files.get(&o.id).cloned(), o.name.clone()),
        };
        let going = matches!(l, Line::Lot(g) if g.now == Now::Going);
        if self.over == Some(Spot::Row(i)) {
            pen.round(PAD - 6.0, y + 1.0, W - 2.0 * PAD + 12.0, ROW - 2.0, 12.0, faint);
        }
        // Its picture, or a sheet of paper with its kind.
        let (px, py) = (PAD, y + (ROW - PICTURE) / 2.0);
        match path.and_then(|p| self.small.get(&p)) {
            Some(small) => unsafe {
                let what = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
                let b = pen.dc.CreateBitmap2(D2D_SIZE_U { width: SMALL, height: SMALL }, Some(small.as_ptr() as *const _), SMALL * 4, &what)?;
                let brush = pen.dc.CreateBitmapBrush(&b, None, None)?;
                brush.SetInterpolationMode(D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
                let o = pen.at(px, py);
                let k = PICTURE * pen.s / SMALL as f32;
                brush.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: o.x, M32: o.y });
                let rect = D2D_RECT_F { left: o.x, top: o.y, right: o.x + PICTURE * pen.s, bottom: o.y + PICTURE * pen.s };
                pen.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: 9.0 * pen.s, radiusY: 9.0 * pen.s }, &brush);
            },
            None => {
                pen.round(px, py, PICTURE, PICTURE, 9.0, well);
                let kind = Path::new(&name).extension().map(|e| e.to_string_lossy().to_uppercase()).filter(|e| e.chars().count() <= 4).unwrap_or_else(|| "FILE".into());
                text(&kind, badge_f, (px, py, PICTURE, PICTURE), soft)?;
            }
        }
        let x = px + PICTURE + 11.0;
        let room = W - PAD - 40.0 - x;
        let up = if going { 3.0 } else { 0.0 };
        text(&title, row_f, (x, y + 9.0 - up, room, 18.0), label)?;
        text(&sub, sub_f, (x, y + 27.0 - up, room, 17.0), soft)?;
        if let (true, Line::Lot(g)) = (going, l) {
            let far = self.bars.get(&g.id).map_or(0.0, |b| b.shown.value.clamp(0.0, 1.0));
            pen.round(x, y + 44.5, room, 4.0, 2.0, well);
            pen.round(x, y + 44.5, (room * far).max(4.0), 4.0, 2.0, if g.waiting { soft } else { accent });
        }
        // Its button: stop, show in the folder, take away; or that it's over.
        let (bx, by) = (W - PAD - 12.0, y + ROW / 2.0);
        let over = self.over == Some(Spot::Act(i));
        let sent = matches!(l, Line::Lot(g) if g.now == Now::Done && !g.here);
        if sent && !over {
            pen.disc(bx, by, 9.0, green);
            pen.line(bx - 3.8, by + 0.2, bx - 1.2, by + 2.9, 1.7, white);
            pen.line(bx - 1.2, by + 2.9, bx + 3.9, by - 2.9, 1.7, white);
            return Ok(());
        }
        pen.disc(bx, by, 11.0, if over { lit } else { well });
        if matches!(l, Line::Lot(g) if g.here && g.now == Now::Done && !g.paths.is_empty()) {
            pen.circle(bx - 1.0, by - 1.0, 3.7, 1.5, label);
            pen.line(bx + 1.9, by + 1.9, bx + 4.6, by + 4.6, 1.7, label);
        } else {
            for d in [-1.0f32, 1.0] {
                pen.line(bx - 3.2, by - 3.2 * d, bx + 3.2, by + 3.2 * d, 1.6, label);
            }
        }
        Ok(())
    }
}

/// The code, `dot` px a square, its first at (x, y). Plain squares: with
/// round dots and corners it was prettier, and cameras missed it (a reader
/// got 60 of 60 tilted, blurred pictures of this one, none of that one).
fn code(dc: &ID2D1DeviceContext, q: &Qr, x: f32, y: f32, dot: f32) -> Result<()> {
    unsafe {
        let dark = dc.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 1.0), None)?;
        for j in 0..q.side {
            let mut i = 0;
            while i < q.side {
                let from = i;
                while i < q.side && q.dark(i, j) {
                    i += 1;
                }
                if i > from {
                    let top = y + j as f32 * dot;
                    dc.FillRectangle(&D2D_RECT_F { left: x + from as f32 * dot, top, right: x + i as f32 * dot, bottom: top + dot }, &dark);
                }
                i += 1;
            }
        }
        Ok(())
    }
}

thread_local! {
    /// A message about news is on its way.
    static NEWS: RefCell<Option<Arc<AtomicBool>>> = RefCell::new(None);
}

/// What a click leads to, done once the panel isn't in use.
enum After {
    Close,
    Open(PathBuf),
    Reveal(PathBuf),
}

fn click(p: &mut Panel, spot: Spot) -> Option<After> {
    p.stirred = Instant::now();
    match spot {
        Spot::Close => return Some(After::Close),
        Spot::Add => choose(p.sheet.hwnd.0),
        Spot::Code => {
            p.again = p.page.target == 1.0;
            p.look();
        }
        Spot::Allow => {
            p.asking = true;
            survey(p.sheet.hwnd.0, p.staged(), true);
        }
        Spot::Row(i) => {
            if let Some(Line::Lot(g)) = lines(&p.scene).into_iter().nth(i) {
                let last = g.paths.last()?.clone();
                return Some(if g.paths.len() == 1 && !runs(&last) { After::Open(last) } else { After::Reveal(last) });
            }
        }
        Spot::Act(i) => match lines(&p.scene).into_iter().nth(i)? {
            Line::Lot(g) if g.here && g.now == Now::Done && !g.paths.is_empty() => return Some(After::Reveal(g.paths.last()?.clone())),
            Line::Lot(g) => {
                if let Some(b) = &p.beam {
                    b.stop(g.id);
                }
                p.look();
            }
            Line::Offer(o) => {
                if let Some(b) = &p.beam {
                    b.withdraw(o.id);
                }
                p.files.remove(&o.id);
                p.look();
            }
            Line::Head => {}
        },
    }
    None
}

unsafe extern "system" fn panel_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => {
            let mut at = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: (lparam.0 >> 16 & 0xFFFF) as i16 as i32 };
            let _ = ScreenToClient(hwnd, &mut at);
            // Its top is what it's dragged by.
            let held = with(|p| {
                let (x, y) = p.at(at.x as f32, at.y as f32);
                inside(x, y, (0.0, 0.0, W, TOP)) && p.spot(x, y).is_none()
            });
            LRESULT(if held == Some(true) { HTCAPTION } else { HTCLIENT } as isize)
        }
        WM_WINDOWPOSCHANGED => {
            // Dragged by the user: the glass and the next opening follow.
            with(|p| {
                let mut r = RECT::default();
                if p.sheet.open && GetWindowRect(hwnd, &mut r).as_bool() && r != p.sheet.window && (r.right - r.left, r.bottom - r.top) == (p.sheet.window.right - p.sheet.window.left, p.sheet.window.bottom - p.sheet.window.top) {
                    p.sheet.dragged(r);
                    let area = dockwin::main_display().0;
                    parts(|q| q.put = Some((r.left - area.left, r.top - area.top)));
                }
            });
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let (x, y) = crate::mouse(lparam);
            with(|p| {
                if !p.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    p.tracking = TrackMouseEvent(&mut t).as_bool();
                }
                let (x, y) = p.at(x, y);
                let over = p.spot(x, y);
                if over != p.over {
                    p.over = over;
                    p.draw();
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(|p| {
                p.tracking = false;
                if p.over.take().is_some() {
                    p.draw();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = crate::mouse(lparam);
            with(|p| {
                let (x, y) = p.at(x, y);
                p.down = p.spot(x, y);
                p.over = p.down;
                p.draw();
                if !p.staged() {
                    SetCapture(hwnd);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = crate::mouse(lparam);
            let after = with(|p| {
                let (x, y) = p.at(x, y);
                let pressed = p.down.take().filter(|d| p.spot(x, y) == Some(*d));
                let after = pressed.and_then(|s| click(p, s));
                p.over = p.spot(x, y);
                p.draw();
                after
            })
            .flatten();
            let _ = ReleaseCapture();
            match after {
                Some(After::Close) => close(),
                Some(After::Open(f)) => crate::launch(f.to_string_lossy().into_owned()),
                Some(After::Reveal(f)) => reveal(&f),
                None => {}
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            with(|p| p.down = None);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let by = (wparam.0 >> 16) as i16 as f32 / 120.0;
            with(|p| {
                if p.page.target == 1.0 {
                    p.scroll.target = (p.scroll.target - by * ROW * 1.5).clamp(0.0, p.most_scroll());
                    p.over = None;
                    p.go();
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            match VIRTUAL_KEY(wparam.0 as u16) {
                VK_ESCAPE => close(),
                VK_RETURN => {
                    with(|p| {
                        if p.buttons().first().is_some_and(|b| b.0 == Spot::Allow && b.3) {
                            click(p, Spot::Allow);
                            p.draw();
                        }
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DROP_GLASS => {
            with(|p| p.sheet.frame());
            LRESULT(0)
        }
        WM_DROP_FRAME => {
            with(|p| {
                p.pump.handled();
                if p.pump.running() {
                    p.frame();
                }
            });
            LRESULT(0)
        }
        WM_DROP_NEWS => {
            NEWS.with(|n| {
                if let Some(n) = n.borrow().as_ref() {
                    n.store(false, SeqCst);
                }
            });
            if with(|p| {
                p.look();
                p.finishing && p.over_now()
            }) == Some(true)
            {
                settled();
            }
            LRESULT(0)
        }
        WM_DROP_GROUND => {
            let g = *Box::from_raw(lparam.0 as *mut Ground);
            with(|p| p.grounded(g));
            LRESULT(0)
        }
        WM_DROP_SEEN => {
            let s = *Box::from_raw(lparam.0 as *mut helper::Seen);
            with(|p| p.seen(s));
            LRESULT(0)
        }
        WM_DROP_CHOSEN => {
            let files = *Box::from_raw(lparam.0 as *mut Vec<PathBuf>);
            with(|p| {
                p.add(files);
                p.draw();
            });
            LRESULT(0)
        }
        WM_DROP_TEST if crate::on_stage() => {
            match wparam.0 {
                // The stage's files, as if dropped; held over it; let go.
                1 => {
                    with(|p| {
                        p.add(stage_files());
                        p.draw();
                    });
                }
                2 | 3 => {
                    with(|p| {
                        p.ring.target = if wparam.0 == 2 { 1.0 } else { 0.0 };
                        p.go();
                    });
                }
                4 => end(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == LOOK => {
            let over = with(|p| {
                p.look();
                p.finishing && p.over_now()
            });
            if over == Some(true) {
                settled();
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == WATCH => {
            let over = with(|p| {
                // Another network, or the user let phones in elsewhere.
                if p.sheet.open && p.page.target == 0.0 {
                    p.survey();
                }
                (p.over_now(), p.finishing)
            });
            match over {
                Some((true, true)) => settled(),
                Some((true, false)) => {
                    info!("phone drop: nobody came");
                    end();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == DONE => {
            let _ = KillTimer(hwnd, DONE);
            let gone = PANEL.with(|c| c.try_borrow_mut().ok().and_then(|mut c| if c.as_ref().is_some_and(|p| !p.sheet.open && !p.finishing && p.beam.is_none()) { c.take() } else { None }));
            if let Some(p) = gone {
                drop(p);
                DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            with(|p| p.sheet.timer(wparam.0));
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            with(|p| {
                if p.sheet.open {
                    p.place(false);
                    p.sheet.moved();
                    p.draw();
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            close();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Search's way in: a file or folder by its path.
pub fn send_path(path: &str) {
    send(vec![PathBuf::from(path)], false);
}

/// Its window, for `tide --phone`.
pub fn test(main_said: usize) {
    if main_said == 0 {
        toggle();
    } else if let Some(hwnd) = with(|p| p.sheet.hwnd) {
        unsafe { PostMessageW(hwnd, WM_DROP_TEST, WPARAM(main_said), LPARAM(0)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(here: bool, count: usize, now: Now) -> Group {
        Group { id: 1, here, phone: "iPhone", count, across: 0, size: 1_500_000_000, done: 300_000_000, now, waiting: false, full: false, name: "Beach.mov".into(), paths: Vec::new() }
    }

    #[test]
    fn rows_say_it_shortly() {
        let g = group(true, 13, Now::Going);
        assert_eq!(say(&g, Some(48e6)), ("Receiving 13 files".into(), "48.0 MB/s \u{b7} 25 s left".into()));
        assert_eq!(say(&Group { waiting: true, ..g.clone() }, Some(48e6)).1, "Waiting for the iPhone\u{2026}");
        assert_eq!(say(&group(false, 1, Now::Done), None), ("Beach.mov".into(), "Sent to iPhone \u{b7} 1.5 GB".into()));
        assert_eq!(pace(Some(1e6), 600_000_000), "1.0 MB/s \u{b7} 10 min left");
        assert_eq!(pace(None, 5), "Starting\u{2026}");
    }

    #[test]
    fn speed_over_the_last_seconds() {
        let t = Instant::now();
        let mut b = Bar::new();
        assert_eq!(b.speed(), None);
        for i in 0..100u64 {
            // Slow at first, then steady.
            b.hear(t + Duration::from_millis(100 * i), if i < 50 { i * 10 } else { 500 + (i - 50) * 1_000_000 });
        }
        let v = b.speed().unwrap();
        assert!((9.9e6..10.1e6).contains(&v), "{v}");
        assert!(b.heard.len() < 35);
    }

    #[test]
    fn the_middle_of_a_picture() {
        // Left third blue, middle green, right red.
        let px: Vec<u8> = (0..30 * 10).flat_map(|i| match i % 30 / 10 { 0 => [255, 0, 0, 255], 1 => [0, 255, 0, 255], _ => [0, 0, 255, 255] }).collect();
        let s = square(&px, 30, 10, 4).unwrap();
        assert_eq!(s.len(), 64);
        assert!(s.chunks(4).all(|p| p == [0, 255, 0, 255]));
        // One smaller than asked for.
        assert_eq!(square(&[9; 16], 2, 2, 5).unwrap(), vec![9; 100]);
        assert!(square(&[], 0, 4, 5).is_none());
    }

    #[test]
    fn programs_are_only_shown() {
        assert!(runs(Path::new("C:\\a\\Setup.EXE")) && runs(Path::new("x.lnk")));
        assert!(!runs(Path::new("photo.heic")) && !runs(Path::new("noend")));
    }

    #[test]
    fn everything_fits() {
        assert!(LIST.1 < BUTTON_Y && CARD_Y + CARD + 82.0 <= LIST.1);
        assert!(LIST.0 >= TOP);
    }
}
