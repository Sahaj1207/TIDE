//! The taskbar's stand-in: how background apps' icons reach TIDE while
//! Windows' taskbar is hidden.
//!
//! A program shows an icon in the notification area by sending its data to
//! the first window of class `Shell_TrayWnd` there is, which is Explorer's
//! taskbar. TIDE puts a window of that class, never shown, in front of it.
//! It writes down the icons as they come (extras.rs) and passes everything
//! on to Explorer, whose answer goes back to the program. So Windows'
//! taskbar knows every icon too, and has them all once TIDE quits.
//!
//! It has a thread of its own, as programs wait for its answer. It goes at
//! once when Explorer ends (a new Explorer that finds a taskbar there would
//! not start as one) and comes again with the new Explorer.
//!
//! What the messages look like isn't written down by Microsoft. The layouts
//! here follow ManagedShell (github.com/cairoshell/ManagedShell, Apache
//! License 2.0, src/ManagedShell.WindowsTray), checked on Windows 11.

use crate::{elog, extras, info};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::StationsAndDesktops::{SetThreadDesktop, HDESK};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId, OpenProcess, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::Shell::{SHAllocShared, SHFreeShared, SHLockShared, SHUnlockShared, NIF_GUID, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION};
use windows::Win32::UI::WindowsAndMessaging::*;

const TRAY: PCWSTR = w!("Shell_TrayWnd");
/// The part with the icons: some programs look where it is.
const NOTIFY: PCWSTR = w!("TrayNotifyWnd");
/// Marks a stand-in, for every TIDE to know it by.
const MARK: PCWSTR = w!("TIDE.StandIn");
/// Where Explorer keeps the window that sets badges and progress on
/// taskbar buttons: programs ask the taskbar for it.
const TASKBAND: PCWSTR = w!("TaskbandHWND");
/// To the thread: come in front of Explorer's taskbar again.
const IN_FRONT: u32 = WM_APP + 1;
/// How long Explorer may take to answer.
const PATIENCE: u32 = 3000;

/// What's asked for (COPYDATASTRUCT's dwData).
const APP_BAR: usize = 0;
const ICON: usize = 1;
const WHERE: usize = 3;

/// The stand-in's window and thread; Explorer's taskbar.
static MINE: AtomicIsize = AtomicIsize::new(0);
static THREAD_ID: AtomicU32 = AtomicU32::new(0);
static THEIRS: AtomicIsize = AtomicIsize::new(0);
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
/// TIDE is quitting: no more starts.
static ENDED: AtomicBool = AtomicBool::new(false);

/// Explorer's taskbar, whether or not a stand-in is in front of it.
pub fn real_tray() -> HWND {
    let mut at = HWND(0);
    loop {
        at = unsafe { FindWindowExW(None, at, TRAY, None) };
        if at.0 == 0 || unsafe { GetPropW(at, MARK) }.is_invalid() {
            return at;
        }
    }
}

/// Stand in from now on, and have every program tell its icons again.
pub fn start() {
    start_on(None);
}

/// `desktop`: a desktop of its own to do it on, for the tests.
fn start_on(desktop: Option<HDESK>) {
    let mut thread = THREAD.lock().unwrap_or_else(|e| e.into_inner());
    if ENDED.load(Ordering::Acquire) || thread.as_ref().is_some_and(|t| !t.is_finished()) {
        return;
    }
    let (ready, is_ready) = std::sync::mpsc::channel();
    let made = std::thread::Builder::new().name("standin".into()).spawn(move || {
        if desktop.is_some_and(|d| !unsafe { SetThreadDesktop(d) }.as_bool()) {
            return;
        }
        if let Err(e) = stand(ready) {
            elog!("background apps: {}", e.message());
        }
    });
    match made {
        Ok(t) => *thread = Some(t),
        Err(e) => return elog!("background apps: {e}"),
    }
    let _ = is_ready.recv_timeout(Duration::from_secs(2));
}

/// Stand aside: programs talk to Explorer again, which knows it all.
pub fn stop() {
    let Some(t) = THREAD.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    unsafe { PostThreadMessageW(THREAD_ID.load(Ordering::Acquire), WM_QUIT, WPARAM(0), LPARAM(0)) };
    // It may be waiting for Explorer. TIDE's end takes the window anyway.
    for _ in 0..100 {
        if t.is_finished() {
            let _ = t.join();
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Stand aside for good.
pub fn end() {
    ENDED.store(true, Ordering::Release);
    stop();
}

/// Explorer may have put its taskbar in front: look, and come back. Cheap.
pub fn check() {
    let mine = MINE.load(Ordering::Acquire);
    if mine != 0 && unsafe { FindWindowW(TRAY, None) }.0 != mine {
        unsafe { PostThreadMessageW(THREAD_ID.load(Ordering::Acquire), IN_FRONT, WPARAM(0), LPARAM(0)) };
    }
}

fn stand(ready: std::sync::mpsc::Sender<()>) -> windows::core::Result<()> {
    unsafe {
        let real = real_tray();
        if real.0 == 0 {
            // No Explorer now; its start is heard of (TaskbarCreated).
            return Ok(());
        }
        let mut pid = 0;
        GetWindowThreadProcessId(real, Some(&mut pid));
        let explorer = OpenProcess(PROCESS_SYNCHRONIZE, false, pid)?;
        let instance = GetModuleHandleW(None)?;
        for class in [TRAY, NOTIFY] {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(tray_proc), hInstance: instance.into(), lpszClassName: class, ..Default::default() });
        }
        THEIRS.store(real.0, Ordering::Release);
        THREAD_ID.store(GetCurrentThreadId(), Ordering::Release);
        let r = place_of(real);
        let mine = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, TRAY, None, WS_POPUP, r.left, r.top, r.right - r.left, r.bottom - r.top, None, None, instance, None);
        if mine.0 == 0 {
            let e = windows::core::Error::from_win32();
            CloseHandle(explorer);
            return Err(e);
        }
        SetPropW(mine, MARK, HANDLE(1));
        let band = GetPropW(real, TASKBAND);
        if !band.is_invalid() {
            SetPropW(mine, TASKBAND, band);
        }
        let n = place_of(FindWindowExW(real, None, NOTIFY, None));
        CreateWindowExW(WINDOW_EX_STYLE(0), NOTIFY, None, WS_CHILD, n.left - r.left, n.top - r.top, n.right - n.left, n.bottom - n.top, mine, None, instance, None);
        // Programs with fewer rights than TIDE may send too, as to Explorer.
        ChangeWindowMessageFilterEx(mine, WM_COPYDATA, MSGFLT_ALLOW, None);
        come_in_front(mine);
        MINE.store(mine.0, Ordering::Release);
        let _ = ready.send(());
        info!("background apps: listening{}", if FindWindowW(TRAY, None) == mine { "" } else { ", but not in front" });
        ask_all();

        let mut on = true;
        while on {
            let woke = MsgWaitForMultipleObjects(Some(&[explorer]), false, u32::MAX, QS_ALLINPUT);
            if woke == WAIT_OBJECT_0.0 {
                info!("background apps: Explorer ended");
                break;
            }
            if woke == WAIT_FAILED.0 {
                break;
            }
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                if m.message == WM_QUIT {
                    on = false;
                    break;
                }
                if m.hwnd.0 == 0 && m.message == IN_FRONT {
                    come_in_front(mine);
                }
                DispatchMessageW(&m);
            }
        }
        MINE.store(0, Ordering::Release);
        DestroyWindow(mine);
        CloseHandle(explorer);
        extras::clear();
        Ok(())
    }
}

unsafe fn place_of(w: HWND) -> RECT {
    let mut r = RECT::default();
    GetWindowRect(w, &mut r);
    r
}

unsafe fn come_in_front(mine: HWND) {
    let _ = SetWindowPos(mine, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
}

/// Say what Explorer says when it starts: "the taskbar is there". Programs
/// show their icons again then. TIDE and Explorer needn't hear it.
unsafe fn ask_all() {
    unsafe extern "system" fn tell(w: HWND, message: LPARAM) -> BOOL {
        let mut pid = 0;
        GetWindowThreadProcessId(w, Some(&mut pid));
        let mut explorer = 0;
        GetWindowThreadProcessId(HWND(THEIRS.load(Ordering::Acquire)), Some(&mut explorer));
        if cfg!(test) || (pid != GetCurrentProcessId() && pid != explorer) {
            SendNotifyMessageW(w, message.0 as u32, WPARAM(0), LPARAM(0));
        }
        true.into()
    }
    let message = RegisterWindowMessageW(w!("TaskbarCreated"));
    if message != 0 {
        let _ = EnumWindows(Some(tell), LPARAM(message as isize));
    }
}

/// Hand a message to Explorer's taskbar, and its answer back.
unsafe fn pass_on(msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let mut said = 0usize;
    SendMessageTimeoutW(HWND(THEIRS.load(Ordering::Acquire)), msg, wparam, lparam, SMTO_ABORTIFHUNG, PATIENCE, Some(&mut said));
    LRESULT(said as isize)
}

unsafe fn pass_on_data(sender: WPARAM, what: usize, data: &[u8]) -> LRESULT {
    let c = COPYDATASTRUCT { dwData: what, cbData: data.len() as u32, lpData: data.as_ptr() as *mut _ };
    pass_on(WM_COPYDATA, sender, LPARAM(&c as *const _ as isize))
}

unsafe extern "system" fn tray_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if GetPropW(hwnd, MARK).is_invalid() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    match msg {
        WM_COPYDATA if lparam.0 != 0 => {
            let c = &*(lparam.0 as *const COPYDATASTRUCT);
            if c.lpData.is_null() || c.cbData == 0 {
                return pass_on(msg, wparam, lparam);
            }
            let data = std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize);
            match c.dwData {
                APP_BAR => app_bar(wparam, data),
                ICON => icon(wparam, data),
                WHERE => match parse_where(data).and_then(|(part, id)| extras::place(part, &id)) {
                    Some((x, y)) => LRESULT((x as u16 as u32 | (y as u16 as u32) << 16) as i32 as isize),
                    None => pass_on(msg, wparam, lparam),
                },
                _ => pass_on(msg, wparam, lparam),
            }
        }
        WM_DISPLAYCHANGE => {
            let r = place_of(HWND(THEIRS.load(Ordering::Acquire)));
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
            LRESULT(0)
        }
        // Never seen, whoever says so.
        WM_WINDOWPOSCHANGING => {
            (*(lparam.0 as *mut WINDOWPOS)).flags &= !SWP_SHOWWINDOW;
            LRESULT(0)
        }
        // Some programs look for the taskbar to tell it things.
        WM_CLOSE | WM_COMMAND | WM_SYSCOMMAND | WM_HOTKEY | WM_USER..=0xBFFF => {
            if InSendMessage().as_bool() {
                pass_on(msg, wparam, lparam)
            } else {
                PostMessageW(HWND(THEIRS.load(Ordering::Acquire)), msg, wparam, lparam);
                LRESULT(0)
            }
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// An icon comes, changes or goes.
unsafe fn icon(sender: WPARAM, data: &[u8]) -> LRESULT {
    let mut said = pass_on_data(sender, ICON, data);
    let Some((what, icon)) = parse_icon(data) else { return said };
    if what == NIM_ADD.0 && said.0 == 0 {
        // Explorer has it already: this is news about it.
        let mut again = data.to_vec();
        again[4..8].copy_from_slice(&NIM_MODIFY.0.to_le_bytes());
        said = pass_on_data(sender, ICON, &again);
    }
    let known = [NIM_ADD.0, NIM_MODIFY.0, NIM_DELETE.0, NIM_SETVERSION.0].contains(&what);
    if known && (said.0 != 0 || what == NIM_DELETE.0) {
        // The program's icon is there while it waits.
        extras::news(what, icon);
    }
    said
}

/// SHAppBarMessage: a bar takes room on the screen, or asks about the
/// taskbar. Explorer answers in memory made for whoever got the message, so
/// it needs some of its own.
unsafe fn app_bar(sender: WPARAM, data: &[u8]) -> LRESULT {
    /// The size of an APPBARDATA; where the memory's handle and owner are.
    const BAR: usize = 40;
    const HANDLE_AT: usize = 48;
    const OWNER_AT: usize = 56;
    let theirs = if data.len() == 64 { u64::from_le_bytes(data[HANDLE_AT..OWNER_AT].try_into().unwrap()) } else { 0 };
    if theirs == 0 {
        return pass_on_data(sender, APP_BAR, data);
    }
    let theirs = HANDLE(theirs as isize);
    let owner = number(data, OWNER_AT);
    let mut explorer = 0;
    GetWindowThreadProcessId(HWND(THEIRS.load(Ordering::Acquire)), Some(&mut explorer));
    let mut held = [0u8; BAR];
    let from = SHLockShared(theirs, owner) as *mut u8;
    if from.is_null() {
        return pass_on_data(sender, APP_BAR, data);
    }
    std::ptr::copy_nonoverlapping(from, held.as_mut_ptr(), BAR);
    let copy = SHAllocShared(Some(held.as_ptr() as *const _), BAR as u32, explorer);
    let mut again = data.to_vec();
    again[HANDLE_AT..OWNER_AT].copy_from_slice(&(copy.0 as u64).to_le_bytes());
    again[OWNER_AT..OWNER_AT + 4].copy_from_slice(&explorer.to_le_bytes());
    let said = pass_on_data(sender, APP_BAR, &again);
    let answer = SHLockShared(copy, explorer) as *const u8;
    if !answer.is_null() {
        std::ptr::copy_nonoverlapping(answer, from, BAR);
        SHUnlockShared(answer as *const _);
    }
    SHFreeShared(copy, explorer);
    SHUnlockShared(from as *const _);
    said
}

/// What a program says about its icon (NOTIFYICONDATAW, with every handle
/// four bytes long whatever the program is).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Said {
    pub hwnd: u32,
    pub uid: u32,
    pub flags: u32,
    pub callback: u32,
    pub icon: u32,
    pub tip: String,
    pub state: u32,
    pub state_mask: u32,
    pub version: u32,
    pub guid: u128,
}

fn number(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |v| u32::from_le_bytes(v.try_into().unwrap()))
}

fn guid(b: &[u8], at: usize) -> u128 {
    b.get(at..at + 16).map_or(0, |v| u128::from_le_bytes(v.try_into().unwrap()))
}

fn words(b: &[u8], at: usize, most: usize) -> String {
    let units: Vec<u16> = b.get(at..).unwrap_or(&[]).chunks_exact(2).take(most).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    String::from_utf16_lossy(&units)
}

/// What to do (NIM_...) with which icon. Whatever is missing is 0.
fn parse_icon(b: &[u8]) -> Option<(u32, Said)> {
    const SIGNATURE: u32 = 0x3475_3423;
    if b.len() < 32 || number(b, 0) != SIGNATURE {
        return None;
    }
    let what = number(b, 4);
    let d = &b[8..];
    let flags = number(d, 12);
    // Without the flag there may be anything in its place.
    let guid = if flags & NIF_GUID.0 != 0 { guid(d, 936) } else { 0 };
    Some((what, Said { hwnd: number(d, 4), uid: number(d, 8), flags, callback: number(d, 16), icon: number(d, 20), tip: words(d, 24, 128), state: number(d, 280), state_mask: number(d, 284), version: number(d, 800), guid }))
}

/// Shell_NotifyIconGetRect asks twice: 1 for an icon's top left, 2 for its
/// width and height.
fn parse_where(b: &[u8]) -> Option<(u32, Said)> {
    (b.len() >= 40).then(|| (number(b, 4), Said { hwnd: number(b, 16), uid: number(b, 20), guid: guid(b, 24), ..Default::default() }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, DESKTOP_CONTROL_FLAGS};
    use windows::Win32::System::Threading::{CreateProcessW, TerminateProcess, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTUPINFOW};
    use windows::Win32::UI::Shell::*;

    /// As a program of any age sends it.
    fn said(what: u32, tip: &str) -> Vec<u8> {
        let mut b = vec![0u8; 964];
        let mut put = |at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        for (at, v) in [(0, 0x3475_3423), (4, what), (8, 956), (12, 0x30a7c), (16, 9), (20, 7), (24, 0x8005), (28, 0x10003), (288, 1), (292, 1), (808, 4)] {
            put(at, v);
        }
        for (i, u) in tip.encode_utf16().enumerate() {
            b[32 + i * 2..34 + i * 2].copy_from_slice(&u.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_program_is_understood() {
        let (what, s) = parse_icon(&said(1, "Héllo")).unwrap();
        assert_eq!(what, 1);
        let mut b = said(1, "");
        b[944] = 5;
        assert_eq!(parse_icon(&b).unwrap().1.guid, 0, "not said to be there");
        b[20] = 0x27;
        assert_eq!(parse_icon(&b).unwrap().1.guid, 5);
        assert_eq!(s, Said { hwnd: 0x30a7c, uid: 9, flags: 7, callback: 0x8005, icon: 0x10003, tip: "Héllo".into(), state: 1, state_mask: 1, version: 4, guid: 0 });
    }

    #[test]
    fn nonsense_is_survived() {
        let whole = said(0, &"x".repeat(128));
        for n in 0..whole.len() {
            let _ = parse_icon(&whole[..n]);
            let _ = parse_where(&whole[..n]);
        }
        let mut seed = 7u32;
        for _ in 0..2000 {
            let b: Vec<u8> = (0..964)
                .map(|i| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    if i < 4 { whole[i] } else { (seed >> 24) as u8 }
                })
                .collect();
            assert!(parse_icon(&b).is_some());
        }
        assert!(parse_icon(&[0; 964]).is_none());
    }

    // The rest is tried for real, on a desktop of its own that's never
    // shown: a pretend Explorer and a program that has an icon, each a
    // process, and the stand-in between them.

    const TEST: &str = "TIDE_STANDIN_TEST";
    /// Windows' own "information" picture (IDI_INFORMATION).
    const PICTURE: PCWSTR = PCWSTR(32516 as *const u16);

    fn log(line: &str) {
        use std::io::Write;
        let f = std::env::var(TEST).unwrap();
        writeln!(std::fs::OpenOptions::new().create(true).append(true).open(f).unwrap(), "{line}").unwrap();
    }

    unsafe fn window(class: PCWSTR, proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT) -> HWND {
        let instance = GetModuleHandleW(None).unwrap();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance.into(), lpszClassName: class, ..Default::default() });
        CreateWindowExW(WS_EX_TOPMOST, class, None, WS_POPUP, 10, 20, 300, 40, None, None, instance, None)
    }

    unsafe fn run_messages() {
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            DispatchMessageW(&m);
        }
    }

    unsafe extern "system" fn explorer(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        static HAS: AtomicBool = AtomicBool::new(false);
        if msg == WM_COPYDATA {
            let c = &*(lparam.0 as *const COPYDATASTRUCT);
            let d = std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize);
            if c.dwData == ICON {
                let (what, s) = parse_icon(d).unwrap();
                let ok = match what {
                    0 => !HAS.swap(true, Ordering::Relaxed),
                    2 => HAS.swap(false, Ordering::Relaxed),
                    _ => HAS.load(Ordering::Relaxed),
                };
                log(&format!("explorer: icon {what} {:?} -> {ok}", s.tip));
                return LRESULT(ok as isize);
            }
            if c.dwData == APP_BAR {
                // Explorer looks only in memory made for itself.
                let at = SHLockShared(HANDLE(u64::from_le_bytes(d[48..56].try_into().unwrap()) as isize), GetCurrentProcessId()) as *mut RECT;
                log(&format!("explorer: bar {} {}", number(d, 40), !at.is_null()));
                if !at.is_null() {
                    *(at as *mut u8).add(16).cast::<RECT>() = RECT { left: 1, top: 2, right: 3, bottom: 4 };
                    SHUnlockShared(at as *const _);
                }
                return LRESULT(1);
            }
            return LRESULT(0);
        }
        if msg == WM_USER + 372 {
            log("explorer: told something");
            return LRESULT(55);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe fn tell_icon(hwnd: HWND, what: NOTIFY_ICON_MESSAGE, tip: &str) -> bool {
        let mut d = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 9, uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: WM_APP + 5, hIcon: LoadIconW(None, PICTURE).unwrap(), ..Default::default() };
        for (to, u) in d.szTip.iter_mut().zip(tip.encode_utf16()) {
            *to = u;
        }
        d.Anonymous.uVersion = 4;
        Shell_NotifyIconW(what, &d).as_bool()
    }

    unsafe extern "system" fn program(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == RegisterWindowMessageW(w!("TaskbarCreated")) {
            log(&format!("program: heard, add {} version {}", tell_icon(hwnd, NIM_ADD, "Test Program\nBusy"), tell_icon(hwnd, NIM_SETVERSION, "")));
        } else if msg == WM_APP + 5 {
            log(&format!("program: clicked {:#x} {:#x}", lparam.0 & 0xFFFF, lparam.0 >> 16));
        } else if msg == WM_APP + 9 {
            let mut bar = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, ..Default::default() };
            let ok = SHAppBarMessage(ABM_GETTASKBARPOS, &mut bar);
            log(&format!("program: bar {ok} {} {} {} {}", bar.rc.left, bar.rc.top, bar.rc.right, bar.rc.bottom));
            let id = NOTIFYICONIDENTIFIER { cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: hwnd, uID: 9, ..Default::default() };
            log(&format!("program: icon at {:?}", Shell_NotifyIconGetRect(&id).map(|r| (r.left, r.top, r.right, r.bottom)).ok()));
            log(&format!("program: change {}", tell_icon(hwnd, NIM_MODIFY, "Idle")));
            log(&format!("program: told {}", SendMessageW(FindWindowW(TRAY, None), WM_USER + 372, WPARAM(0), LPARAM(0)).0));
            log("program: done");
        } else if msg == WM_APP + 10 {
            PostQuitMessage(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    #[test]
    #[ignore]
    fn pretend_explorer() {
        if std::env::var_os(TEST).is_some() {
            unsafe {
                window(TRAY, explorer);
                log("explorer: up");
                run_messages();
            }
        }
    }

    #[test]
    #[ignore]
    fn pretend_program() {
        if std::env::var_os(TEST).is_some() {
            unsafe {
                let w = window(w!("TIDE.TestProgram"), program);
                log(&format!("program: add {}", tell_icon(w, NIM_ADD, "Test Program")));
                run_messages();
            }
        }
    }

    /// Ended with the test, however that goes.
    struct Run(HANDLE);

    impl Drop for Run {
        fn drop(&mut self) {
            unsafe {
                TerminateProcess(self.0, 1);
                CloseHandle(self.0);
            }
        }
    }

    unsafe fn run_there(test: &str, desktop: &HSTRING) -> Run {
        let exe = std::env::current_exe().unwrap();
        let mut line: Vec<u16> = format!("\"{}\" --ignored --exact standin::tests::{test}\0", exe.display()).encode_utf16().collect();
        let start = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, lpDesktop: PWSTR(desktop.as_ptr() as *mut _), ..Default::default() };
        let mut made = PROCESS_INFORMATION::default();
        assert!(CreateProcessW(None, PWSTR(line.as_mut_ptr()), None, None, false, CREATE_NO_WINDOW, None, None, &start, &mut made).as_bool());
        CloseHandle(made.hThread);
        Run(made.hProcess)
    }

    #[test]
    fn a_background_app_works_through_the_stand_in() {
        let file = std::env::temp_dir().join(format!("tide-standin-{}.log", std::process::id()));
        std::env::set_var(TEST, &file);
        let read = || std::fs::read_to_string(&file).unwrap_or_default();
        let until = |what: &str| {
            for _ in 0..400 {
                if read().contains(what) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("no {what:?} in:\n{}", read());
        };
        let wait = |what: &str, done: &dyn Fn() -> bool| {
            for _ in 0..400 {
                if done() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("never {what}; so far:\n{}", read());
        };
        std::thread::scope(|s| {
            s.spawn(|| unsafe {
                let name = HSTRING::from(format!("TIDE.Test.{}", GetCurrentProcessId()));
                const ALL: u32 = 0x1000_0000;
                let desktop = CreateDesktopW(&name, None, None, DESKTOP_CONTROL_FLAGS(0), ALL, None).unwrap();
                assert!(SetThreadDesktop(desktop).as_bool());
                let theirs = run_there("pretend_explorer", &name);
                until("explorer: up");
                let _app = run_there("pretend_program", &name);
                until("program: add true");

                start_on(Some(desktop));
                assert_eq!(FindWindowW(TRAY, None).0, MINE.load(Ordering::Acquire));
                assert!(real_tray().0 != 0 && real_tray() != FindWindowW(TRAY, None));
                assert!(!IsWindowVisible(FindWindowW(TRAY, None)).as_bool());
                // Explorer has the icon already; the program hears yes.
                until("program: heard, add true version true");
                wait("listed", &|| extras::list().len() == 1);
                let e = extras::list().remove(0);
                assert_eq!(e.name, "Test Program");
                assert!(e.picture.size >= 16 && !e.picture.plain, "{:?}", e.picture);

                let there = RECT { left: 700, top: 3, right: 720, bottom: 23 };
                extras::placed(&[(e.id, there)]);
                PostMessageW(FindWindowW(w!("TIDE.TestProgram"), None), WM_APP + 9, WPARAM(0), LPARAM(0));
                until("program: done");
                let l = read();
                for line in ["explorer: bar 5 true", "program: bar 1 1 2 3 4", "program: icon at Some((700, 3, 720, 23))", "program: change true", "explorer: icon 1 \"Idle\" -> true", "program: told 55"] {
                    assert!(l.contains(line), "no {line:?} in:\n{l}");
                }
                assert_eq!(extras::list()[0].name, "Idle");

                // Version 4: the icon's number is in there too.
                extras::click(e.id, extras::Button::Left);
                until("program: clicked 0x400 0x9");
                extras::click(e.id, extras::Button::Right);
                until("program: clicked 0x7b 0x9");
                assert!(read().contains("program: clicked 0x201 0x9") && read().contains("program: clicked 0x205 0x9"));

                // Another taskbar in front: back it comes.
                SetWindowPos(real_tray(), HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                assert_eq!(FindWindowW(TRAY, None), real_tray());
                check();
                wait("in front", &|| FindWindowW(TRAY, None).0 == MINE.load(Ordering::Acquire));

                // The program ends without a word.
                PostMessageW(FindWindowW(w!("TIDE.TestProgram"), None), WM_APP + 10, WPARAM(0), LPARAM(0));
                wait("gone", &|| FindWindowW(w!("TIDE.TestProgram"), None).0 == 0);
                extras::prune();
                assert!(extras::list().is_empty());

                // Explorer ends: at once there's no taskbar at all.
                drop(theirs);
                wait("aside", &|| FindWindowW(TRAY, None).0 == 0);
                stop();
            });
        });
        let _ = std::fs::remove_file(&file);
    }
}
