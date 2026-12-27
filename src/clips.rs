//! What was copied lately, to paste again: Search's Clipboard view.
//!
//! Off until it's turned on. Everything stays in this program's memory:
//! nothing is written to disk or sent anywhere, and it's gone when TIDE
//! quits or its time is up. What apps mark as private (password managers
//! do) is never looked at.
//!
//! A thread of its own listens, because reading what another app copied can
//! mean waiting for that app.

use crate::index::Icon;
use crate::{elog, info, prefs, tasks};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::core::{w, ComInterface, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{HBITMAP, HPALETTE};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::{DragQueryFileW, SHCreateMemStream, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;

const CF_BITMAP: u32 = 2;
const CF_DIB: u32 = 8;
const CF_TEXT: u32 = 13;
const CF_FILES: u32 = 15;

/// At most this many, and this much in all.
const MOST: usize = 100;
const MOST_BYTES: usize = 64 << 20;
/// Longer texts and heavier pictures aren't kept.
const MOST_TEXT: usize = 2 << 20;
const MOST_PICTURE: usize = 24 << 20;
/// Apps put things on the clipboard in several steps: read once it's calm.
const CALM_MS: u32 = 60;
const CALM: usize = 1;
const TIDY: usize = 2;

#[derive(Debug, PartialEq)]
pub enum What {
    /// `rich`: the same with its fonts and colours, for apps that take them.
    Text { text: String, rich: Vec<(u32, Vec<u8>)> },
    Files(Vec<String>),
    Picture { png: Vec<u8>, w: u32, h: u32 },
}

#[derive(Debug)]
pub struct Clip {
    pub id: u64,
    pub what: What,
    /// The app it was copied in: its name and icon.
    pub from: Option<(String, Icon)>,
    at: Instant,
    /// Unix seconds, to say when.
    pub when: u64,
}

impl Clip {
    fn weight(&self) -> usize {
        match &self.what {
            What::Text { text, rich } => text.len() + rich.iter().map(|r| r.1.len()).sum::<usize>(),
            What::Files(f) => f.iter().map(|p| p.len()).sum(),
            What::Picture { png, .. } => png.len(),
        }
    }

    /// One line that says what it is.
    pub fn title(&self) -> String {
        match &self.what {
            What::Text { text, .. } => {
                let line: String = text.split_whitespace().take(40).collect::<Vec<_>>().join(" ");
                line.chars().take(160).collect()
            }
            What::Files(f) => {
                let name = |p: &String| p.rsplit('\\').find(|s| !s.is_empty()).unwrap_or(p).to_string();
                match f.as_slice() {
                    [one] => name(one),
                    [one, rest @ ..] => format!("{} and {} more", name(one), rest.len()),
                    [] => String::new(),
                }
            }
            What::Picture { w, h, .. } => format!("Picture, {w} \u{00D7} {h}"),
        }
    }

    pub fn icon(&self) -> Option<Icon> {
        match &self.what {
            What::Picture { .. } => Some(Icon::Clip(self.id)),
            What::Files(f) => f.first().map(|p| Icon::File(p.clone())),
            What::Text { .. } => self.from.as_ref().map(|f| f.1.clone()).or(Some(Icon::Sign(crate::signs::Sign::Clipboard))),
        }
    }

    /// Whether every typed word is in it.
    pub fn has(&self, words: &[String]) -> bool {
        let hay = match &self.what {
            What::Text { text, .. } => text.to_lowercase(),
            What::Files(f) => f.join("\n").to_lowercase(),
            What::Picture { .. } => "picture image photo screenshot".into(),
        };
        let app = self.from.as_ref().map(|f| f.0.to_lowercase()).unwrap_or_default();
        words.iter().all(|w| hay.contains(w.as_str()) || app.contains(w.as_str()))
    }
}

#[derive(Default)]
struct Store {
    clips: Vec<Arc<Clip>>,
    next: u64,
    /// The listening window, while it's on.
    listener: Option<isize>,
    /// Search's window and message, to say there's something new.
    hears: Option<(isize, u32)>,
    staged: bool,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

struct Held(MutexGuard<'static, Option<Store>>);

impl std::ops::Deref for Held {
    type Target = Store;
    fn deref(&self) -> &Store {
        self.0.as_ref().unwrap()
    }
}

impl std::ops::DerefMut for Held {
    fn deref_mut(&mut self) -> &mut Store {
        self.0.as_mut().unwrap()
    }
}

fn store() -> Held {
    let mut s = STORE.lock().unwrap_or_else(|e| e.into_inner());
    s.get_or_insert_with(Store::default);
    Held(s)
}

/// How long things are kept.
fn age() -> Duration {
    match prefs::get().clips {
        1 => Duration::from_secs(30 * 60),
        3 => Duration::from_secs(7 * 86400),
        _ => Duration::from_secs(8 * 3600),
    }
}

impl Store {
    fn tidy(&mut self, age: Duration) {
        self.clips.retain(|c| c.at.elapsed() < age);
        self.clips.truncate(MOST);
        let mut sum = 0;
        let fits = self.clips.iter().take_while(|c| {
            sum += c.weight();
            sum <= MOST_BYTES
        });
        let fits = fits.count().max(1);
        self.clips.truncate(fits);
    }

    /// The newest goes first; the same thing again only moves there.
    fn add(&mut self, what: What, from: Option<(String, Icon)>, when: u64) {
        let was = self.clips.iter().position(|c| same(&c.what, &what)).map(|i| self.clips.remove(i));
        self.next += 1;
        // Pasted plain, it's still the text with its fonts that's kept.
        let what = match (what, &was) {
            (What::Text { text, rich }, Some(c)) if rich.is_empty() => match &c.what {
                What::Text { rich, .. } => What::Text { text, rich: rich.clone() },
                _ => What::Text { text, rich },
            },
            (what, _) => what,
        };
        let (id, from) = match &was {
            Some(c) => (c.id, c.from.clone().or(from)),
            None => (self.next, from),
        };
        self.clips.insert(0, Arc::new(Clip { id, what, from, at: Instant::now(), when }));
    }
}

fn same(a: &What, b: &What) -> bool {
    match (a, b) {
        (What::Text { text: a, .. }, What::Text { text: b, .. }) => a == b,
        _ => a == b,
    }
}

/// Tell this window when something was copied.
pub fn tell(hwnd: HWND, message: u32) {
    store().hears = Some((hwnd.0, message));
}

/// What's kept, the newest first.
pub fn list() -> Vec<Arc<Clip>> {
    let age = age();
    let mut s = store();
    if !s.staged {
        s.tidy(age);
    }
    s.clips.clone()
}

pub fn get(id: u64) -> Option<Arc<Clip>> {
    store().clips.iter().find(|c| c.id == id).cloned()
}

pub fn remove(id: u64) {
    store().clips.retain(|c| c.id != id);
}

pub fn clear() {
    store().clips.clear();
}

/// Made-up things to show, with the real clipboard left alone.
pub fn pretend() {
    let mut s = store();
    s.staged = true;
    let now = now();
    let notes = Some(("Notes".to_string(), Icon::Sign(crate::signs::Sign::Note)));
    let text = |t: &str| What::Text { text: t.into(), rich: Vec::new() };
    s.add(What::Files(vec!["C:\\Windows\\win.ini".into(), "C:\\Windows\\system.ini".into()]), None, now - 7200);
    s.add(text("https://en.wikipedia.org/wiki/Tide"), notes.clone(), now - 2400);
    if let Some((png, w, h)) = stand_in_picture() {
        s.add(What::Picture { png, w, h }, None, now - 900);
    }
    s.add(text("Flour 250 g\nButter 125 g\nSugar 100 g\nOne egg\n\nMix, chill for half an hour, then bake at 180 degrees until the edges turn gold."), notes.clone(), now - 300);
    s.add(text("The tide turns twice a day."), notes, now - 20);
}

fn stand_in_picture() -> Option<(Vec<u8>, u32, u32)> {
    let (w, h) = (480u32, 300u32);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let wave = ((u * 14.0 + (v * 9.0).cos()).sin() * 0.5 + 0.5) * v;
            px.extend_from_slice(&[(200.0 - 60.0 * wave) as u8, (120.0 + 90.0 * v) as u8, (60.0 + 160.0 * (1.0 - v)) as u8, 255]);
        }
    }
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let b = wic.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGR, w * 4, &px).ok()?;
        Some((to_png(&wic, &b.cast().ok()?, GUID_WICPixelFormat24bppBGR).ok()?, w, h))
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Keep what's copied from now on, or stop and forget it all.
pub fn set_on(on: bool) {
    let mut s = store();
    if s.staged || on == s.listener.is_some() {
        return;
    }
    if !on {
        s.clips.clear();
        if let Some(w) = s.listener.take() {
            unsafe { PostMessageW(HWND(w), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        info!("clipboard history off");
        return;
    }
    let (to, from) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Err(e) = listen(to) {
            elog!("clipboard history couldn't start: {}", e.message());
        }
    });
    s.listener = from.recv().ok();
    info!("clipboard history on: {}", s.listener.is_some());
}

fn listen(ready: std::sync::mpsc::Sender<isize>) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let instance = GetModuleHandleW(None)?;
        let class = w!("TIDE.Clips");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(clips_proc), hInstance: instance.into(), lpszClassName: class, ..Default::default() });
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, HWND_MESSAGE, None, instance, None);
        if hwnd.0 == 0 || !AddClipboardFormatListener(hwnd).as_bool() {
            return Err(windows::core::Error::from_win32());
        }
        SetTimer(hwnd, TIDY, 5 * 60 * 1000, None);
        let _ = ready.send(hwnd.0);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            DispatchMessageW(&m);
        }
    }
    Ok(())
}

unsafe extern "system" fn clips_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CLIPBOARDUPDATE => {
            SetTimer(hwnd, CALM, CALM_MS, None);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == CALM => {
            let _ = KillTimer(hwnd, CALM);
            take(hwnd);
            LRESULT(0)
        }
        WM_TIMER => {
            let age = age();
            store().tidy(age);
            LRESULT(0)
        }
        WM_DESTROY => {
            RemoveClipboardFormatListener(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Something was copied: keep it.
fn take(hwnd: HWND) {
    let owner = unsafe {
        let o = GetClipboardOwner();
        if o.0 != 0 { o } else { GetForegroundWindow() }
    };
    let Some(what) = read(hwnd) else { return };
    let from = source(owner);
    let age = age();
    let hears = {
        let mut s = store();
        if s.listener != Some(hwnd.0) {
            return;
        }
        s.add(what, from, now());
        s.tidy(age);
        s.hears
    };
    if let Some((to, message)) = hears {
        unsafe { PostMessageW(HWND(to), message, WPARAM(0), LPARAM(0)) };
    }
}

/// The app a window belongs to, by name and icon; not TIDE itself.
fn source(hwnd: HWND) -> Option<(String, Icon)> {
    let (exe, id) = tasks::facts_of(hwnd)?;
    let stem = std::path::Path::new(&exe).file_stem()?.to_string_lossy().to_string();
    if stem == "tide" {
        return None;
    }
    let name = tasks::described(&exe).unwrap_or_else(|| {
        let mut c = stem.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or(stem.clone())
    });
    Some((name, id.map(Icon::App).unwrap_or(Icon::File(exe))))
}

/// The clipboard, open until this goes. Another app may have it for a
/// moment: try a few times.
struct Open;

impl Open {
    fn new(hwnd: HWND) -> Option<Open> {
        for _ in 0..8 {
            if unsafe { OpenClipboard(hwnd) }.as_bool() {
                return Some(Open);
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}

fn format(name: PCWSTR) -> u32 {
    unsafe { RegisterClipboardFormatW(name) }
}

fn has(format: u32) -> bool {
    format != 0 && unsafe { IsClipboardFormatAvailable(format) }.as_bool()
}

/// A format's bytes, no more than `most`.
fn bytes(format: u32, most: usize) -> Option<Vec<u8>> {
    unsafe {
        let mem = HGLOBAL(GetClipboardData(format).ok()?.0);
        let n = GlobalSize(mem);
        if n == 0 || n > most {
            return None;
        }
        let p = GlobalLock(mem) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, n).to_vec();
        GlobalUnlock(mem);
        Some(v)
    }
}

/// UTF-16 up to its end mark.
fn utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
    String::from_utf16_lossy(&units)
}

fn read(hwnd: HWND) -> Option<What> {
    let _open = Open::new(hwnd)?;
    // What isn't to be kept.
    if has(format(w!("ExcludeClipboardContentFromMonitorProcessing"))) || has(format(w!("Clipboard Viewer Ignore"))) {
        return None;
    }
    let may = format(w!("CanIncludeInClipboardHistory"));
    if has(may) && bytes(may, 64).is_some_and(|b| b.iter().take(4).all(|x| *x == 0)) {
        return None;
    }
    if has(CF_FILES) {
        let files = unsafe {
            let drop = HDROP(GetClipboardData(CF_FILES).ok()?.0);
            let n = DragQueryFileW(drop, u32::MAX, None);
            (0..n.min(1000)).filter_map(|i| {
                let mut buf = [0u16; 1024];
                let len = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                (len > 0).then(|| String::from_utf16_lossy(&buf[..len]))
            })
            .collect::<Vec<_>>()
        };
        return (!files.is_empty()).then_some(What::Files(files));
    }
    if has(CF_TEXT) {
        let text = utf16(&bytes(CF_TEXT, MOST_TEXT)?);
        if text.trim().is_empty() {
            return None;
        }
        let rich = [w!("HTML Format"), w!("Rich Text Format")].into_iter().map(format).filter(|f| has(*f)).filter_map(|f| Some((f, bytes(f, MOST_TEXT)?))).collect();
        return Some(What::Text { text, rich });
    }
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let png = format(w!("PNG"));
        if has(png) {
            if let Some(b) = bytes(png, MOST_PICTURE) {
                if let Some((w, h)) = size_of_png(&b) {
                    return Some(What::Picture { png: b, w, h });
                }
            }
        }
        if has(CF_BITMAP) {
            let bitmap = HBITMAP(GetClipboardData(CF_BITMAP).ok()?.0);
            let b = wic.CreateBitmapFromHBITMAP(bitmap, HPALETTE(0), WICBitmapIgnoreAlpha).ok()?;
            let (mut w, mut h) = (0, 0);
            b.GetSize(&mut w, &mut h).ok()?;
            let png = to_png(&wic, &b.cast().ok()?, GUID_WICPixelFormat24bppBGR).ok()?;
            return (png.len() <= MOST_PICTURE).then_some(What::Picture { png, w, h });
        }
    }
    None
}

/// The width and height a PNG says it has.
fn size_of_png(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 24 || &b[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let n = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    Some((n(16), n(20)))
}

pub unsafe fn to_png(wic: &IWICImagingFactory, source: &IWICBitmapSource, kind: windows::core::GUID) -> windows::core::Result<Vec<u8>> {
    encode(wic, source, kind, GUID_ContainerFormatPng)
}

/// Pixels as a small JPEG, on white where they're clear: BGRA, premultiplied.
pub fn to_jpeg(bgra: &[u8], w: u32, h: u32) -> windows::core::Result<Vec<u8>> {
    let px: Vec<u8> = bgra.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]].map(|c| c.saturating_add(255 - p[3]))).collect();
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let b = wic.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat24bppBGR, w * 3, &px)?;
        encode(&wic, &b.cast()?, GUID_WICPixelFormat24bppBGR, GUID_ContainerFormatJpeg)
    }
}

unsafe fn encode(wic: &IWICImagingFactory, source: &IWICBitmapSource, kind: windows::core::GUID, into: windows::core::GUID) -> windows::core::Result<Vec<u8>> {
    let stream = CreateStreamOnHGlobal(HGLOBAL(0), true)?;
    let coder = wic.CreateEncoder(&into, std::ptr::null())?;
    coder.Initialize(&stream, WICBitmapEncoderNoCache)?;
    let (mut frame, mut options) = (None, None);
    coder.CreateNewFrame(&mut frame, &mut options)?;
    let frame = frame.ok_or_else(windows::core::Error::from_win32)?;
    frame.Initialize(None)?;
    let (mut w, mut h) = (0, 0);
    source.GetSize(&mut w, &mut h)?;
    frame.SetSize(w, h)?;
    let mut kind = kind;
    frame.SetPixelFormat(&mut kind)?;
    frame.WriteSource(source, std::ptr::null())?;
    frame.Commit()?;
    coder.Commit()?;
    let mem = GetHGlobalFromStream(&stream)?;
    let mut at = Default::default();
    stream.Stat(&mut at, windows::Win32::System::Com::STATFLAG_NONAME)?;
    let n = (at.cbSize as usize).min(GlobalSize(mem));
    let p = GlobalLock(mem) as *const u8;
    let v = if p.is_null() { Vec::new() } else { std::slice::from_raw_parts(p, n).to_vec() };
    GlobalUnlock(mem);
    Ok(v)
}

/// A picture's pixels, BGRA, premultiplied, no more than `most` across.
unsafe fn from_png(png: &[u8], most: u32) -> windows::core::Result<(Vec<u8>, u32, u32)> {
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
    let stream = SHCreateMemStream(Some(png)).ok_or_else(windows::core::Error::from_win32)?;
    let file = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
    let frame = file.GetFrame(0)?;
    let (mut w, mut h) = (0u32, 0u32);
    frame.GetSize(&mut w, &mut h)?;
    let k = (most as f32 / w.max(h).max(1) as f32).min(1.0);
    let (sw, sh) = (((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1));
    let small = wic.CreateBitmapScaler()?;
    small.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant)?;
    let rgb = wic.CreateFormatConverter()?;
    rgb.Initialize(&small, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
    let mut px = vec![0u8; (sw * sh * 4) as usize];
    rgb.CopyPixels(std::ptr::null(), sw * 4, &mut px)?;
    Ok((px, sw, sh))
}

/// A kept picture on a square of `size` px, for its row and its preview.
pub fn picture(id: u64, size: u32) -> Option<Vec<u8>> {
    let clip = get(id)?;
    let What::Picture { png, .. } = &clip.what else { return None };
    let (px, w, h) = unsafe { from_png(png, size) }.ok()?;
    let mut out = vec![0u8; (size * size * 4) as usize];
    let (ox, oy) = ((size - w) / 2, (size - h) / 2);
    for y in 0..h {
        let from = (y * w * 4) as usize;
        let to = (((y + oy) * size + ox) * 4) as usize;
        out[to..to + (w * 4) as usize].copy_from_slice(&px[from..from + (w * 4) as usize]);
    }
    Some(out)
}

/// Pixels as a device-independent bitmap, the form every app takes.
fn dib(px: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(40 + px.len());
    for v in [40u32, w, h] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[1, 0, 32, 0]);
    for v in [0u32, px.len() as u32, 0, 0, 0, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    // The bottom row first.
    for row in px.chunks_exact((w * 4) as usize).rev() {
        out.extend_from_slice(row);
    }
    out
}

/// A list of files as Explorer copies them: a header, then each path.
fn drop_list(files: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [20u32, 0, 0, 0, 1] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for unit in files.iter().flat_map(|f| f.encode_utf16().chain([0])).chain([0]) {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

fn text_bytes(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect()
}

/// Put these on the clipboard, each format of the same thing.
fn write(hwnd: HWND, all: &[(u32, Vec<u8>)]) -> bool {
    if crate::only_staged("write to the clipboard") {
        return true;
    }
    let Some(_open) = Open::new(hwnd) else { return false };
    unsafe {
        EmptyClipboard();
        let mut any = false;
        for (format, b) in all.iter().filter(|a| a.0 != 0) {
            let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, b.len()) else { continue };
            let p = GlobalLock(mem) as *mut u8;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
                GlobalUnlock(mem);
                any |= SetClipboardData(*format, HANDLE(mem.0)).is_ok();
            }
        }
        any
    }
}

pub fn put_text(hwnd: HWND, s: &str) -> bool {
    write(hwnd, &[(CF_TEXT, text_bytes(s))])
}

/// Put a file itself on the clipboard, to paste in Explorer or a chat.
pub fn put_file(hwnd: HWND, path: &str) -> bool {
    write(hwnd, &[(CF_FILES, drop_list(&[path.to_string()]))])
}

/// The text on the clipboard now.
pub fn text_now(hwnd: HWND) -> Option<String> {
    if crate::only_staged("read the clipboard") {
        return None;
    }
    let _open = Open::new(hwnd)?;
    has(CF_TEXT).then(|| bytes(CF_TEXT, usize::MAX).map(|b| utf16(&b))).flatten()
}

/// Put a kept thing back on the clipboard; `plain`: its text without fonts
/// and colours.
pub fn put_back(hwnd: HWND, id: u64, plain: bool) -> bool {
    let Some(clip) = get(id) else { return false };
    if store().staged {
        return true;
    }
    match &clip.what {
        What::Text { text, rich } => {
            let mut all = vec![(CF_TEXT, text_bytes(text))];
            if !plain {
                all.extend(rich.iter().cloned());
            }
            write(hwnd, &all)
        }
        What::Files(f) => write(hwnd, &[(CF_FILES, drop_list(f))]),
        What::Picture { png, .. } => {
            let mut all = vec![(format(w!("PNG")), png.clone())];
            if let Ok((px, w, h)) = unsafe { from_png(png, u32::MAX) } {
                all.push((CF_DIB, dib(&px, w, h)));
            }
            write(hwnd, &all)
        }
    }
}

/// The web address a text is, if it's just that.
pub fn link(text: &str) -> Option<String> {
    let t = text.trim();
    let one = !t.contains(char::is_whitespace) && t.len() < 2048;
    (one && (t.starts_with("https://") || t.starts_with("http://"))).then(|| t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> What {
        What::Text { text: s.into(), rich: Vec::new() }
    }

    #[test]
    fn the_same_again_only_moves_up() {
        let mut s = Store::default();
        s.add(text("one"), Some(("Notes".into(), Icon::Own)), 1);
        s.add(text("two"), None, 2);
        s.add(text("one"), None, 3);
        assert_eq!(s.clips.len(), 2);
        assert_eq!(s.clips[0].title(), "one");
        // Still from the app it first came from, and the same one to paste.
        assert_eq!(s.clips[0].from.as_ref().unwrap().0, "Notes");
        assert_eq!((s.clips[0].id, s.clips[0].when), (1, 3));
        // Pasted without its fonts, it keeps them here.
        s.add(What::Text { text: "one".into(), rich: vec![(9, vec![1])] }, None, 4);
        s.add(text("one"), None, 5);
        assert_eq!(s.clips.len(), 2);
        assert!(matches!(&s.clips[0].what, What::Text { rich, .. } if rich.len() == 1));
    }

    #[test]
    fn old_and_heavy_ones_go() {
        let mut s = Store::default();
        for i in 0..MOST + 20 {
            s.add(text(&format!("{i}")), None, 0);
        }
        s.tidy(Duration::from_secs(60));
        assert_eq!(s.clips.len(), MOST);
        assert_eq!(s.clips[0].title(), format!("{}", MOST + 19));
        for i in 0..4 {
            s.add(What::Picture { png: vec![i; MOST_BYTES / 3], w: 1, h: 1 }, None, 0);
        }
        s.tidy(Duration::from_secs(60));
        assert_eq!(s.clips.len(), 3);
        s.tidy(Duration::ZERO);
        // Never nothing because of weight, but nothing because of age.
        assert!(s.clips.is_empty());
    }

    #[test]
    fn titles_are_one_line() {
        let clip = |what| Clip { id: 0, what, from: None, at: Instant::now(), when: 0 };
        assert_eq!(clip(text("  a\n\tb   c ")).title(), "a b c");
        assert_eq!(clip(What::Files(vec!["C:\\x\\a.txt".into()])).title(), "a.txt");
        assert_eq!(clip(What::Files(vec!["C:\\x\\a.txt".into(), "C:\\b".into(), "C:\\c".into()])).title(), "a.txt and 2 more");
        assert!(clip(text("Green Tea")).has(&["tea".into(), "gre".into()]));
        assert!(!clip(text("Green Tea")).has(&["milk".into()]));
    }

    #[test]
    fn pictures_go_there_and_back() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let (png, w, h) = stand_in_picture().unwrap();
        assert_eq!(size_of_png(&png), Some((w, h)));
        let (px, sw, sh) = unsafe { from_png(&png, 240) }.unwrap();
        assert_eq!((sw, sh), (240, 150));
        assert!(px.chunks_exact(4).all(|p| p[3] == 255));
        let whole = unsafe { from_png(&png, u32::MAX) }.unwrap();
        let d = dib(&whole.0, w, h);
        assert_eq!(d.len(), 40 + (w * h * 4) as usize);
        // Its last row in memory is the picture's top one.
        assert_eq!(&d[d.len() - (w * 4) as usize..][..4], &whole.0[..4]);
    }

    #[test]
    fn lists_of_files_read_back() {
        let b = drop_list(&["C:\\a b.txt".into(), "D:\\c".into()]);
        assert_eq!(b[0], 20);
        assert_eq!(utf16(&b[20..]), "C:\\a b.txt");
        assert_eq!(&b[b.len() - 4..], &[0, 0, 0, 0]);
        assert_eq!(utf16(&text_bytes("Hé 🌊")), "Hé 🌊");
        assert_eq!(link(" https://a.b/c "), Some("https://a.b/c".into()));
        assert_eq!(link("see https://a.b"), None);
    }
}
