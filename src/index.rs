//! What TIDE can find: every app in Start (desktop and Store apps alike,
//! from Windows' own Apps folder), the Settings pages, plus what was used
//! and with which search, so results learn the way Spotlight's do.
//!
//! The Apps folder (about 100-300 ms) and the icons are read by a helper
//! (`helper`), which is there only while there's something to read.

use crate::helper;
use crate::rank::{fold, Name};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::{ComInterface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, SIZE};
use windows::Win32::Graphics::Gdi::{DeleteObject, GetObjectW, DIBSECTION, HGDIOBJ};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    App,
    Setting,
}

/// Something that can be opened.
#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    pub kind: Kind,
    /// An app's id in the Apps folder, or a Settings page's ms-settings: link.
    pub target: String,
    /// The name, then other words it answers to (the program's file name,
    /// the package name, synonyms).
    pub names: Vec<Name>,
    /// A desktop app's program, when its Start shortcut says.
    pub program: Option<String>,
}

impl Item {
    /// The key it's remembered by.
    pub fn key(&self) -> String {
        match self.kind {
            Kind::App => format!("app:{}", self.target),
            Kind::Setting => format!("set:{}", self.target),
        }
    }

    pub fn icon(&self) -> Icon {
        match self.kind {
            Kind::App => Icon::App(self.target.clone()),
            Kind::Setting => Icon::App(SETTINGS_APP.to_string()),
        }
    }
}

/// Where an icon comes from.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    /// An app in the Apps folder.
    App(String),
    /// A file (the default browser's program).
    File(String),
    /// A shell item by its parsing name, by its icon only (the Recycle Bin).
    Item(String),
    /// TIDE Settings': drawn, not loaded (`kit::settings_icon`).
    Own,
    /// One of TIDE's own pictures: drawn too (`signs::icon`).
    Sign(crate::signs::Sign),
    /// A copied picture (`clips::picture`).
    Clip(u64),
}

pub const SETTINGS_APP: &str = "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";
pub const CALCULATOR_APP: &str = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";

/// An icon, ready to draw: premultiplied BGRA, `size` x `size`.
pub struct Pixels {
    pub icon: Icon,
    pub size: u32,
    pub bgra: Vec<u8>,
}

/// Asks for the list and for icons. Results arrive as window messages:
/// `index_msg` with a `Box<Vec<Item>>` in lparam, `icon_msg` with a
/// `Box<Pixels>`.
pub struct Worker {
    hwnd: HWND,
    index_msg: u32,
    icon_msg: u32,
}

impl Worker {
    pub fn start(hwnd: HWND, index_msg: u32, icon_msg: u32) -> Worker {
        let w = Worker { hwnd, index_msg, icon_msg };
        w.reindex();
        w
    }

    /// A worker that only loads icons (the Dock's).
    pub fn icons_only(hwnd: HWND, icon_msg: u32) -> Worker {
        Worker { hwnd, index_msg: 0, icon_msg }
    }

    pub fn reindex(&self) {
        helper::ask(helper::What::Apps, self.hwnd, self.index_msg);
    }

    pub fn icon(&self, icon: Icon, size: u32) {
        let (look, own) = (crate::style::of(&icon), crate::style::own_picture(&icon));
        helper::ask(helper::What::Icon(icon, size, look, own), self.hwnd, self.icon_msg);
    }
}

/// An app as the Apps folder says it.
#[derive(Clone, Debug, PartialEq)]
pub struct Raw {
    pub name: String,
    pub target: String,
    /// The program its Start shortcut runs, or nothing.
    pub program: String,
}

/// Everything that can be found: the apps, with all the words they answer
/// to, and the Settings pages.
pub fn items(apps: Vec<Raw>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::with_capacity(apps.len() + 60);
    for a in apps {
        let mut names = vec![Name::new(&a.name)];
        names.extend(aliases(&a.target).iter().map(|n| Name::new(n)));
        // A Start shortcut's program ("Code" for Visual Studio Code, whose
        // id doesn't say so).
        if !a.program.is_empty() {
            names.extend(aliases(&a.program).iter().map(|n| Name::new(n)));
        }
        out.push(Item { name: a.name, kind: Kind::App, target: a.target, names, program: (!a.program.is_empty()).then_some(a.program) });
    }
    out.extend(settings());
    out
}

pub fn take_string(p: PWSTR) -> String {
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Things in the Apps folder that aren't apps.
fn is_noise(name: &str, target: &str) -> bool {
    let n = name.to_lowercase();
    let t = target.to_lowercase();
    const NOT_APPS: [&str; 12] = [".url", ".txt", ".chm", ".pdf", ".htm", ".html", ".rtf", ".md", ".ini", ".log", ".hlp", ".xml"];
    n.starts_with("uninstall") || n.contains(" uninstall") || n.ends_with(" readme") || n == "readme" || NOT_APPS.iter().any(|e| t.ends_with(e)) || t.starts_with("http")
}

/// Other words an app answers to: its program's name ("Code" for Visual
/// Studio Code, "taskmgr" for Task Manager) or its package's.
fn aliases(target: &str) -> Vec<String> {
    let mut out = Vec::new();
    let last = target.rsplit(['\\', '/']).next().unwrap_or(target);
    if let Some(stem) = last.strip_suffix(".exe").or_else(|| last.strip_suffix(".EXE")) {
        out.push(stem.to_string());
    } else if let Some((package, _)) = target.split_once('!') {
        // "Microsoft.WindowsCalculator_8wekyb3d8bbwe" -> "WindowsCalculator"
        let base = package.split('_').next().unwrap_or(package);
        if let Some(name) = base.rsplit('.').next() {
            out.push(name.to_string());
        }
    }
    let t = target.to_lowercase();
    for (needle, words) in [
        ("cmd.exe", "cmd command line"),
        ("powershell", "terminal shell"),
        ("windowsterminal", "terminal console cmd"),
        ("control.exe", "control panel"),
        ("regedit", "registry"),
        ("snippingtool", "screenshot snip"),
        ("screensketch", "screenshot snip"),
        ("msedge", "browser web"),
        ("chrome.exe", "browser web"),
        ("firefox.exe", "browser web"),
        ("windows.immersivecontrolpanel", "preferences system settings"),
        ("windowsstore", "store apps"),
        ("explorer", "finder files"),
    ] {
        if t.contains(needle) {
            out.extend(words.split(' ').map(String::from));
        }
    }
    out
}

/// The program a Start shortcut runs, if the item is one.
fn link_target(item: &IShellItem) -> Option<String> {
    use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
    // System.Link.TargetParsingPath
    const KEY: PROPERTYKEY = PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), pid: 2 };
    unsafe {
        let item2: IShellItem2 = item.cast().ok()?;
        let p = item2.GetString(&KEY).ok()?;
        let s = take_string(p);
        (!s.is_empty()).then_some(s)
    }
}

/// Everything in Start, from Windows' Apps folder.
pub fn apps() -> Vec<Raw> {
    let mut items: Vec<Raw> = Vec::new();
    unsafe {
        let Ok(folder) = SHGetKnownFolderItem::<_, IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else { return items };
        let Ok(list) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return items };
        let mut seen = std::collections::HashSet::new();
        loop {
            let mut batch: [Option<IShellItem>; 32] = Default::default();
            let mut got = 0u32;
            if list.Next(&mut batch, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            for item in batch.iter().take(got as usize).flatten() {
                let (Ok(name), Ok(target)) = (item.GetDisplayName(SIGDN_NORMALDISPLAY), item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING)) else { continue };
                let (name, target) = (take_string(name), take_string(target));
                if name.is_empty() || is_noise(&name, &target) || !seen.insert(name.to_lowercase()) {
                    continue;
                }
items.push(Raw { program: link_target(item).unwrap_or_default(), name, target });
            }
        }
    }
    items
}

/// Settings pages: their name in Settings, and words people search with.
fn settings() -> Vec<Item> {
    const PAGES: &[(&str, &str, &str)] = &[
        ("Display", "display", "screen resolution brightness scale monitor"),
        ("Night light", "nightlight", "blue light warm"),
        ("Sound", "sound", "audio volume speakers microphone output input"),
        ("Notifications", "notifications", "alerts do not disturb"),
        ("Focus", "quiethours", "do not disturb concentration"),
        ("Power & battery", "powersleep", "battery sleep energy saver power mode"),
        ("Storage", "storagesense", "disk space cleanup drive"),
        ("Multitasking", "multitasking", "snap windows alt tab"),
        ("Clipboard", "clipboard", "copy paste history"),
        ("About", "about", "pc name specs version system info"),
        ("Bluetooth & devices", "bluetooth", "bluetooth pair headphones devices"),
        ("Printers & scanners", "printers", "printer scanner"),
        ("Mouse", "mousetouchpad", "pointer cursor scroll"),
        ("Touchpad", "devices-touchpad", "trackpad gestures"),
        ("Typing", "typing", "keyboard autocorrect spelling"),
        ("Wi-Fi", "network-wifi", "wifi wireless internet network"),
        ("Network & internet", "network", "internet ethernet connection"),
        ("VPN", "network-vpn", "vpn"),
        ("Airplane mode", "network-airplanemode", "flight mode"),
        ("Mobile hotspot", "network-mobilehotspot", "hotspot tethering share internet"),
        ("Background", "personalization-background", "wallpaper desktop picture"),
        ("Colors", "colors", "accent color dark mode light mode theme"),
        ("Themes", "themes", "theme"),
        ("Lock screen", "lockscreen", "lock screen"),
        ("Start", "personalization-start", "start menu"),
        ("Taskbar", "taskbar", "taskbar dock"),
        ("Fonts", "fonts", "font typeface"),
        ("Installed apps", "appsfeatures", "uninstall remove programs apps"),
        ("Default apps", "defaultapps", "default browser open with"),
        ("Startup apps", "startupapps", "login items startup"),
        ("Optional features", "optionalfeatures", "features"),
        ("Accounts", "accounts", "account user profile"),
        ("Sign-in options", "signinoptions", "password pin windows hello fingerprint face"),
        ("Date & time", "dateandtime", "clock time zone"),
        ("Language & region", "regionlanguage", "language region keyboard layout"),
        ("Gaming", "gaming-gamebar", "game bar xbox"),
        ("Accessibility", "easeofaccess", "accessibility vision hearing"),
        ("Text size", "easeofaccess-display", "bigger text font size"),
        ("Contrast themes", "easeofaccess-highcontrast", "high contrast"),
        ("Narrator", "easeofaccess-narrator", "screen reader voiceover"),
        ("Magnifier", "easeofaccess-magnifier", "zoom"),
        ("Privacy & security", "privacy", "privacy security permissions"),
        ("Location", "privacy-location", "location gps"),
        ("Camera", "privacy-webcam", "camera webcam permissions"),
        ("Microphone", "privacy-microphone", "microphone permissions"),
        ("Windows Security", "windowsdefender", "antivirus defender firewall virus"),
        ("Windows Update", "windowsupdate", "update upgrade software update"),
        ("Recovery", "recovery", "reset restore"),
        ("Activation", "activation", "product key license"),
        ("Developers", "developers", "developer mode"),
    ];
    PAGES
        .iter()
        .map(|(name, page, words)| {
            let mut names = vec![Name::new(name)];
            names.extend(words.split(' ').map(Name::new));
            Item { name: name.to_string(), kind: Kind::Setting, target: format!("ms-settings:{page}"), names, program: None }
        })
        .collect()
}

/// An icon as it's to look (style.rs), from the picture the user chose for
/// it if there is one (and it can be read).
pub fn load_styled(icon: &Icon, size: u32, look: crate::style::Style, own: Option<&str>) -> Option<Vec<u8>> {
    let from = |size| own.and_then(|p| picture(p, size)).or_else(|| load_icon(icon, size));
    if look.plain() {
        return from(size);
    }
    // What it's made of is worked out from a good size, so that an icon
    // looks the same small and big.
    let n = size.max(128);
    Some(crate::style::apply(&from(n)?, n, size, look))
}

/// A picture file (a png, an ico...) as an icon: all of it, in the middle of
/// a square.
pub fn picture(path: &str, size: u32) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    let read = || -> windows::core::Result<Vec<u8>> {
        unsafe {
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let file = wic.CreateDecoderFromFilename(&HSTRING::from(path), None, windows::Win32::Foundation::GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            // An ico has one of each size: the smallest that's big enough.
            let mut best: Option<(IWICBitmapFrameDecode, u32, u32)> = None;
            for i in 0..file.GetFrameCount()?.min(24) {
                let f = file.GetFrame(i)?;
                let (mut w, mut h) = (0u32, 0u32);
                f.GetSize(&mut w, &mut h)?;
                let better = match &best {
                    None => true,
                    Some((_, bw, _)) => (w > *bw && *bw < size) || (w < *bw && w >= size),
                };
                if better && w > 0 && h > 0 {
                    best = Some((f, w, h));
                }
            }
            let Some((frame, w, h)) = best else { return Err(windows::Win32::Foundation::E_FAIL.into()) };
            // Its alpha counts before it's made smaller, or edges go dark.
            let rgb = wic.CreateFormatConverter()?;
            rgb.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let k = size as f32 / w.max(h) as f32;
            let (sw, sh) = (((w as f32 * k).round() as u32).clamp(1, size), ((h as f32 * k).round() as u32).clamp(1, size));
            let small = wic.CreateBitmapScaler()?;
            small.Initialize(&rgb, sw, sh, WICBitmapInterpolationModeFant)?;
            let mut px = vec![0u8; (sw * sh * 4) as usize];
            small.CopyPixels(std::ptr::null(), sw * 4, &mut px)?;
            let mut out = vec![0u8; (size * size * 4) as usize];
            let (ox, oy) = ((size - sw) / 2, (size - sh) / 2);
            for (y, row) in px.chunks_exact((sw * 4) as usize).enumerate() {
                let at = (((y as u32 + oy) * size + ox) * 4) as usize;
                out[at..at + row.len()].copy_from_slice(row);
            }
            Ok(out)
        }
    };
    read().map_err(|e| crate::info!("icon: couldn't read the chosen picture ({:#x})", e.code().0)).ok()
}

/// An icon's pixels, `size` px square, premultiplied BGRA.
pub fn load_icon(icon: &Icon, size: u32) -> Option<Vec<u8>> {
    unsafe {
        let path = match icon {
            Icon::App(id) => format!("shell:AppsFolder\\{id}"),
            Icon::File(p) | Icon::Item(p) => p.clone(),
            Icon::Clip(id) => return crate::clips::picture(*id, size),
            Icon::Own | Icon::Sign(_) => return None,
        };
        let item: IShellItem = match SHCreateItemFromParsingName(&HSTRING::from(path.as_str()), None) {
            Ok(i) => i,
            Err(e) => {
                crate::info!("icon: no item ({:#x})", e.code().0);
                return None;
            }
        };
        let factory: IShellItemImageFactory = item.cast().ok()?;
        // Apps by their icon; files by a thumbnail where there is one
        // (pictures, PDFs), as Spotlight shows them, else their type's icon.
        let tries: &[SIIGBF] = match icon {
            Icon::File(_) => &[SIIGBF(0), SIIGBF_ICONONLY],
            _ => &[SIIGBF_ICONONLY],
        };
        tries.iter().find_map(|&flags| image(&factory, size, flags))
    }
}

/// One image from the shell, as `size` px square premultiplied BGRA.
unsafe fn image(factory: &IShellItemImageFactory, size: u32, flags: SIIGBF) -> Option<Vec<u8>> {
    let bitmap = match factory.GetImage(SIZE { cx: size as i32, cy: size as i32 }, flags) {
        Ok(b) => b,
        Err(e) => {
            crate::info!("icon: no image with flags {} ({:#x})", flags.0, e.code().0);
            return None;
        }
    };
    let mut ds = DIBSECTION::default();
    let got = GetObjectW(bitmap, std::mem::size_of::<DIBSECTION>() as i32, Some(&mut ds as *mut _ as *mut _));
    let result = (|| {
        if got == 0 || ds.dsBm.bmBits.is_null() || ds.dsBm.bmBitsPixel != 32 {
            return None;
        }
        let (w, h, stride) = (ds.dsBm.bmWidth as usize, ds.dsBm.bmHeight as usize, ds.dsBm.bmWidthBytes as usize);
        let bits = std::slice::from_raw_parts(ds.dsBm.bmBits as *const u8, stride * h);
        let bottom_up = ds.dsBmih.biHeight > 0;
        let n = size as usize;
        let mut out = vec![0u8; n * n * 4];
        let mut opaque = vec![false; n * n];
        // A thumbnail can be narrower or shorter than asked: centre it.
        let (ox, oy) = (n.saturating_sub(w) / 2, n.saturating_sub(h) / 2);
        for y in 0..h.min(n) {
            let src = if bottom_up { h - 1 - y } else { y };
            let row = &bits[src * stride..src * stride + w.min(n) * 4];
            let at = (y + oy) * n * 4 + ox * 4;
            out[at..at + row.len()].copy_from_slice(row);
            for x in 0..w.min(n) {
                opaque[(y + oy) * n + ox + x] = true;
            }
        }
        if out.chunks_exact(4).all(|p| p[3] == 0) {
            // A picture with no alpha at all (thumbnails often): solid.
            for (p, o) in out.chunks_exact_mut(4).zip(&opaque) {
                p[3] = if *o { 255 } else { 0 };
            }
        } else if out.chunks_exact(4).any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]) {
            // Windows hands back either straight or premultiplied alpha;
            // a colour brighter than its alpha means straight.
            for p in out.chunks_exact_mut(4) {
                let a = p[3] as u32;
                for c in &mut p[..3] {
                    *c = ((*c as u32 * a + 127) / 255) as u8;
                }
            }
        }
        Some(out)
    })();
    let _ = DeleteObject(HGDIOBJ(bitmap.0));
    result
}

/// The default web browser's program, for the "Search the web" icon.
pub fn browser() -> Option<String> {
    unsafe {
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_EXECUTABLE, &HSTRING::from("https"), PCWSTR::null(), PWSTR(buf.as_mut_ptr()), &mut len).ok().ok()?;
        let s = String::from_utf16_lossy(&buf[..(len as usize).saturating_sub(1)]);
        (!s.is_empty()).then_some(s)
    }
}

/// What was opened, how often, when, and after typing what.
#[derive(Default)]
pub struct Usage {
    /// key -> (times opened, last opened, unix seconds)
    opened: HashMap<String, (u32, u64)>,
    /// (what was typed, key) -> times
    queries: HashMap<(String, String), u32>,
    /// key -> the user's own quick key for it
    quick: HashMap<String, String>,
    dirty: bool,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn usage_path() -> std::path::PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("TIDE").join("usage.tsv")
}

impl Usage {
    pub fn load() -> Usage {
        let mut u = Usage::default();
        let Ok(text) = std::fs::read_to_string(usage_path()) else { return u };
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["o", key, count, last] => {
                    u.opened.insert(key.to_string(), (count.parse().unwrap_or(1), last.parse().unwrap_or(0)));
                }
                ["q", query, key, count] => {
                    u.queries.insert((query.to_string(), key.to_string()), count.parse().unwrap_or(1));
                }
                ["k", key, quick] => {
                    u.quick.insert(key.to_string(), quick.to_string());
                }
                _ => {}
            }
        }
        u
    }

    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        let mut out = String::new();
        for (k, (c, t)) in &self.opened {
            out.push_str(&format!("o\t{k}\t{c}\t{t}\n"));
        }
        for ((q, k), c) in &self.queries {
            out.push_str(&format!("q\t{q}\t{k}\t{c}\n"));
        }
        for (k, quick) in &self.quick {
            out.push_str(&format!("k\t{k}\t{quick}\n"));
        }
        let path = usage_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if std::fs::write(&path, out).is_ok() {
            self.dirty = false;
        }
    }

    /// `key` was opened after typing `query`.
    pub fn record(&mut self, key: &str, query: &str) {
        let e = self.opened.entry(key.to_string()).or_insert((0, 0));
        e.0 += 1;
        e.1 = now();
        let q: String = fold(query.trim()).into_iter().collect();
        if !q.is_empty() && !q.contains('\t') {
            *self.queries.entry((q, key.to_string())).or_insert(0) += 1;
        }
        self.dirty = true;
    }

    /// `key` comes first when just `quick` is typed; empty: no longer. One
    /// quick key means one thing.
    pub fn set_quick(&mut self, key: &str, quick: &str) {
        let quick: String = fold(quick.trim()).into_iter().filter(|c| !c.is_control()).collect();
        self.quick.retain(|k, q| k != key && *q != quick);
        if !quick.is_empty() {
            self.quick.insert(key.to_string(), quick);
        }
        self.dirty = true;
    }

    /// The user's quick key for `key`.
    pub fn quick(&self, key: &str) -> Option<&str> {
        self.quick.get(key).map(|q| q.as_str())
    }

    /// What `typed` is the quick key of.
    pub fn has_quick(&self, typed: &str) -> Option<String> {
        if self.quick.is_empty() {
            return None;
        }
        let q: String = fold(typed.trim()).into_iter().collect();
        self.quick.iter().find(|(_, quick)| **quick == q).map(|(k, _)| k.clone())
    }

    /// When `key` was last opened (unix seconds) and how often.
    pub fn opened(&self, key: &str) -> Option<(u32, u64)> {
        self.opened.get(key).copied()
    }

    /// Extra score from use: often and lately opened things rise within
    /// their band; what was picked after typing this before rises above it.
    pub fn boost(&self, key: &str, query: &[char]) -> u32 {
        let mut b = 0.0f32;
        if let Some(&(count, last)) = self.opened.get(key) {
            let days = now().saturating_sub(last) as f32 / 86400.0;
            let recency = 1.0 / (1.0 + days / 14.0);
            b += (30.0 * (1.0 + count as f32).ln() * (0.4 + 0.6 * recency)).min(90.0);
        }
        let q: String = query.iter().collect();
        let learned: u32 = self.queries.iter().filter(|((typed, k), _)| k == key && typed.starts_with(&q)).map(|(_, c)| *c).sum();
        if learned > 0 {
            b += 250.0 + (20.0 * (learned as f32).ln()).min(60.0);
        }
        b as u32
    }
}
