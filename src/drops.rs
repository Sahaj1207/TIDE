//! Files dragged from Explorer (or anywhere) onto one of TIDE's windows.
//!
//! The drop target is a small COM object made by hand: the windows crate's
//! own way needs a feature that adds minutes to every build.

use crate::elog;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use windows::core::{w, ComInterface, IUnknown, Interface, Result, GUID, HRESULT};
use windows::Win32::Foundation::{BOOL, E_NOINTERFACE, HWND, POINT, POINTL, S_OK};
use windows::Win32::System::Com::{CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT};
use windows::Win32::System::Ole::{IDropTarget, OleInitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE};
use windows::Win32::UI::Shell::{CLSID_DragDropHelper, DragQueryFileW, IDropTargetHelper, DROPDESCRIPTION, DROPIMAGE_COPY, DROPIMAGE_INVALID, HDROP};

const CF_FILES: u16 = 15;
/// More than this at once isn't taken.
const MOST: u32 = 5000;

/// What happens to files held over a window.
pub enum Drag {
    /// They're at this place (desktop px). Whoever hears says whether
    /// it takes them there.
    At(i32, i32),
    Out,
    Dropped(Vec<PathBuf>),
}

type Heard = fn(HWND, Drag) -> bool;

#[repr(C)]
struct Table {
    query: unsafe extern "system" fn(*mut Target, *const GUID, *mut *mut c_void) -> HRESULT,
    add: unsafe extern "system" fn(*mut Target) -> u32,
    release: unsafe extern "system" fn(*mut Target) -> u32,
    enter: unsafe extern "system" fn(*mut Target, *mut c_void, u32, POINTL, *mut DROPEFFECT) -> HRESULT,
    over: unsafe extern "system" fn(*mut Target, u32, POINTL, *mut DROPEFFECT) -> HRESULT,
    leave: unsafe extern "system" fn(*mut Target) -> HRESULT,
    drop: unsafe extern "system" fn(*mut Target, *mut c_void, u32, POINTL, *mut DROPEFFECT) -> HRESULT,
}

static TABLE: Table = Table { query, add, release, enter, over, leave, drop: dropped };

/// IDropTarget. All calls come on the window's own thread.
#[repr(C)]
struct Target {
    table: *const Table,
    count: AtomicU32,
    hwnd: HWND,
    heard: Heard,
    /// Draws what's being dragged, as over any other window.
    helper: Option<IDropTargetHelper>,
    /// What's held over it now, if it's files.
    held: Option<IDataObject>,
    /// They're wanted where they are.
    on: bool,
}

/// From now on `heard` is told of files held over `hwnd`.
pub fn accept(hwnd: HWND, heard: Heard) {
    unsafe {
        // Said already by others on this thread: that's fine.
        let _ = OleInitialize(std::ptr::null_mut());
        let helper = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok();
        let t = Box::into_raw(Box::new(Target { table: &TABLE, count: AtomicU32::new(1), hwnd, heard, helper, held: None, on: false }));
        let target = IDropTarget::from_raw(t as *mut c_void);
        if let Err(e) = RegisterDragDrop(hwnd, &target) {
            elog!("files can't be dropped here: {}", e.message());
        }
    }
}

/// Before `hwnd` goes.
pub fn refuse(hwnd: HWND) {
    unsafe {
        let _ = RevokeDragDrop(hwnd);
    }
}

unsafe extern "system" fn query(this: *mut Target, what: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if *what == IUnknown::IID || *what == IDropTarget::IID {
        add(this);
        *out = this as *mut c_void;
        S_OK
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn add(this: *mut Target) -> u32 {
    (*this).count.fetch_add(1, SeqCst) + 1
}

unsafe extern "system" fn release(this: *mut Target) -> u32 {
    let left = (*this).count.fetch_sub(1, SeqCst) - 1;
    if left == 0 {
        drop(Box::from_raw(this));
    }
    left
}

unsafe extern "system" fn enter(this: *mut Target, data: *mut c_void, _keys: u32, at: POINTL, effect: *mut DROPEFFECT) -> HRESULT {
    let t = &mut *this;
    let data = IDataObject::from_raw_borrowed(&data).cloned();
    t.held = data.as_ref().filter(|d| has_files(d)).cloned();
    t.on = false;
    ask(t, at);
    *effect = answer(t, *effect);
    if let (Some(h), Some(d)) = (&t.helper, &data) {
        let _ = h.DragEnter(t.hwnd, d, &POINT { x: at.x, y: at.y }, *effect);
    }
    S_OK
}

unsafe extern "system" fn over(this: *mut Target, _keys: u32, at: POINTL, effect: *mut DROPEFFECT) -> HRESULT {
    let t = &mut *this;
    ask(t, at);
    *effect = answer(t, *effect);
    if let Some(h) = &t.helper {
        let _ = h.DragOver(&POINT { x: at.x, y: at.y }, *effect);
    }
    S_OK
}

unsafe extern "system" fn leave(this: *mut Target) -> HRESULT {
    let t = &mut *this;
    if let Some(h) = &t.helper {
        let _ = h.DragLeave();
    }
    if let Some(d) = t.held.take() {
        if std::mem::take(&mut t.on) {
            describe(&d, false);
        }
        (t.heard)(t.hwnd, Drag::Out);
    }
    S_OK
}

unsafe extern "system" fn dropped(this: *mut Target, data: *mut c_void, _keys: u32, at: POINTL, effect: *mut DROPEFFECT) -> HRESULT {
    let t = &mut *this;
    ask(t, at);
    *effect = answer(t, *effect);
    let data = IDataObject::from_raw_borrowed(&data).cloned();
    if let (Some(h), Some(d)) = (&t.helper, &data) {
        let _ = h.Drop(d, &POINT { x: at.x, y: at.y }, *effect);
    }
    if t.held.take().is_some() {
        let taken = std::mem::take(&mut t.on) && *effect == DROPEFFECT_COPY;
        let files = data.as_ref().filter(|_| taken).and_then(|d| files(d).ok()).unwrap_or_default();
        (t.heard)(t.hwnd, if files.is_empty() { Drag::Out } else { Drag::Dropped(files) });
    }
    S_OK
}

/// Are they wanted where they are now?
unsafe fn ask(t: &mut Target, at: POINTL) {
    let Some(d) = t.held.clone() else { return };
    let on = (t.heard)(t.hwnd, Drag::At(at.x, at.y));
    if on != std::mem::replace(&mut t.on, on) {
        describe(&d, on);
    }
}

/// Copied, never moved: the file stays where it is.
fn answer(t: &Target, may: DROPEFFECT) -> DROPEFFECT {
    if t.on && may.0 & DROPEFFECT_COPY.0 != 0 { DROPEFFECT_COPY } else { DROPEFFECT_NONE }
}

fn format(kind: u16) -> FORMATETC {
    FORMATETC { cfFormat: kind, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }
}

fn has_files(d: &IDataObject) -> bool {
    unsafe { d.QueryGetData(&format(CF_FILES)) == S_OK }
}

fn files(d: &IDataObject) -> Result<Vec<PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    unsafe {
        let mut got = d.GetData(&format(CF_FILES))?;
        let list = HDROP(got.Anonymous.hGlobal.0);
        let n = DragQueryFileW(list, u32::MAX, None).min(MOST);
        let mut out = Vec::with_capacity(n as usize);
        for i in 0..n {
            let mut path = vec![0u16; DragQueryFileW(list, i, None) as usize + 1];
            let len = DragQueryFileW(list, i, Some(&mut path)) as usize;
            if len > 0 {
                out.push(PathBuf::from(std::ffi::OsString::from_wide(&path[..len])));
            }
        }
        ReleaseStgMedium(&mut got);
        Ok(out)
    }
}

/// The words Windows shows beside the pointer: "Send to Phone".
fn describe(d: &IDataObject, on: bool) {
    unsafe {
        let words = |t: &str| {
            let mut w = [0u16; 260];
            for (to, c) in w.iter_mut().zip(t.encode_utf16()) {
                *to = c;
            }
            w
        };
        let says = match on {
            true => DROPDESCRIPTION { r#type: DROPIMAGE_COPY, szMessage: words("Send to %1"), szInsert: words("Phone") },
            false => DROPDESCRIPTION { r#type: DROPIMAGE_INVALID, szMessage: [0; 260], szInsert: [0; 260] },
        };
        let Ok(room) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, std::mem::size_of::<DROPDESCRIPTION>()) else { return };
        let p = GlobalLock(room) as *mut DROPDESCRIPTION;
        if p.is_null() {
            return;
        }
        p.write_unaligned(says);
        GlobalUnlock(room);
        let kind = RegisterClipboardFormatW(w!("DropDescription")) as u16;
        let mut medium = STGMEDIUM { tymed: TYMED_HGLOBAL, Anonymous: STGMEDIUM_0 { hGlobal: room }, ..Default::default() };
        // Taken over by the object, unless it refuses.
        if d.SetData(&format(kind), &medium, BOOL(1)).is_err() {
            ReleaseStgMedium(&mut medium);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName};
    use windows::Win32::UI::WindowsAndMessaging::*;

    thread_local! {
        static SAID: RefCell<Vec<String>> = RefCell::new(Vec::new());
    }

    fn heard(_: HWND, d: Drag) -> bool {
        let on = !matches!(d, Drag::At(x, _) if x > 100);
        SAID.with(|s| {
            s.borrow_mut().push(match d {
                Drag::At(x, y) => format!("at {x} {y}"),
                Drag::Out => "out".into(),
                Drag::Dropped(f) => format!("dropped {}", f.iter().map(|p| p.file_name().unwrap().to_string_lossy()).collect::<Vec<_>>().join(",")),
            })
        });
        on
    }

    /// A file of the test's own, as Explorer hands it over; the calls are
    /// made as OLE makes them, with no pointer anywhere near.
    #[test]
    fn a_file_is_dropped() {
        let file = std::env::temp_dir().join(format!("tide drop {}.txt", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        unsafe {
            let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_POPUP, 0, 0, 10, 10, None, None, None, None);
            accept(hwnd, heard);
            let t = Box::into_raw(Box::new(Target { table: &TABLE, count: AtomicU32::new(1), hwnd, heard, helper: None, held: None, on: false }));
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(file.as_os_str()), None).unwrap();
            let data: IDataObject = item.BindToHandler(None, &BHID_DataObject).unwrap();
            let raw = data.as_raw();
            let at = |x, y| POINTL { x, y };
            let mut effect = DROPEFFECT(7);
            let _ = enter(t, raw, 1, at(3, 4), &mut effect);
            assert_eq!(effect, DROPEFFECT_COPY);
            effect = DROPEFFECT(7);
            let _ = over(t, 1, at(500, 6), &mut effect);
            assert_eq!(effect, DROPEFFECT_NONE);
            effect = DROPEFFECT(7);
            let _ = over(t, 1, at(5, 6), &mut effect);
            assert_eq!(effect, DROPEFFECT_COPY);
            let _ = leave(t);
            effect = DROPEFFECT(7);
            let _ = enter(t, raw, 1, at(7, 8), &mut effect);
            let _ = dropped(t, raw, 0, at(7, 8), &mut effect);
            assert_eq!(effect, DROPEFFECT_COPY);
            // Let go where they aren't wanted.
            effect = DROPEFFECT(7);
            let _ = enter(t, raw, 1, at(7, 8), &mut effect);
            effect = DROPEFFECT(7);
            let _ = dropped(t, raw, 0, at(700, 8), &mut effect);
            assert_eq!(effect, DROPEFFECT_NONE);
            // Only a move is allowed: not taken.
            effect = DROPEFFECT(2);
            let _ = enter(t, raw, 1, at(1, 1), &mut effect);
            assert_eq!(effect, DROPEFFECT_NONE);
            let _ = leave(t);
            assert_eq!(release(t), 0);
            refuse(hwnd);
            DestroyWindow(hwnd);
        }
        let _ = std::fs::remove_file(&file);
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let want = ["at 3 4", "at 500 6", "at 5 6", "out", "at 7 8", "at 7 8", &format!("dropped {name}"), "at 7 8", "at 700 8", "out", "at 1 1", "out"].map(String::from);
        SAID.with(|s| assert_eq!(*s.borrow(), want));
    }
}
