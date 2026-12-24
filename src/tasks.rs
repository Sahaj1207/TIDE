//! What the Dock shows: the apps kept in it and the apps that are open.
//!
//! Kept apps live in %LOCALAPPDATA%\TIDE\dock.tsv. The first time, the
//! list starts as File Explorer, the apps pinned to the Windows taskbar (in
//! the taskbar's order) and Settings, as a Mac's Dock starts with Finder.
//!
//! Open apps are the windows Alt+Tab would offer, grouped by app: by the
//! app's id (AppUserModelID) where the window has one, else by its program.

use crate::index::{take_string, Icon, Item, Kind, SETTINGS_APP};
use std::collections::HashMap;
use windows::core::{ComInterface, GUID, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, ERROR_SUCCESS, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Com::CLSIDFromString;
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY};
use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PropVariantToStringAlloc, SHGetPropertyStoreForWindow, PROPERTYKEY};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// System.AppUserModel.ID
const AUMID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };
/// System.Link.TargetParsingPath
const LINK_TARGET: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), pid: 2 };

pub const EXPLORER_APP: &str = "Microsoft.Windows.Explorer";
pub const RECYCLE_BIN: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";

/// An app kept in the Dock.
#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    pub name: String,
    /// Its id in the Apps folder, when it has one.
    pub app: Option<String>,
    /// Otherwise, what to open (a shortcut or a program).
    pub path: Option<String>,
    /// The program its windows run, for knowing it's open.
    pub program: Option<String>,
}

impl Pin {
    pub fn key(&self) -> String {
        match (&self.app, &self.path) {
            (Some(a), _) => format!("app:{}", a.to_lowercase()),
            (None, Some(p)) => format!("path:{}", p.to_lowercase()),
            _ => format!("name:{}", self.name.to_lowercase()),
        }
    }

    pub fn open_target(&self) -> Option<String> {
        self.app.as_ref().map(|a| format!("shell:AppsFolder\\{a}")).or_else(|| self.path.clone())
    }

    pub fn icon(&self) -> Option<Icon> {
        self.app.as_ref().map(|a| Icon::App(a.clone())).or_else(|| self.path.as_ref().map(|p| Icon::File(p.clone())))
    }

    /// The program, from what's known or from a path-like app id.
    pub fn program(&self) -> Option<String> {
        self.program.clone().or_else(|| self.app.as_deref().and_then(id_to_path)).map(|p| p.to_lowercase())
    }

    /// Its program or shortcut as a file, for showing it in Explorer.
    pub fn file(&self) -> Option<String> {
        let id = self.app.as_deref().and_then(id_to_path);
        self.program.clone().or(id).or_else(|| self.path.clone()).filter(|f| looks_like_path(f))
    }

    fn from_item(item: &Item) -> Pin {
        Pin { name: item.name.clone(), app: Some(item.target.clone()), path: None, program: item.program.clone() }
    }
}

/// An open window that Alt+Tab would show.
#[derive(Clone, Debug)]
pub struct Win {
    pub hwnd: HWND,
    pub aumid: Option<String>,
    /// The program, lower case.
    pub exe: Option<String>,
}

impl Win {
    /// What groups it with its app's other windows.
    pub fn group(&self) -> String {
        match (&self.aumid, &self.exe) {
            (Some(a), _) => format!("app:{}", a.to_lowercase()),
            (None, Some(e)) => format!("exe:{e}"),
            _ => format!("hwnd:{}", self.hwnd.0),
        }
    }

    pub fn belongs_to(&self, pin: &Pin) -> bool {
        if let (Some(a), Some(b)) = (&self.aumid, &pin.app) {
            if a.eq_ignore_ascii_case(b) {
                return true;
            }
        }
        // A window with its own app id belongs to that app only (Chrome's
        // web apps run chrome.exe too).
        if self.aumid.is_some() && pin.app.as_deref().map(|a| a.contains('!') || !looks_like_path(a)).unwrap_or(false) {
            return false;
        }
        matches!((&self.exe, pin.program()), (Some(e), Some(p)) if *e == p)
    }
}

fn looks_like_path(s: &str) -> bool {
    s.contains('\\') || s.contains(':')
}

/// An Apps folder id that names a program ("{known folder}\\dir\\app.exe"
/// or a full path) as that program's path.
pub fn id_to_path(id: &str) -> Option<String> {
    if !id.to_lowercase().ends_with(".exe") {
        return None;
    }
    if let Some(rest) = id.strip_prefix('{') {
        let (guid, tail) = rest.split_once('}')?;
        let guid = unsafe { CLSIDFromString(&HSTRING::from(format!("{{{guid}}}"))).ok()? };
        let folder = unsafe { take_string(SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None).ok()?) };
        return Some(format!("{folder}{tail}"));
    }
    looks_like_path(id).then(|| id.to_string())
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<HWND>);
    list.push(hwnd);
    BOOL(1)
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Would Alt+Tab offer this window?
fn is_app_window(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let app = ex & WS_EX_APPWINDOW.0 != 0;
        if !app && (ex & WS_EX_TOOLWINDOW.0 != 0 || ex & WS_EX_NOACTIVATE.0 != 0 || GetWindow(hwnd, GW_OWNER).0 != 0) {
            return false;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4);
        if cloaked != 0 || GetWindowTextLengthW(hwnd) == 0 {
            return false;
        }
        // Overlays aren't app windows: click-through ones (FLOAT's island)
        // and always-on-top pieces with no title bar (a game's).
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if ex & WS_EX_TRANSPARENT.0 != 0 || (ex & WS_EX_TOPMOST.0 != 0 && style & WS_CAPTION.0 != WS_CAPTION.0) {
            return false;
        }
        !matches!(class_name(hwnd).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
    }
}

fn window_aumid(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut store: Option<IPropertyStore> = None;
        SHGetPropertyStoreForWindow(hwnd, &IPropertyStore::IID, &mut store as *mut _ as *mut _).ok()?;
        let mut v = store?.GetValue(&AUMID).ok()?;
        let s = PropVariantToStringAlloc(&v).ok().map(take_string);
        let _ = PropVariantClear(&mut v);
        s.filter(|s| !s.is_empty())
    }
}

/// A process's program (lower case) and, for a packaged app (from the
/// Store or an MSIX), its app id, which its windows don't carry themselves.
fn process_facts(pid: u32) -> (Option<String>, Option<String>) {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return (None, None) };
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let exe = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).as_bool().then(|| String::from_utf16_lossy(&buf[..n as usize]).to_lowercase());
        let mut id = [0u16; 256];
        let mut len = id.len() as u32;
        let packaged = GetApplicationUserModelId(h, &mut len, PWSTR(id.as_mut_ptr())) == ERROR_SUCCESS;
        let aumid = packaged.then(|| String::from_utf16_lossy(&id[..(len as usize).saturating_sub(1)])).filter(|s| !s.is_empty());
        let _ = CloseHandle(h);
        (exe, aumid)
    }
}

/// The open app windows, front to back, leaving out TIDE's own.
pub fn windows() -> Vec<Win> {
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut all as *mut _ as isize));
    }
    let me = unsafe { GetCurrentProcessId() };
    let mut facts: HashMap<u32, (Option<String>, Option<String>)> = HashMap::new();
    let mut out = Vec::new();
    for hwnd in all {
        if !is_app_window(hwnd) {
            continue;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == me {
            continue;
        }
        let (exe, package_id) = facts.entry(pid).or_insert_with(|| process_facts(pid)).clone();
        let mut aumid = window_aumid(hwnd).or(package_id);
        if aumid.is_none() && class_name(hwnd) == "CabinetWClass" {
            aumid = Some(EXPLORER_APP.to_string());
        }
        // A Store app's frame with nothing in it yet.
        if aumid.is_none() && exe.as_deref().is_some_and(|e| e.ends_with("\\applicationframehost.exe")) {
            continue;
        }
        out.push(Win { hwnd, aumid, exe });
    }
    out
}

/// Bring an app forward, as clicking its icon in a Mac's Dock does: all its
/// open windows come to the front, the most recent on top; if they're all
/// minimized (or it's already in front with some minimized) one comes back.
/// `wins` are front to back.
pub fn bring_forward(wins: &[HWND]) {
    unsafe {
        let Some(&first) = wins.first() else { return };
        let open: Vec<HWND> = wins.iter().copied().filter(|w| !IsIconic(*w).as_bool()).collect();
        let front = GetForegroundWindow();
        let target = if open.is_empty() || (open[0] == front && open.len() < wins.len()) {
            let w = wins.iter().copied().find(|w| IsIconic(*w).as_bool()).unwrap_or(first);
            ShowWindow(w, SW_RESTORE);
            w
        } else {
            for &w in open.iter().rev().skip(1) {
                let _ = SetWindowPos(w, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
            }
            open[0]
        };
        if !SetForegroundWindow(target).as_bool() || GetForegroundWindow() != target {
            SwitchToThisWindow(target, true);
        }
    }
}

/// What's in front.
pub enum Front {
    App(HWND),
    /// The desktop itself, nothing open over it.
    Desktop,
    /// TIDE's own window, a system panel, or nothing.
    Other,
}

pub fn front() -> Front {
    unsafe {
        let w = GetAncestor(GetForegroundWindow(), GA_ROOTOWNER);
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, Some(&mut pid));
        if w.0 == 0 || pid == GetCurrentProcessId() {
            return Front::Other;
        }
        match class_name(w).as_str() {
            "Progman" | "WorkerW" => Front::Desktop,
            _ if is_app_window(w) => Front::App(w),
            _ => Front::Other,
        }
    }
}

/// A window's title.
pub fn title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Put away, with its button on the taskbar only.
pub fn is_minimized(hwnd: HWND) -> bool {
    unsafe { IsIconic(hwnd).as_bool() }
}

/// Bring one window back, in front.
pub fn restore(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            ShowWindow(hwnd, SW_RESTORE);
        }
        if !SetForegroundWindow(hwnd).as_bool() || GetForegroundWindow() != hwnd {
            SwitchToThisWindow(hwnd, true);
        }
    }
}

/// Every one of an app's windows open and in front.
pub fn show_all(wins: &[HWND]) {
    unsafe {
        for &w in wins.iter().rev().filter(|w| IsIconic(**w).as_bool()) {
            ShowWindowAsync(w, SW_RESTORE);
        }
    }
    bring_forward(wins);
}

/// Put an app's windows away (the nearest Windows has to a Mac's Hide).
pub fn minimize(wins: &[HWND]) {
    for &w in wins {
        unsafe { ShowWindowAsync(w, SW_MINIMIZE) };
    }
}

/// Fill the screen, or go back to the size before (a Mac's Zoom).
pub fn zoom(hwnd: HWND) {
    unsafe { ShowWindowAsync(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE }) };
}

/// Fill the left or right half of its display.
pub fn half(hwnd: HWND, right: bool) {
    unsafe {
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            ShowWindow(hwnd, SW_RESTORE);
        }
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
        let (mut outer, mut seen) = (RECT::default(), RECT::default());
        GetWindowRect(hwnd, &mut outer);
        if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut seen as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32).is_err() {
            seen = outer;
        }
        let r = half_of(info.rcWork, right, outer, seen);
        let _ = SetWindowPos(hwnd, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_ASYNCWINDOWPOS);
    }
}

/// Where a window goes to look like it fills half of `work`: its real edges
/// (`outer`) reach past the ones it shows (`seen`).
fn half_of(work: RECT, right: bool, outer: RECT, seen: RECT) -> RECT {
    let middle = (work.left + work.right) / 2;
    let (l, r) = if right { (middle, work.right) } else { (work.left, middle) };
    RECT { left: l + outer.left - seen.left, top: work.top + outer.top - seen.top, right: r + outer.right - seen.right, bottom: work.bottom + outer.bottom - seen.bottom }
}

/// Ask an app to quit by closing its windows, as clicking each one's close
/// button does: it can still ask about unsaved work.
pub fn quit(wins: &[HWND]) {
    for &w in wins {
        unsafe { PostMessageW(w, WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

fn dock_path() -> std::path::PathBuf {
    crate::index::usage_path().with_file_name("dock.tsv")
}

fn field(s: &str) -> Option<String> {
    (!s.is_empty() && s != "-").then(|| s.to_string())
}

/// The kept apps, if they've been saved before.
pub fn saved_pins() -> Option<Vec<Pin>> {
    let text = std::fs::read_to_string(dock_path()).ok()?;
    let pins: Vec<Pin> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split('\t');
            let name = f.next()?.to_string();
            let (app, path, program) = (f.next().and_then(field), f.next().and_then(field), f.next().and_then(field));
            (app.is_some() || path.is_some()).then_some(Pin { name, app, path, program })
        })
        .collect();
    Some(pins)
}

pub fn save_pins(pins: &[Pin]) {
    let mut out = String::from("# The apps kept in TIDE's Dock, in order: name, Apps folder id, path, program\n");
    let dash = |s: &Option<String>| s.clone().unwrap_or_else(|| "-".into());
    for p in pins {
        out.push_str(&format!("{}\t{}\t{}\t{}\n", p.name, dash(&p.app), dash(&p.path), dash(&p.program)));
    }
    let path = dock_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, out) {
        crate::elog!("couldn't save the Dock's apps: {e}");
    }
}

/// The taskbar's pins, in order, as Windows keeps them: shortcuts in a
/// folder, and their order (Store apps' too) in a registry value.
fn taskbar_pins(items: &[Item]) -> Vec<Pin> {
    let order = taskband();
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };
    // Names in it are UTF-16 at any byte offset: search bytes, case folded.
    let fold = |b: u8| b.to_ascii_lowercase();
    let hay: Vec<u8> = order.iter().map(|&b| fold(b)).collect();
    let find = |needle: &str| -> Option<usize> {
        let n: Vec<u8> = utf16(needle).into_iter().map(fold).collect();
        if n.is_empty() || hay.len() < n.len() {
            return None;
        }
        hay.windows(n.len()).position(|w| w == n.as_slice())
    };
    let mut found: Vec<(usize, Pin)> = Vec::new();

    let folder = std::env::var_os("APPDATA").map(std::path::PathBuf::from).map(|a| a.join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar"));
    if let Some(dir) = folder.and_then(|d| std::fs::read_dir(d).ok()) {
        for entry in dir.flatten() {
            let path = entry.path();
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
                continue;
            }
            let path_s = path.to_string_lossy().to_string();
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let (target, aumid) = link_facts(&path_s);
            let target_l = target.as_ref().map(|t| t.to_lowercase());
            let item = items.iter().filter(|i| i.kind == Kind::App).find(|i| {
                aumid.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&i.target))
                    || target_l.as_deref().is_some_and(|t| i.program.as_deref().is_some_and(|p| p.to_lowercase() == t))
            });
            let item = item.or_else(|| items.iter().find(|i| i.kind == Kind::App && i.name.eq_ignore_ascii_case(&stem)));
            let pin = match item {
                Some(i) => Pin::from_item(i),
                None => Pin { name: stem.clone(), app: None, path: Some(path_s), program: target },
            };
            let at = find(&format!("{stem}.lnk")).unwrap_or(usize::MAX);
            found.push((at, pin));
        }
    }
    // Store apps pinned to the taskbar are kept by their app id.
    for item in items.iter().filter(|i| i.kind == Kind::App && i.target.contains('!')) {
        if let Some(at) = find(&item.target) {
            found.push((at, Pin::from_item(item)));
        }
    }
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, p)| p).collect()
}

fn taskband() -> Vec<u8> {
    unsafe {
        let key = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband");
        let value = HSTRING::from("Favorites");
        let mut size = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, &key, &value, RRF_RT_REG_BINARY, None, None, Some(&mut size)).is_err() || size == 0 {
            return Vec::new();
        }
        let mut buf = vec![0u8; size as usize];
        if RegGetValueW(HKEY_CURRENT_USER, &key, &value, RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)).is_err() {
            return Vec::new();
        }
        buf.truncate(size as usize);
        buf
    }
}

/// A shortcut's program and app id.
fn link_facts(path: &str) -> (Option<String>, Option<String>) {
    unsafe {
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem2>(&HSTRING::from(path), None) else { return (None, None) };
        let get = |k: &PROPERTYKEY| item.GetString(k).ok().map(take_string).filter(|s| !s.is_empty());
        (get(&LINK_TARGET), get(&AUMID))
    }
}

/// The Dock's apps the first time: File Explorer, the taskbar's pins, Settings.
pub fn first_pins(items: &[Item]) -> Vec<Pin> {
    let by_id = |id: &str| items.iter().find(|i| i.target.eq_ignore_ascii_case(id)).map(Pin::from_item);
    let mut pins = vec![by_id(EXPLORER_APP).unwrap_or(Pin { name: "File Explorer".into(), app: Some(EXPLORER_APP.into()), path: None, program: Some("C:\\Windows\\explorer.exe".into()) })];
    pins.extend(taskbar_pins(items));
    if let Some(settings) = by_id(SETTINGS_APP) {
        pins.push(settings);
    }
    let mut seen = std::collections::HashSet::new();
    pins.retain(|p| seen.insert(p.key()));
    pins
}

/// The name and icon of an open app that isn't kept: from Start's apps
/// where it's one of them, else from its program.
pub fn describe(win: &Win, items: &[Item]) -> Pin {
    let item = items.iter().filter(|i| i.kind == Kind::App).find(|i| {
        win.aumid.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&i.target))
            || (win.aumid.is_none() && win.exe.as_deref().is_some_and(|e| i.program.as_deref().map(|p| p.to_lowercase()).or_else(|| id_to_path(&i.target).map(|p| p.to_lowercase())).as_deref() == Some(e)))
    });
    match item {
        Some(i) => Pin::from_item(i),
        None => {
            let exe = win.exe.clone();
            let stem = exe.as_deref().and_then(|e| std::path::Path::new(e).file_stem().map(|s| s.to_string_lossy().to_string())).unwrap_or_else(|| "App".into());
            let mut name: Vec<char> = stem.chars().collect();
            if let Some(c) = name.first_mut() {
                *c = c.to_ascii_uppercase();
            }
            Pin { name: name.into_iter().collect(), app: None, path: exe.clone(), program: exe }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(app: Option<&str>, program: Option<&str>) -> Pin {
        Pin { name: "x".into(), app: app.map(String::from), path: None, program: program.map(String::from) }
    }

    fn win(aumid: Option<&str>, exe: Option<&str>) -> Win {
        Win { hwnd: HWND(1), aumid: aumid.map(String::from), exe: exe.map(String::from) }
    }

    #[test]
    fn halves_meet_in_the_middle() {
        let work = RECT { left: 0, top: 30, right: 1920, bottom: 1200 };
        // Windows 11's unseen 7 px borders.
        let (outer, seen) = (RECT { left: 93, top: 100, right: 507, bottom: 407 }, RECT { left: 100, top: 100, right: 500, bottom: 400 });
        assert_eq!(half_of(work, false, outer, seen), RECT { left: -7, top: 30, right: 967, bottom: 1207 });
        assert_eq!(half_of(work, true, outer, seen), RECT { left: 953, top: 30, right: 1927, bottom: 1207 });
    }

    #[test]
    fn windows_find_their_app() {
        let code = pin(Some("{6D809377-6AF0-444B-8957-A3773F02200E}\\Microsoft VS Code\\Code.exe"), Some("C:\\Program Files\\Microsoft VS Code\\Code.exe"));
        assert!(win(None, Some("c:\\program files\\microsoft vs code\\code.exe")).belongs_to(&code));
        let calc = pin(Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), None);
        assert!(win(Some("microsoft.windowscalculator_8wekyb3d8bbwe!app"), Some("c:\\x\\calculatorapp.exe")).belongs_to(&calc));
        // A web app has its own id: it isn't the browser.
        let chrome = pin(Some("Chrome"), Some("C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe"));
        assert!(!win(Some("Chrome._crx_abc"), Some("c:\\program files\\google\\chrome\\application\\chrome.exe")).belongs_to(&chrome));
        assert!(win(None, Some("c:\\program files\\google\\chrome\\application\\chrome.exe")).belongs_to(&chrome));
    }

    #[test]
    fn app_ids_name_programs() {
        assert_eq!(id_to_path("C:\\Tools\\app.exe").as_deref(), Some("C:\\Tools\\app.exe"));
        assert_eq!(id_to_path("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), None);
        let p = id_to_path("{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\notepad.exe").unwrap();
        assert!(p.to_lowercase().ends_with("\\system32\\notepad.exe"), "{p}");
    }
}
