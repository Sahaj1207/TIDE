//! One capture of the screen for everything made of glass.
//!
//! The Dock, the menus and the search bar all show the screen behind them.
//! Starting a capture takes Windows 25 to 120 ms, so it's done on a thread
//! of its own, never on the one that draws; and there's one per display,
//! shared, with its newest frame kept: a menu opened while the Dock is out
//! has its glass at once.
//!
//! A frame arrives when the screen changes. Windows 11 24H2 says where, so
//! each glass is told only about changes behind it. A few seconds after
//! nothing wants the screen any more, the capture ends.

use crate::{elog, info};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use windows::core::{w, ComInterface, PCWSTR};
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("TIDE.Screen");
/// A display changed: wparam = its monitor.
const WM_CHANGED: u32 = WM_APP + 1;
/// A capture has started, or failed to.
const WM_STARTED: u32 = WM_APP + 2;
const REST_TIMER: usize = 1;
/// How long a capture outlives the last glass that wanted it.
const REST_MS: u32 = 4000;

/// A display being captured.
struct Feed {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    size: (u32, u32),
    /// The display's top left on the desktop.
    origin: (i32, i32),
    /// The newest frame. The pool has two buffers: this and the next.
    held: Option<Direct3D11CaptureFrame>,
    count: u64,
    /// News is on its way to the window: don't pile it up.
    told: Arc<AtomicBool>,
}

impl Drop for Feed {
    fn drop(&mut self) {
        if let Some(frame) = self.held.take() {
            let _ = frame.Close();
        }
        let _ = self.pool.Close();
        let _ = self.session.Close();
    }
}

/// Capture objects may be used from any thread; the device is guarded too
/// (SetMultithreadProtected).
struct Movable<T>(T);
unsafe impl<T> Send for Movable<T> {}

enum Job {
    /// Make a display's capture item ahead of time.
    Prepare(isize),
    Start(isize),
    /// Let go of one: that can take a while as well.
    End(Movable<Feed>),
    /// The displays changed: items made for them are stale.
    Forget,
}

type Started = Arc<Mutex<Vec<(isize, windows::core::Result<Movable<Feed>>)>>>;

/// Something made of glass.
struct User {
    id: u32,
    /// Told (with `message`) when the screen behind it changed.
    hwnd: HWND,
    message: u32,
    /// The display it wants; 0: none now.
    monitor: isize,
    /// Only changes in here count (desktop px); None: all do.
    watch: Option<RECT>,
    /// The glass's own window: its redraws aren't changes.
    own: Option<RECT>,
    /// Hasn't had a frame since it asked.
    new: bool,
    /// There's a frame it hasn't taken.
    fresh: bool,
}

struct Screen {
    hwnd: HWND,
    jobs: Sender<Job>,
    started: Started,
    /// None while starting.
    feeds: Vec<(isize, Option<Feed>)>,
    users: Vec<User>,
    last: u32,
    broken: bool,
}

thread_local! {
    static SCREEN: RefCell<Option<Screen>> = RefCell::new(None);
}

fn with<R>(f: impl FnOnce(&mut Screen) -> R) -> Option<R> {
    SCREEN.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// The newest frame of a display, as `see` hands it out.
pub struct View<'a> {
    pub frame: &'a Direct3D11CaptureFrame,
    /// Goes up with every frame.
    pub count: u64,
    pub size: (u32, u32),
    pub origin: (i32, i32),
}

/// A new piece of glass, drawn with `device`: its number.
pub fn join(device: &ID3D11Device, hwnd: HWND, message: u32) -> windows::core::Result<u32> {
    if SCREEN.with(|s| s.borrow().is_none()) {
        let made = make(device)?;
        SCREEN.with(|s| *s.borrow_mut() = Some(made));
    }
    Ok(with(|s| {
        s.last += 1;
        s.users.push(User { id: s.last, hwnd, message, monitor: 0, watch: None, own: None, new: true, fresh: false });
        s.last
    })
    .unwrap_or(0))
}

pub fn part(id: u32) {
    rest(id);
    with(|s| {
        s.users.retain(|u| u.id != id);
        if s.users.is_empty() {
            // Unless there's glass again by then, it all goes.
            unsafe { SetTimer(s.hwnd, REST_TIMER, REST_MS, None) };
        }
    });
}

/// End every capture at once, and let the graphics card go: nothing's made
/// of glass now, or the card's device is gone. Glass made later starts anew.
pub fn close() {
    if let Some(mut s) = SCREEN.with(|s| s.borrow_mut().take()) {
        s.end(|_| true);
        // The thread that starts captures ends with its list of jobs.
        unsafe { DestroyWindow(s.hwnd) };
    }
    crate::lens::let_card_go();
}

/// Glass `id` wants to see `monitor` from now on. False if it can't.
pub fn want(id: u32, monitor: HMONITOR) -> bool {
    with(|s| {
        if s.broken {
            return false;
        }
        let m = monitor.0;
        let Some(u) = s.users.iter_mut().find(|u| u.id == id) else { return false };
        if u.monitor != m {
            u.monitor = m;
            u.new = true;
            u.fresh = false;
        }
        match s.feeds.iter().find(|(f, _)| *f == m) {
            Some((_, Some(feed))) => {
                if u.new && feed.held.is_some() {
                    (u.new, u.fresh) = (false, true);
                }
            }
            Some((_, None)) => {}
            None => {
                s.feeds.push((m, None));
                let _ = s.jobs.send(Job::Start(m));
            }
        }
        true
    })
    .unwrap_or(false)
}

/// Glass `id` doesn't show now.
pub fn rest(id: u32) {
    with(|s| {
        if let Some(u) = s.users.iter_mut().find(|u| u.id == id) {
            if u.monitor != 0 {
                (u.monitor, u.new, u.fresh) = (0, true, false);
                unsafe { SetTimer(s.hwnd, REST_TIMER, REST_MS, None) };
            }
        }
    });
}

pub fn wanted(id: u32) -> bool {
    with(|s| s.users.iter().any(|u| u.id == id && u.monitor != 0)).unwrap_or(false)
}

pub fn watch(id: u32, area: Option<RECT>) {
    with(|s| s.users.iter_mut().filter(|u| u.id == id).for_each(|u| u.watch = area));
}

pub fn own(id: u32, area: Option<RECT>) {
    with(|s| s.users.iter_mut().filter(|u| u.id == id).for_each(|u| u.own = area));
}

/// Is there anything new behind glass `id`? Asking takes it.
pub fn take(id: u32) -> bool {
    with(|s| s.users.iter_mut().find(|u| u.id == id).map(|u| std::mem::take(&mut u.fresh))).flatten().unwrap_or(false)
}

/// Look at the newest frame of the display glass `id` wants.
pub fn see<R>(id: u32, f: impl FnOnce(View) -> R) -> Option<R> {
    with(|s| {
        let m = s.users.iter().find(|u| u.id == id)?.monitor;
        let feed = s.feeds.iter().find(|(f, _)| *f == m)?.1.as_ref()?;
        Some(f(View { frame: feed.held.as_ref()?, count: feed.count, size: feed.size, origin: feed.origin }))
    })
    .flatten()
}

/// Make `monitor`'s capture item ahead of time.
pub fn prepare(monitor: HMONITOR) {
    with(|s| s.jobs.send(Job::Prepare(monitor.0)));
}

/// The displays changed: every capture starts over.
pub fn forget() {
    with(|s| {
        s.end(|_| true);
        let _ = s.jobs.send(Job::Forget);
        let mut wanted: Vec<isize> = s.users.iter().map(|u| u.monitor).filter(|m| *m != 0).collect();
        wanted.sort();
        wanted.dedup();
        for m in wanted {
            s.feeds.push((m, None));
            let _ = s.jobs.send(Job::Start(m));
        }
        for u in &mut s.users {
            (u.new, u.fresh) = (true, false);
        }
    });
}

impl Screen {
    fn end(&mut self, which: impl Fn(isize) -> bool) {
        let mut kept = Vec::new();
        for (m, feed) in self.feeds.drain(..) {
            match feed {
                _ if !which(m) => kept.push((m, feed)),
                Some(f) => drop(self.jobs.send(Job::End(Movable(f)))),
                None => {}
            }
        }
        self.feeds = kept;
    }

    fn take_started(&mut self) {
        let done = std::mem::take(&mut *self.started.lock().unwrap_or_else(|e| e.into_inner()));
        for (m, feed) in done {
            match (feed, self.feeds.iter_mut().find(|(f, on)| *f == m && on.is_none())) {
                (Ok(f), Some(place)) => place.1 = Some(f.0),
                // Nobody waits for it any more.
                (Ok(f), None) => drop(self.jobs.send(Job::End(f))),
                (Err(e), _) => {
                    self.feeds.retain(|(f, on)| *f != m || on.is_some());
                    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                    if !unsafe { GetMonitorInfoW(HMONITOR(m), &mut info) }.as_bool() {
                        // That display's gone; whoever wanted it will ask
                        // for another.
                        continue;
                    }
                    self.broken = true;
                    crate::lens::give_up(&format!("capture failed to start: {}", e.message()));
                }
            }
            self.changed(m);
        }
    }

    /// Take a display's new frames and tell the glass they matter to.
    fn changed(&mut self, monitor: isize) {
        let Some(feed) = self.feeds.iter_mut().find(|(f, _)| *f == monitor).and_then(|(_, f)| f.as_mut()) else { return };
        feed.told.store(false, Ordering::Release);
        while let Ok(frame) = feed.pool.TryGetNextFrame() {
            let dirty = dirty_areas(&frame, feed.origin);
            if let Some(old) = feed.held.replace(frame) {
                let _ = old.Close();
            }
            feed.count += 1;
            for u in self.users.iter_mut().filter(|u| u.monitor == monitor && !u.fresh) {
                if u.new || matters(dirty.as_deref(), u.watch, u.own) {
                    (u.new, u.fresh) = (false, true);
                    unsafe { PostMessageW(u.hwnd, u.message, WPARAM(0), LPARAM(0)) };
                }
            }
        }
    }
}

/// Does any changed area reach `watch`? Changes wholly inside `own` are the
/// glass's own window being redrawn: Windows reports them though the window
/// is left out of the capture. None: Windows can't say what changed.
fn matters(dirty: Option<&[RECT]>, watch: Option<RECT>, own: Option<RECT>) -> bool {
    let (Some(dirty), Some(w)) = (dirty, watch) else { return true };
    dirty.iter().any(|r| {
        let reaches = r.left < w.right && r.right > w.left && r.top < w.bottom && r.bottom > w.top;
        let mine = own.is_some_and(|o| r.left >= o.left && r.top >= o.top && r.right <= o.right && r.bottom <= o.bottom);
        reaches && !mine
    })
}

/// Which parts of the screen changed in `frame` (Windows 11 24H2 says),
/// desktop px. None where Windows can't say.
fn dirty_areas(frame: &Direct3D11CaptureFrame, origin: (i32, i32)) -> Option<Vec<RECT>> {
    use windows::core::{IUnknown, Interface, GUID, HRESULT};
    use windows::Foundation::Collections::IVectorView;
    use windows::Graphics::RectInt32;
    // IDirect3D11CaptureFrame2 (windows.graphics.capture.h): its first
    // method, after IUnknown's three and IInspectable's three, is
    // get_DirtyRegions.
    const FRAME2: GUID = GUID::from_u128(0x37869cfa_2b48_5ebf_9afb_dffd805defdb);
    unsafe {
        let unknown: IUnknown = frame.cast().ok()?;
        let mut raw = std::ptr::null();
        unknown.query(&FRAME2, &mut raw).ok().ok()?;
        let frame2 = IUnknown::from_raw(raw as *mut _);
        let vtable = *(raw as *const *const usize);
        let get: unsafe extern "system" fn(*const std::ffi::c_void, *mut *mut std::ffi::c_void) -> HRESULT = std::mem::transmute(*vtable.add(6));
        let mut list = std::ptr::null_mut();
        get(raw, &mut list).ok().ok()?;
        drop(frame2);
        if list.is_null() {
            return None;
        }
        let regions = IVectorView::<RectInt32>::from_raw(list);
        let mut out = Vec::new();
        for i in 0..regions.Size().ok()? {
            let r = regions.GetAt(i).ok()?;
            let (x, y) = (r.X + origin.0, r.Y + origin.1);
            out.push(RECT { left: x, top: y, right: x + r.Width, bottom: y + r.Height });
        }
        Some(out)
    }
}

fn make(device: &ID3D11Device) -> windows::core::Result<Screen> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(screen_proc), hInstance: instance.into(), lpszClassName: CLASS, ..Default::default() });
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, HWND_MESSAGE, None, instance, None);
        if hwnd.0 == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let (jobs, todo) = channel();
        let started = Started::default();
        let (done, to, dxgi) = (started.clone(), hwnd.0, Movable(device.cast::<IDXGIDevice>()?));
        std::thread::Builder::new()
            .name("screen".into())
            .spawn(move || {
                let dxgi = dxgi;
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                // Kept: making one takes Windows 60 to 100 ms.
                let mut items: Vec<(isize, GraphicsCaptureItem)> = Vec::new();
                while let Ok(job) = todo.recv() {
                    match job {
                        Job::Prepare(m) => drop(item(&mut items, m)),
                        Job::Start(m) => {
                            let t = std::time::Instant::now();
                            let feed = item(&mut items, m).and_then(|i| start(&dxgi.0, &i, m, HWND(to)));
                            info!("screen: capture started in {:.0} ms, off the drawing thread", t.elapsed().as_secs_f32() * 1000.0);
                            done.lock().unwrap_or_else(|e| e.into_inner()).push((m, feed.map(Movable)));
                            PostMessageW(HWND(to), WM_STARTED, WPARAM(0), LPARAM(0));
                        }
                        Job::End(feed) => drop(feed),
                        Job::Forget => items.clear(),
                    }
                }
            })
            .map_err(|e| {
                elog!("screen: no thread: {e}");
                windows::core::Error::from_win32()
            })?;
        Ok(Screen { hwnd, jobs, started, feeds: Vec::new(), users: Vec::new(), last: 0, broken: false })
    }
}

fn item(items: &mut Vec<(isize, GraphicsCaptureItem)>, monitor: isize) -> windows::core::Result<GraphicsCaptureItem> {
    if let Some((_, item)) = items.iter().find(|(m, _)| *m == monitor) {
        return Ok(item.clone());
    }
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(HMONITOR(monitor))? };
    items.push((monitor, item.clone()));
    Ok(item)
}

fn start(dxgi: &IDXGIDevice, item: &GraphicsCaptureItem, monitor: isize, hwnd: HWND) -> windows::core::Result<Feed> {
    unsafe {
        let size = item.Size()?;
        let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(dxgi)?.cast()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
        let told = Arc::new(AtomicBool::new(false));
        let (to, flag) = (hwnd.0, told.clone());
        pool.FrameArrived(&windows::Foundation::TypedEventHandler::new(move |_, _| {
            if !flag.swap(true, Ordering::AcqRel) {
                PostMessageW(HWND(to), WM_CHANGED, WPARAM(monitor as usize), LPARAM(0));
            }
            Ok(())
        }))?;
        let session = pool.CreateCaptureSession(item)?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        // Never a yellow border around the screen: if Windows insists, the
        // glass is Windows' own blur.
        session.SetIsBorderRequired(false)?;
        session.StartCapture()?;
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(HMONITOR(monitor), &mut info);
        Ok(Feed { session, pool, size: (size.Width as u32, size.Height as u32), origin: (info.rcMonitor.left, info.rcMonitor.top), held: None, count: 0, told })
    }
}

unsafe extern "system" fn screen_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CHANGED => {
            with(|s| s.changed(wparam.0 as isize));
            LRESULT(0)
        }
        WM_STARTED => {
            with(|s| s.take_started());
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == REST_TIMER => {
            let _ = KillTimer(hwnd, REST_TIMER);
            if with(|s| s.users.is_empty()).unwrap_or(false) {
                close();
                return LRESULT(0);
            }
            with(|s| {
                let wanted: Vec<isize> = s.users.iter().map(|u| u.monitor).collect();
                s.end(|m| !wanted.contains(&m));
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn only_changes_behind_the_glass_matter() {
        let dock = Some(r(0, 1000, 1920, 1200));
        let own = Some(r(100, 1050, 1800, 1200));
        // Elsewhere; behind; the Dock's own drawing; more than its own.
        assert!(!matters(Some(&[r(0, 0, 500, 500)]), dock, own));
        assert!(matters(Some(&[r(0, 0, 500, 500), r(0, 900, 300, 1100)]), dock, own));
        assert!(!matters(Some(&[r(200, 1060, 260, 1150)]), dock, own));
        assert!(matters(Some(&[r(0, 0, 1920, 1200)]), dock, own));
        // Windows can't say, or the glass moves: always.
        assert!(matters(None, dock, own));
        assert!(matters(Some(&[]), None, None));
        assert!(!matters(Some(&[]), dock, own));
    }
}
