//! Which files are chosen in File Explorer or on the desktop, for Quick Look
//! (look.rs).
//!
//! Explorer is asked for them, on a thread of its own, since it can take its
//! time to answer. It's asked when Space is pressed, and then only while
//! Quick Look is open, which follows the choice as a Mac's does.

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;
use windows::core::{ComInterface, Interface};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible, PostMessageW};

/// The most files looked through at once.
const MOST: u32 = 300;
/// A choice made with the mouse is seen this soon.
const POLL: Duration = Duration::from_millis(250);
/// Explorer gets the key after TIDE does: this long to act on it.
const SOON: Duration = Duration::from_millis(45);

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Its place, or for what isn't in a folder on a disk, its shell name.
    pub path: String,
    /// As Explorer shows it.
    pub name: String,
    /// It has a place on a disk.
    pub real: bool,
}

/// Sent as a `Box<Found>`: what's chosen in that list now. None: the list
/// has gone.
pub struct Found {
    pub list: HWND,
    pub items: Option<Vec<Item>>,
}

pub enum Ask {
    /// Look at this list, and tell when its choice changes.
    Look(isize),
    /// A key went to it: look again soon.
    Again,
    Stop,
}

/// Start the thread that asks; it sends `message` to `hwnd`.
pub fn start(hwnd: HWND, message: u32) -> Sender<Ask> {
    let (to, from) = channel();
    let hwnd = hwnd.0;
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        while let Ok(ask) = from.recv() {
            let mut next = Some(ask);
            while let Some(Ask::Look(list)) = next {
                next = watch(HWND(list), &from, |f| post(HWND(hwnd), message, f));
            }
        }
    });
    to
}

fn post(hwnd: HWND, message: u32, f: Found) {
    let p = Box::into_raw(Box::new(f));
    unsafe {
        if !PostMessageW(hwnd, message, WPARAM(0), LPARAM(p as isize)).as_bool() {
            drop(Box::from_raw(p));
        }
    }
}

/// Follow a list's choice until told otherwise: what was said then.
fn watch(list: HWND, from: &Receiver<Ask>, tell: impl Fn(Found)) -> Option<Ask> {
    let view = unsafe { view_of(list) };
    let mut last = view.as_ref().map(|v| unsafe { chosen(v, true) });
    let none = last.is_none();
    tell(Found { list, items: last.clone() });
    if none {
        return None;
    }
    loop {
        match from.recv_timeout(POLL) {
            Ok(Ask::Again) => std::thread::sleep(SOON),
            Ok(other) => return Some(other),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
        // Gone, or another tab is in front of it.
        if unsafe { !IsWindow(list).as_bool() || !IsWindowVisible(list).as_bool() } {
            tell(Found { list, items: None });
            return None;
        }
        let now = view.as_ref().map(|v| unsafe { chosen(v, false) });
        if now != last {
            last = now;
            tell(Found { list, items: last.clone() });
        }
    }
}

fn number(n: i32) -> VARIANT {
    let mut v = VARIANT::default();
    unsafe {
        (*v.Anonymous.Anonymous).vt = VT_I4;
        (*v.Anonymous.Anonymous).Anonymous.lVal = n;
    }
    v
}

/// The view whose list `list` is, among all of Explorer's windows and their
/// tabs, and the desktop.
unsafe fn view_of(list: HWND) -> Option<IFolderView2> {
    let all: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
    let is_it = |d: IDispatch| -> Option<IFolderView2> {
        let p: IServiceProvider = d.cast().ok()?;
        let mut b = std::ptr::null_mut();
        p.QueryService(&SID_STopLevelBrowser, &IShellBrowser::IID, &mut b).ok()?;
        if b.is_null() {
            return None;
        }
        let v = IShellBrowser::from_raw(b).QueryActiveShellView().ok()?;
        (v.GetWindow().ok()? == list).then(|| v.cast().ok()).flatten()
    };
    let (mut hwnd, mut desktop) = (0, None);
    if all.FindWindowSW(&number(CSIDL_DESKTOP as i32), &VARIANT::default(), SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH, &mut desktop).is_ok() {
        if let Some(v) = desktop.and_then(is_it) {
            return Some(v);
        }
    }
    (0..all.Count().ok()?).find_map(|i| all.Item(number(i)).ok().and_then(is_it))
}

/// What's chosen in a view. `focused`: with nothing chosen, choose what has
/// the keyboard, as Space does in Explorer.
unsafe fn chosen(view: &IFolderView2, focused: bool) -> Vec<Item> {
    let read = || -> Vec<Item> {
        let Ok(all) = view.GetSelection(false) else { return Vec::new() };
        let n = all.GetCount().unwrap_or(0).min(MOST);
        (0..n).filter_map(|i| item(&all.GetItemAt(i).ok()?)).collect()
    };
    let items = read();
    if !items.is_empty() || !focused {
        return items;
    }
    match view.GetFocusedItem() {
        Ok(i) if i >= 0 => {
            let _ = view.SelectItem(i, SVSI_SELECT.0 as u32);
            read()
        }
        _ => items,
    }
}

unsafe fn item(i: &IShellItem) -> Option<Item> {
    let name = |form| -> Option<String> {
        let p = i.GetDisplayName(form).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    };
    let real = name(SIGDN_FILESYSPATH);
    let path = match &real {
        Some(p) => p.clone(),
        None => name(SIGDN_DESKTOPABSOLUTEPARSING)?,
    };
    Some(Item { name: name(SIGDN_NORMALDISPLAY).unwrap_or_else(|| path.clone()), path, real: real.is_some() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::{w, HSTRING};
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// A list of files as Explorer has them, in a window that's never shown,
    /// over a folder made for it.
    #[test]
    fn what_is_chosen_is_read() {
        let dir = std::env::temp_dir().join(format!("tide-chosen-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Folder")).unwrap();
        for n in ["a.txt", "b.png", "c.txt"] {
            std::fs::write(dir.join(n), n).unwrap();
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _ = windows::Win32::System::Ole::OleInitialize(std::ptr::null_mut());
            let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_POPUP, 0, 0, 500, 400, None, None, None, None);
            let browser: IExplorerBrowser = CoCreateInstance(&ExplorerBrowser, None, CLSCTX_INPROC_SERVER).unwrap();
            browser.Initialize(hwnd, &RECT { left: 0, top: 0, right: 500, bottom: 400 }, Some(&FOLDERSETTINGS { ViewMode: FVM_LIST.0 as u32, fFlags: 0 })).unwrap();
            let folder: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(dir.to_string_lossy().as_ref()), None).unwrap();
            browser.BrowseToObject(&folder, 0).unwrap();
            // It fills by itself, given messages.
            let view: IFolderView2 = browser.GetCurrentView().unwrap();
            let settle = |f: &dyn Fn() -> bool| {
                for _ in 0..300 {
                    let mut m = MSG::default();
                    while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                    }
                    if f() {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                false
            };
            assert!(settle(&|| view.ItemCount(SVGIO_ALLVIEW).unwrap_or(0) == 4), "the list is filled");
            assert_eq!(chosen(&view, false), [], "nothing chosen yet");
            let pick = |i: i32, more: bool| view.SelectItem(i, (SVSI_SELECT.0 | if more { 0 } else { SVSI_DESELECTOTHERS.0 }) as u32).unwrap();
            let names = |v: &[Item]| {
                let mut n: Vec<String> = v.iter().map(|i| i.path.rsplit('\\').next().unwrap().to_string()).collect();
                n.sort();
                n
            };
            pick(0, false);
            let one = chosen(&view, false);
            assert_eq!(one.len(), 1);
            assert!(one[0].real && one[0].path.starts_with(&*dir.to_string_lossy()), "{one:?}");
            for i in 1..4 {
                pick(i, true);
            }
            assert_eq!(names(&chosen(&view, false)), ["Folder", "a.txt", "b.png", "c.txt"]);
            // Nothing chosen, but the keyboard is on one: Space chooses it.
            view.SelectItem(2, SVSI_FOCUSED.0 as u32).unwrap();
            for i in 0..4 {
                view.SelectItem(i, SVSI_DESELECT.0 as u32).unwrap();
            }
            assert_eq!(chosen(&view, false), []);
            assert_eq!(chosen(&view, true).len(), 1);
            let _ = browser.Destroy();
            DestroyWindow(hwnd);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The way from a list's window to its view, tried with the desktop's.
    /// Nothing of what's on it is read.
    #[test]
    fn the_desktops_list_is_found() {
        unsafe extern "system" fn look(w: HWND, out: LPARAM) -> windows::Win32::Foundation::BOOL {
            let v = FindWindowExW(w, None, w!("SHELLDLL_DefView"), None);
            if v.0 != 0 && matches!(crate::tasks::class_name(w).as_str(), "Progman" | "WorkerW") {
                *(out.0 as *mut HWND) = v;
            }
            (v.0 == 0).into()
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let mut list = HWND(0);
            EnumWindows(Some(look), LPARAM(&mut list as *mut _ as isize));
            // Without Explorer (a build machine) there's no desktop.
            if list.0 != 0 {
                assert!(view_of(list).is_some());
            }
            assert!(view_of(HWND(1)).is_none());
        }
    }
}
