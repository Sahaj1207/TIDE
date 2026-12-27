//! The two keys Windows keeps for itself that a Mac uses otherwise: Alt+Tab
//! (one icon for each app) and Space in File Explorer (Quick Look).
//!
//! Windows gives no shortcut for either, so TIDE hears every key before the
//! app in front does, on a thread that does nothing else. It looks at which
//! key it is, decides at once, and forgets it: nothing is kept, counted or
//! written down. With both settings off it doesn't listen at all.
//!
//! What to do with a key is decided in `Keys::hear`, which touches nothing
//! of Windows', so every case has a test.

use crate::{elog, info};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::SeqCst};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Sent to TIDE's main window: a `Say` in wparam, and for `Look` the file
/// list's window in lparam.
pub const WM_KEYS: u32 = WM_APP + 20;

/// To the listening thread: press the unseen key; listen afresh.
const WM_MASK: u32 = WM_APP + 1;
const WM_AFRESH: u32 = WM_APP + 2;

/// A key no keyboard has and no app listens for.
const NOTHING_KEY: u16 = 0xE8;
/// Marks TIDE's own key presses.
const OURS: usize = 0x5449_4445;

/// Letters typed this soon before a Space, ms: it's part of a name being
/// typed to find a file.
const TYPING: u32 = 1000;
/// Space held longer than this, ms: a look that ends when it's let go.
const HELD: u32 = 600;

/// The key above Tab, wherever its sign is on this keyboard.
const ABOVE_TAB: u32 = 0x29;

/// What a key asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(usize)]
pub enum Say {
    /// Alt+Tab: the next app, or the one before.
    Next = 1,
    Back = 2,
    /// The same with the key held down: stops at the end.
    NextHeld = 3,
    BackHeld = 4,
    /// Alt let go: go there.
    Done = 5,
    Cancel = 6,
    Quit = 7,
    Hide = 8,
    /// The chosen app's windows.
    Windows = 9,
    /// Alt and the key above Tab: this app's next window.
    NextWindow = 10,
    BackWindow = 11,
    /// Space in a file list.
    Look = 20,
    LookClose = 21,
    /// Another of the chosen files.
    LookNext = 22,
    LookBack = 23,
    /// A key that may choose another file.
    Follow = 24,
}

impl Say {
    pub fn from(n: usize) -> Option<Say> {
        const ALL: [Say; 16] = [
            Say::Next, Say::Back, Say::NextHeld, Say::BackHeld, Say::Done, Say::Cancel, Say::Quit, Say::Hide, Say::Windows, Say::NextWindow, Say::BackWindow, Say::Look, Say::LookClose, Say::LookNext, Say::LookBack, Say::Follow,
        ];
        ALL.into_iter().find(|s| *s as usize == n)
    }
}

/// A key going down or up, and what's held with it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Key {
    pub vk: u16,
    pub scan: u32,
    pub down: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub win: bool,
    pub shift: bool,
    /// ms.
    pub time: u32,
}

/// What's in front, asked only when it matters.
pub trait Around {
    /// A list of files has the keyboard.
    fn files(&self) -> bool;
    /// A game has the whole screen.
    fn game(&self) -> bool;
    /// Alt and the key above Tab turn Japanese typing on and off.
    fn kana(&self) -> bool;
}

/// What the listener knows from one key to the next.
#[derive(Clone, Default)]
pub struct Keys {
    /// What's wanted: the app switcher, Quick Look.
    pub switch: bool,
    pub look: bool,
    /// The switcher is up, or about to be.
    pub switching: bool,
    /// Quick Look is open, over more than one chosen file.
    pub looking: bool,
    pub many: bool,
    /// Keys kept from the app in front: it mustn't see them go up either.
    kept: Vec<u16>,
    /// When a letter was last typed.
    typed: Option<u32>,
    /// When the Space that opened Quick Look went down.
    space: Option<u32>,
}

fn is_alt(vk: u16) -> bool {
    [VK_MENU, VK_LMENU, VK_RMENU].iter().any(|k| k.0 == vk)
}

fn is_modifier(vk: u16) -> bool {
    is_alt(vk) || [VK_SHIFT, VK_LSHIFT, VK_RSHIFT, VK_CONTROL, VK_LCONTROL, VK_RCONTROL, VK_LWIN, VK_RWIN, VK_CAPITAL, VK_NUMLOCK].iter().any(|k| k.0 == vk)
}

/// Louder, next song and such: never in the way.
fn is_media(vk: u16) -> bool {
    (VK_BROWSER_BACK.0..=VK_LAUNCH_APP2.0).contains(&vk)
}

/// A key that types something.
fn types(vk: u16) -> bool {
    (0x30..=0x5A).contains(&vk) || (VK_NUMPAD0.0..=VK_DIVIDE.0).contains(&vk) || (0xBA..=0xE2).contains(&vk)
}

/// Moves the choice in a file list.
fn moves(vk: u16) -> bool {
    [VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_HOME, VK_END, VK_PRIOR, VK_NEXT].iter().any(|k| k.0 == vk)
}

impl Keys {
    /// True: the app in front doesn't get this key.
    pub fn hear(&mut self, k: Key, around: &dyn Around) -> (bool, Option<Say>) {
        if !k.down {
            if self.switching && is_alt(k.vk) {
                self.switching = false;
                return (false, Some(Say::Done));
            }
            let kept = self.kept.iter().position(|v| *v == k.vk).map(|i| self.kept.swap_remove(i)).is_some();
            if kept && k.vk == VK_SPACE.0 {
                let held = self.space.take().is_some_and(|t| k.time.wrapping_sub(t) > HELD);
                return (true, (held && self.looking).then_some(Say::LookClose));
            }
            return (kept, None);
        }
        let again = self.kept.contains(&k.vk);
        if is_modifier(k.vk) || is_media(k.vk) {
            return (false, None);
        }
        if self.switching {
            if k.alt {
                return (self.keep(k.vk), self.choose(k, again));
            }
            // Alt went up where TIDE couldn't hear it (the lock screen).
            self.switching = false;
            return (false, Some(Say::Cancel));
        }
        if self.switch && k.alt && !k.ctrl && !k.win {
            if k.vk == VK_TAB.0 && !around.game() {
                self.switching = true;
                return (self.keep(k.vk), Some(if k.shift { Say::Back } else { Say::Next }));
            }
            if k.scan == ABOVE_TAB && k.vk != VK_ESCAPE.0 && !around.kana() && !around.game() {
                return (self.keep(k.vk), Some(if k.shift { Say::BackWindow } else { Say::NextWindow }));
            }
        }
        let plain = !k.alt && !k.ctrl && !k.win;
        if self.look && plain && !k.shift && k.vk == VK_SPACE.0 {
            if again {
                return (true, None);
            }
            let typing = !self.looking && self.typed.is_some_and(|t| k.time.wrapping_sub(t) < TYPING);
            if !typing && around.files() {
                self.space = (!self.looking).then_some(k.time);
                return (self.keep(k.vk), Some(if self.looking { Say::LookClose } else { Say::Look }));
            }
        }
        if self.looking && plain {
            if k.vk == VK_ESCAPE.0 && around.files() {
                return (self.keep(k.vk), Some(Say::LookClose));
            }
            if self.many && !k.shift && around.files() {
                let to = if k.vk == VK_RIGHT.0 { Some(Say::LookNext) } else if k.vk == VK_LEFT.0 { Some(Say::LookBack) } else { None };
                if to.is_some() {
                    return (self.keep(k.vk), to);
                }
            }
            if k.vk == VK_RETURN.0 || k.vk == VK_DELETE.0 || k.vk == VK_F2.0 {
                return (false, Some(Say::LookClose));
            }
            if moves(k.vk) || types(k.vk) {
                return (false, Some(Say::Follow));
            }
        }
        if plain && (types(k.vk) || k.vk == VK_SPACE.0) {
            self.typed = Some(k.time);
        }
        (false, None)
    }

    fn keep(&mut self, vk: u16) -> bool {
        if !self.kept.contains(&vk) {
            self.kept.push(vk);
        }
        true
    }

    /// A key with the switcher up.
    fn choose(&mut self, k: Key, again: bool) -> Option<Say> {
        let next = |on: bool| Some(match (on, again) {
            (true, false) => Say::Next,
            (true, true) => Say::NextHeld,
            (false, false) => Say::Back,
            (false, true) => Say::BackHeld,
        });
        if k.vk == VK_TAB.0 {
            return next(!k.shift);
        }
        if k.vk == VK_RIGHT.0 {
            return next(true);
        }
        if k.vk == VK_LEFT.0 || k.scan == ABOVE_TAB && k.vk != VK_ESCAPE.0 {
            return next(false);
        }
        if again {
            return None;
        }
        let last = match VIRTUAL_KEY(k.vk) {
            VK_ESCAPE => Say::Cancel,
            VK_RETURN | VK_SPACE => Say::Done,
            VK_UP | VK_DOWN => Say::Windows,
            VK_Q => return Some(Say::Quit),
            VK_H => return Some(Say::Hide),
            _ => return None,
        };
        self.switching = false;
        Some(last)
    }
}

/// The listening thread's id, and the window it tells. 0: not listening.
static THREAD: AtomicU32 = AtomicU32::new(0);
static MAIN: AtomicIsize = AtomicIsize::new(0);
static SWITCH: AtomicBool = AtomicBool::new(false);
static LOOK: AtomicBool = AtomicBool::new(false);
static SWITCHING: AtomicBool = AtomicBool::new(false);
static LOOKING: AtomicBool = AtomicBool::new(false);
static MANY: AtomicBool = AtomicBool::new(false);
/// When it last started to listen, ms.
static SINCE: AtomicU32 = AtomicU32::new(0);

/// Listen for what's wanted, telling `main`. Never on the stage, nor in a
/// test: there it's told what was pressed (`tide --press`).
pub fn listen(main: HWND, switch: bool, look: bool) {
    if crate::only_staged("listen for Alt+Tab and Space") {
        return;
    }
    MAIN.store(main.0, SeqCst);
    SWITCH.store(switch, SeqCst);
    LOOK.store(look, SeqCst);
    let thread = THREAD.load(SeqCst);
    if switch || look {
        if thread == 0 {
            std::thread::spawn(run);
        }
    } else if thread != 0 {
        unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

/// The switcher ended without Alt going up (a click).
pub fn switching(on: bool) {
    SWITCHING.store(on, SeqCst);
}

/// Quick Look opened or closed, over so many chosen files.
pub fn looking(files: usize) {
    LOOKING.store(files > 0, SeqCst);
    MANY.store(files > 1, SeqCst);
}

/// Windows stops asking a listener that was slow once too often, and says
/// nothing. Listening afresh now and then makes up for it.
pub fn check() {
    let thread = THREAD.load(SeqCst);
    if thread != 0 && now().wrapping_sub(SINCE.load(SeqCst)) > 120_000 {
        SINCE.store(now(), SeqCst);
        unsafe { PostThreadMessageW(thread, WM_AFRESH, WPARAM(0), LPARAM(0)) };
    }
}

fn now() -> u32 {
    unsafe { windows::Win32::System::SystemInformation::GetTickCount() }
}

thread_local! {
    static KEYS: RefCell<Keys> = RefCell::new(Keys::default());
}

/// The listening thread.
fn run() {
    unsafe {
        let me = GetCurrentThreadId();
        if THREAD.compare_exchange(0, me, SeqCst, SeqCst).is_err() {
            return;
        }
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        let start = || {
            SINCE.store(now(), SeqCst);
            GetModuleHandleW(PCWSTR::null()).and_then(|m| SetWindowsHookExW(WH_KEYBOARD_LL, Some(heard), m, 0))
        };
        let mut hook = start();
        match &hook {
            Ok(_) => info!("keys: listening for {}", wanted()),
            Err(e) => elog!("keys: can't listen: {}", e.message()),
        }
        let worked = hook.is_ok();
        if worked {
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                match msg.message {
                    WM_MASK => mask(),
                    WM_AFRESH => {
                        // The new one first: no key goes unheard.
                        let new = start();
                        if let (Ok(old), true) = (&hook, new.is_ok()) {
                            UnhookWindowsHookEx(*old);
                            hook = new;
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Ok(h) = hook {
            UnhookWindowsHookEx(h);
            info!("keys: not listening");
        }
        THREAD.store(0, SeqCst);
        // Wanted again while it was ending.
        if worked && still_wanted() {
            std::thread::spawn(run);
        }
    }
}

fn still_wanted() -> bool {
    (SWITCH.load(SeqCst) || LOOK.load(SeqCst)) && MAIN.load(SeqCst) != 0
}

fn wanted() -> &'static str {
    match (SWITCH.load(SeqCst), LOOK.load(SeqCst)) {
        (true, true) => "Alt+Tab and Space in File Explorer",
        (true, false) => "Alt+Tab",
        _ => "Space in File Explorer",
    }
}

/// The app in front has seen Alt go down, and Tab was kept from it: when Alt
/// goes up it would open its menu. A key that does nothing in between
/// prevents that.
fn mask() {
    let press = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(NOTHING_KEY), dwFlags: flags, dwExtraInfo: OURS, ..Default::default() } },
    };
    unsafe {
        SendInput(&[press(KEYBD_EVENT_FLAGS(0)), press(KEYEVENTF_KEYUP)], std::mem::size_of::<INPUT>() as i32);
    }
}

unsafe extern "system" fn heard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if k.dwExtraInfo != OURS && take(k) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// True: it's TIDE's.
fn take(k: &KBDLLHOOKSTRUCT) -> bool {
    let held = |v: VIRTUAL_KEY| unsafe { GetAsyncKeyState(v.0 as i32) } < 0;
    let key = Key {
        vk: k.vkCode as u16,
        scan: k.scanCode,
        down: k.flags.0 & LLKHF_UP.0 == 0,
        alt: k.flags.0 & LLKHF_ALTDOWN.0 != 0 || held(VK_MENU),
        ctrl: held(VK_CONTROL),
        win: held(VK_LWIN) || held(VK_RWIN),
        shift: held(VK_SHIFT),
        time: k.time,
    };
    KEYS.with(|cell| {
        let Ok(mut keys) = cell.try_borrow_mut() else { return false };
        keys.switch = SWITCH.load(SeqCst);
        keys.look = LOOK.load(SeqCst);
        keys.switching = SWITCHING.load(SeqCst);
        keys.looking = LOOKING.load(SeqCst);
        keys.many = MANY.load(SeqCst);
        let was = keys.switching;
        let (kept, say) = keys.hear(key, &Screen);
        if keys.switching != was {
            SWITCHING.store(keys.switching, SeqCst);
        }
        if let Some(say) = say {
            unsafe {
                if matches!(say, Say::NextWindow | Say::BackWindow) || !was && keys.switching {
                    PostThreadMessageW(GetCurrentThreadId(), WM_MASK, WPARAM(0), LPARAM(0));
                }
                let list = if say == Say::Look { file_list().map_or(0, |w| w.0) } else { 0 };
                PostMessageW(HWND(MAIN.load(SeqCst)), WM_KEYS, WPARAM(say as usize), LPARAM(list));
            }
        }
        kept
    })
}

/// What's really in front.
struct Screen;

impl Around for Screen {
    fn files(&self) -> bool {
        file_list().is_some()
    }

    fn game(&self) -> bool {
        unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
    }

    fn kana(&self) -> bool {
        const JAPANESE: isize = 0x11;
        unsafe { GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None)).0 & 0x3FF == JAPANESE }
    }
}

/// The window that lists files, if one in File Explorer or the desktop has
/// the keyboard: not a name being changed, the search or the address.
fn file_list() -> Option<HWND> {
    unsafe {
        let front = GetForegroundWindow();
        if !matches!(crate::tasks::class_name(front).as_str(), "CabinetWClass" | "ExploreWClass" | "Progman" | "WorkerW") {
            return None;
        }
        let mut g = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let thread = GetWindowThreadProcessId(front, None);
        if !GetGUIThreadInfo(thread, &mut g).as_bool() || g.flags.0 & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE | GUI_INMOVESIZE).0 != 0 {
            return None;
        }
        list_of(g.hwndFocus)
    }
}

/// `focus` is a list of files: the window it's in.
pub fn list_of(focus: HWND) -> Option<HWND> {
    if focus.0 == 0 || !matches!(crate::tasks::class_name(focus).as_str(), "DirectUIHWND" | "SysListView32") {
        return None;
    }
    let view = unsafe { GetParent(focus) };
    (crate::tasks::class_name(view) == "SHELLDLL_DefView").then_some(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Pretend {
        files: bool,
        game: bool,
        kana: bool,
    }

    impl Around for Pretend {
        fn files(&self) -> bool {
            self.files
        }
        fn game(&self) -> bool {
            self.game
        }
        fn kana(&self) -> bool {
            self.kana
        }
    }

    const FILES: Pretend = Pretend { files: true, game: false, kana: false };
    const APP: Pretend = Pretend { files: false, game: false, kana: false };

    fn on() -> Keys {
        Keys { switch: true, look: true, ..Default::default() }
    }

    fn down(vk: VIRTUAL_KEY) -> Key {
        Key { vk: vk.0, down: true, ..Default::default() }
    }

    fn up(vk: VIRTUAL_KEY) -> Key {
        Key { vk: vk.0, ..Default::default() }
    }

    fn alt(vk: VIRTUAL_KEY) -> Key {
        Key { alt: true, ..down(vk) }
    }

    #[test]
    fn alt_tab_goes_to_the_next_app() {
        let mut k = on();
        assert_eq!(k.hear(down(VK_LMENU), &APP), (false, None));
        assert_eq!(k.hear(alt(VK_TAB), &APP), (true, Some(Say::Next)));
        // The app in front sees neither Tab go up, nor another.
        assert_eq!(k.hear(Key { alt: true, ..up(VK_TAB) }, &APP), (true, None));
        assert_eq!(k.hear(alt(VK_TAB), &APP), (true, Some(Say::Next)));
        assert_eq!(k.hear(alt(VK_TAB), &APP), (true, Some(Say::NextHeld)));
        assert_eq!(k.hear(Key { alt: true, ..up(VK_TAB) }, &APP), (true, None));
        assert_eq!(k.hear(Key { shift: true, ..alt(VK_TAB) }, &APP), (true, Some(Say::Back)));
        // It does see Alt go up.
        assert_eq!(k.hear(up(VK_LMENU), &APP), (false, Some(Say::Done)));
        assert!(!k.switching);
        assert_eq!(k.hear(up(VK_TAB), &APP), (true, None));
        assert_eq!(k.hear(down(VK_TAB), &APP), (false, None));
        assert_eq!(k.hear(up(VK_TAB), &APP), (false, None));
    }

    #[test]
    fn other_keys_with_tab_stay_windows() {
        let mut k = on();
        for key in [Key { ctrl: true, ..alt(VK_TAB) }, Key { win: true, ..alt(VK_TAB) }, Key { win: true, ..down(VK_TAB) }, down(VK_TAB), alt(VK_F4), alt(VK_ESCAPE), alt(VK_SPACE)] {
            assert_eq!(k.hear(key, &APP), (false, None), "{key:?}");
        }
        // Not in a game, and not when it's off.
        assert_eq!(k.hear(alt(VK_TAB), &Pretend { game: true, ..Default::default() }), (false, None));
        k.switch = false;
        assert_eq!(k.hear(alt(VK_TAB), &APP), (false, None));
        assert_eq!(k.hear(Key { scan: ABOVE_TAB, ..alt(VK_OEM_3) }, &APP), (false, None));
    }

    #[test]
    fn keys_with_the_switcher_up() {
        let open = || {
            let mut k = on();
            k.hear(alt(VK_TAB), &APP);
            k.hear(up(VK_TAB), &APP);
            k
        };
        for (vk, say, stays) in [
            (VK_RIGHT, Some(Say::Next), true),
            (VK_LEFT, Some(Say::Back), true),
            (VK_Q, Some(Say::Quit), true),
            (VK_H, Some(Say::Hide), true),
            (VK_A, None, true),
            (VK_F4, None, true),
            (VK_ESCAPE, Some(Say::Cancel), false),
            (VK_RETURN, Some(Say::Done), false),
            (VK_DOWN, Some(Say::Windows), false),
            (VK_UP, Some(Say::Windows), false),
        ] {
            let mut k = open();
            assert_eq!(k.hear(alt(vk), &APP), (true, say), "{vk:?}");
            assert_eq!(k.switching, stays, "{vk:?}");
            // Held down, it's asked for once only.
            if !matches!(vk, VK_RIGHT | VK_LEFT) && stays {
                assert_eq!(k.hear(alt(vk), &APP), (true, None), "{vk:?}");
            }
            assert_eq!(k.hear(up(vk), &APP), (true, None), "{vk:?}");
        }
        let mut k = open();
        assert_eq!(k.hear(Key { scan: ABOVE_TAB, ..alt(VK_OEM_3) }, &APP), (true, Some(Say::Back)));
        assert_eq!(k.hear(alt(VK_VOLUME_UP), &APP), (false, None));
        assert_eq!(k.hear(alt(VK_LSHIFT), &APP), (false, None));
        assert!(k.switching);
        // Alt went up unheard: the next key is the app's again.
        assert_eq!(k.hear(down(VK_A), &APP), (false, Some(Say::Cancel)));
        assert!(!k.switching);
        assert_eq!(k.hear(down(VK_B), &APP), (false, None));
    }

    #[test]
    fn alt_and_the_key_above_tab_go_through_windows() {
        let mut k = on();
        let key = Key { scan: ABOVE_TAB, ..alt(VK_OEM_3) };
        assert_eq!(k.hear(key, &APP), (true, Some(Say::NextWindow)));
        assert_eq!(k.hear(Key { scan: ABOVE_TAB, ..up(VK_OEM_3) }, &APP), (true, None));
        assert_eq!(k.hear(Key { shift: true, ..key }, &APP), (true, Some(Say::BackWindow)));
        assert!(!k.switching);
        k = on();
        assert_eq!(k.hear(key, &Pretend { kana: true, ..Default::default() }), (false, None));
        assert_eq!(k.hear(Key { alt: false, ..key }, &APP), (false, None));
    }

    #[test]
    fn space_looks_at_a_file() {
        let mut k = on();
        assert_eq!(k.hear(down(VK_SPACE), &APP), (false, None));
        k = on();
        assert_eq!(k.hear(down(VK_SPACE), &FILES), (true, Some(Say::Look)));
        assert_eq!(k.hear(down(VK_SPACE), &FILES), (true, None));
        k.looking = true;
        assert_eq!(k.hear(Key { time: 90, ..up(VK_SPACE) }, &FILES), (true, None));
        assert_eq!(k.hear(down(VK_SPACE), &FILES), (true, Some(Say::LookClose)));
        k.looking = false;
        // Held for long, it's a look that ends when it's let go.
        assert_eq!(k.hear(Key { time: 5000, ..up(VK_SPACE) }, &FILES), (true, None));
        assert_eq!(k.hear(Key { time: 9000, ..down(VK_SPACE) }, &FILES), (true, Some(Say::Look)));
        k.looking = true;
        assert_eq!(k.hear(Key { time: 9900, ..up(VK_SPACE) }, &FILES), (true, Some(Say::LookClose)));
        for key in [Key { ctrl: true, ..down(VK_SPACE) }, Key { shift: true, ..down(VK_SPACE) }, Key { win: true, ..down(VK_SPACE) }, alt(VK_SPACE)] {
            assert_eq!(on().hear(key, &FILES), (false, None), "{key:?}");
        }
        k = Keys { look: false, ..on() };
        assert_eq!(k.hear(down(VK_SPACE), &FILES), (false, None));
    }

    #[test]
    fn a_space_in_a_name_is_typed() {
        let mut k = on();
        let at = |time, vk| Key { time, ..down(vk) };
        assert_eq!(k.hear(at(1000, VK_M), &FILES), (false, None));
        assert_eq!(k.hear(at(1400, VK_SPACE), &FILES), (false, None));
        assert_eq!(k.hear(at(1500, VK_SPACE), &FILES), (false, None));
        assert_eq!(k.hear(at(1900, VK_T), &FILES), (false, None));
        assert_eq!(k.hear(at(3100, VK_SPACE), &FILES), (true, Some(Say::Look)));
        // Copying isn't typing.
        k = on();
        k.hear(Key { ctrl: true, ..at(100, VK_C) }, &FILES);
        assert_eq!(k.hear(at(300, VK_SPACE), &FILES), (true, Some(Say::Look)));
    }

    #[test]
    fn keys_with_quick_look_open() {
        let open = |many| Keys { looking: true, many, ..on() };
        assert_eq!(open(false).hear(down(VK_ESCAPE), &FILES), (true, Some(Say::LookClose)));
        assert_eq!(open(false).hear(down(VK_ESCAPE), &APP), (false, None));
        // File Explorer moves its choice, and Quick Look follows.
        assert_eq!(open(false).hear(down(VK_DOWN), &FILES), (false, Some(Say::Follow)));
        assert_eq!(open(false).hear(down(VK_RIGHT), &FILES), (false, Some(Say::Follow)));
        assert_eq!(open(true).hear(down(VK_RIGHT), &FILES), (true, Some(Say::LookNext)));
        assert_eq!(open(true).hear(down(VK_LEFT), &FILES), (true, Some(Say::LookBack)));
        assert_eq!(open(true).hear(down(VK_DOWN), &FILES), (false, Some(Say::Follow)));
        assert_eq!(open(false).hear(down(VK_RETURN), &FILES), (false, Some(Say::LookClose)));
        assert_eq!(open(false).hear(down(VK_A), &FILES), (false, Some(Say::Follow)));
        assert_eq!(on().hear(down(VK_DOWN), &FILES), (false, None));
    }

    /// On a desktop of its own that's never shown: nobody types there.
    #[test]
    fn the_listener_starts_and_stops() {
        use windows::Win32::System::StationsAndDesktops::{CloseDesktop, CreateDesktopW, SetThreadDesktop, DESKTOP_CONTROL_FLAGS};
        const ALL: u32 = 0x1000_0000;
        let there = std::thread::spawn(|| unsafe {
            let name = windows::core::HSTRING::from("TIDE keys test");
            let desk = CreateDesktopW(&name, PCWSTR::null(), None, DESKTOP_CONTROL_FLAGS(0), ALL, None).unwrap();
            // Without it, nothing may listen here.
            assert!(SetThreadDesktop(desk).as_bool());
            run();
            CloseDesktop(desk);
        });
        let wait = |f: &dyn Fn() -> bool| (0..200).any(|_| f() || { std::thread::sleep(std::time::Duration::from_millis(10)); false });
        assert!(wait(&|| THREAD.load(SeqCst) != 0), "it listens");
        std::thread::sleep(std::time::Duration::from_millis(100));
        let thread = THREAD.load(SeqCst);
        let before = SINCE.load(SeqCst);
        unsafe { PostThreadMessageW(thread, WM_AFRESH, WPARAM(0), LPARAM(0)) };
        assert!(wait(&|| SINCE.load(SeqCst) != before), "it listens afresh");
        unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
        there.join().unwrap();
        assert_eq!(THREAD.load(SeqCst), 0, "it has stopped");
    }

    /// Keys as Windows tells of them; what's said of them comes to this
    /// thread, as there's no main window.
    #[test]
    fn keys_are_told_to_the_main_window() {
        if Screen.game() {
            return;
        }
        SWITCH.store(true, SeqCst);
        let mut msg = MSG::default();
        unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) };
        let key = |vk: VIRTUAL_KEY, flags| KBDLLHOOKSTRUCT { vkCode: vk.0 as u32, scanCode: 0, flags, time: 5, dwExtraInfo: 0 };
        let said = || {
            let mut out = Vec::new();
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                match msg.message {
                    WM_KEYS => out.push(Say::from(msg.wParam.0)),
                    WM_MASK => out.push(None),
                    _ => {}
                }
            }
            out
        };
        assert!(take(&key(VK_TAB, LLKHF_ALTDOWN)));
        assert_eq!(said(), [None, Some(Say::Next)]);
        assert!(SWITCHING.load(SeqCst));
        assert!(take(&key(VK_TAB, LLKHF_ALTDOWN | LLKHF_UP)));
        assert!(take(&key(VK_Q, LLKHF_ALTDOWN)));
        assert_eq!(said(), [Some(Say::Quit)]);
        assert!(!take(&key(VK_LMENU, LLKHF_UP)), "the app in front hears Alt go up");
        assert_eq!(said(), [Some(Say::Done)]);
        assert!(!SWITCHING.load(SeqCst));
        assert!(!take(&key(VK_A, KBDLLHOOKSTRUCT_FLAGS(0))));
        assert_eq!(said(), []);
        SWITCH.store(false, SeqCst);
    }

    #[test]
    fn says_come_back_whole() {
        for n in 0..40 {
            assert!(Say::from(n).map_or(true, |s| s as usize == n));
        }
        assert_eq!((1..40).filter_map(Say::from).count(), 16);
        assert_eq!(Say::from(Say::Follow as usize), Some(Say::Follow));
    }
}
