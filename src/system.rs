//! The PC's own switches and levels, for Control Center and for Search:
//! sound, brightness, Wi-Fi, Bluetooth, what's playing, light or dark.
//!
//! Windows can take a tenth of a second to answer about some of these, so
//! one worker thread does it all and posts a message when there's news.
//! On the test stage nothing real is asked or changed: the values are made
//! up, and "changing" one changes the made-up value.

use crate::elog;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use windows::core::{ComInterface, Interface, Result, BSTR, GUID, HRESULT, HSTRING, PCWSTR, PWSTR};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Foundation::{EventRegistrationToken, TypedEventHandler};
use windows::Media::Control::{GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Sessions, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback};
use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::Devices::Display::*;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD};
use windows::Win32::System::Wmi::*;
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, KillTimer, PostMessageW, SendMessageTimeoutW, SetTimer, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};

/// A cover's side, px: it's drawn smaller than this.
pub const COVER: u32 = 128;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub next: bool,
    pub previous: bool,
    /// Its cover, `COVER` px square, premultiplied BGRA.
    pub cover: Option<std::sync::Arc<Vec<u8>>>,
}

/// None: this PC doesn't have it, or it can't be told.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values {
    pub volume: Option<f32>,
    pub muted: bool,
    /// Where sound goes: ids and names, and which of them now.
    pub outputs: Vec<(String, String)>,
    pub output: usize,
    pub brightness: Option<f32>,
    pub wifi: Option<bool>,
    /// The network's name while connected.
    pub network: Option<String>,
    pub bluetooth: Option<bool>,
    pub song: Option<Song>,
    /// Asked at least once.
    pub known: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// Look at everything.
    All,
    /// Only what changes while one watches: sound and what's playing.
    Quick,
    Volume(f32),
    Muted(bool),
    Output(String),
    Brightness(f32),
    Wifi(bool),
    Bluetooth(bool),
    PlayPause,
    Next,
    Previous,
    /// What's playing, now and whenever it changes.
    Song,
    Dark(bool),
}

static VALUES: Mutex<Option<Values>> = Mutex::new(None);
static WORKER: OnceLock<Mutex<Sender<Ask>>> = OnceLock::new();
static STAGED: AtomicBool = AtomicBool::new(false);
static AWAKE: AtomicBool = AtomicBool::new(false);
/// Who hears about news: windows and their messages.
static HEARS: Mutex<Vec<(isize, u32)>> = Mutex::new(Vec::new());

/// Use made-up values, and touch nothing real.
pub fn pretend() {
    STAGED.store(true, Ordering::Relaxed);
    let outputs = vec![("a".into(), "Speakers".into()), ("b".into(), "Headphones".into())];
    let song = Song { title: "Ocean Avenue".into(), artist: "The Tides".into(), playing: true, next: true, previous: true, cover: Some(std::sync::Arc::new(stand_in_cover())) };
    *lock(&VALUES) = Some(Values { volume: Some(0.55), muted: false, outputs, output: 0, brightness: Some(0.8), wifi: Some(true), network: Some("Home".into()), bluetooth: Some(true), song: Some(song), known: true });
}

fn stand_in_cover() -> Vec<u8> {
    let n = COVER as i32;
    let mut px = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            let wave = ((u * 9.0 + (v * 14.0).sin() * 0.6).sin() * 0.5 + 0.5) * v;
            let c = |a: f32, b: f32| ((a + (b - a) * wave) * 255.0) as u8;
            px.extend_from_slice(&[c(0.75, 0.95), c(0.35, 0.80), c(0.15, 0.35 + 0.5 * u), 255]);
        }
    }
    px
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Tell this window when something changed.
pub fn tell(hwnd: HWND, message: u32) {
    let mut all = lock(&HEARS);
    all.retain(|(h, _)| *h != hwnd.0 && unsafe { IsWindow(HWND(*h)).as_bool() });
    all.push((hwnd.0, message));
}

pub fn values() -> Values {
    lock(&VALUES).clone().unwrap_or_default()
}

/// Change the values shown at once; the worker says later what came of it.
fn assume(f: impl FnOnce(&mut Values)) {
    if let Some(v) = lock(&VALUES).as_mut() {
        f(v);
    }
}

fn news() {
    for (hwnd, message) in lock(&HEARS).iter() {
        unsafe { PostMessageW(HWND(*hwnd), *message, WPARAM(0), LPARAM(0)) };
    }
}

pub fn ask(a: Ask) {
    match &a {
        Ask::Volume(v) => assume(|x| {
            x.volume = x.volume.map(|_| *v);
            x.muted = false;
        }),
        Ask::Muted(m) => assume(|x| x.muted = *m),
        Ask::Output(id) => assume(|x| x.output = x.outputs.iter().position(|o| o.0 == *id).unwrap_or(x.output)),
        Ask::Brightness(b) => assume(|x| x.brightness = x.brightness.map(|_| *b)),
        Ask::Wifi(on) => assume(|x| {
            x.wifi = x.wifi.map(|_| *on);
            if !on {
                x.network = None;
            }
        }),
        Ask::Bluetooth(on) => assume(|x| x.bluetooth = x.bluetooth.map(|_| *on)),
        Ask::PlayPause => assume(|x| {
            if let Some(s) = x.song.as_mut() {
                s.playing = !s.playing;
            }
        }),
        _ => {}
    }
    if STAGED.load(Ordering::Relaxed) {
        return news();
    }
    let to = WORKER.get_or_init(|| {
        let (to, from) = channel();
        std::thread::spawn(move || work(from));
        Mutex::new(to)
    });
    let _ = lock(to).send(a);
}

/// When staying awake ends, if it does.
static AWAKE_UNTIL: Mutex<Option<std::time::SystemTime>> = Mutex::new(None);
static AWAKE_TIMER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Stay on for so many seconds.
pub fn awake_for(secs: u32) {
    keep_awake(true);
    unsafe extern "system" fn over(_: HWND, _: u32, _: usize, _: u32) {
        keep_awake(false);
        crate::control::look_again();
    }
    let id = unsafe { SetTimer(None, 0, secs.saturating_mul(1000).min(0x7FFF_FFFF), Some(over)) };
    AWAKE_TIMER.store(id, Ordering::Relaxed);
    *lock(&AWAKE_UNTIL) = Some(std::time::SystemTime::now() + std::time::Duration::from_secs(secs as u64));
}

/// How many more seconds it stays on, if that ends.
pub fn awake_left() -> Option<u64> {
    let until = (*lock(&AWAKE_UNTIL))?;
    until.duration_since(std::time::SystemTime::now()).ok().map(|d| d.as_secs())
}

/// The PC and its screen stay on while this is on.
pub fn keep_awake(on: bool) {
    AWAKE.store(on, Ordering::Relaxed);
    *lock(&AWAKE_UNTIL) = None;
    let timer = AWAKE_TIMER.swap(0, Ordering::Relaxed);
    if timer != 0 {
        unsafe { KillTimer(None, timer) };
    }
    if !STAGED.load(Ordering::Relaxed) {
        // It lasts as long as the thread that asks: the caller is TIDE's
        // main one.
        unsafe { SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS }) };
    }
}

pub fn awake() -> bool {
    AWAKE.load(Ordering::Relaxed)
}

/// Of many changes to one level waiting, only the last counts.
fn latest(waiting: Vec<Ask>) -> Vec<Ask> {
    let mut out: Vec<Ask> = Vec::new();
    for a in waiting {
        let same = |b: &Ask| std::mem::discriminant(b) == std::mem::discriminant(&a);
        if matches!(a, Ask::Volume(_) | Ask::Brightness(_) | Ask::All | Ask::Quick | Ask::Song) {
            out.retain(|b| !same(b));
        }
        out.push(a);
    }
    out
}

#[derive(Default)]
struct Worker {
    wmi: Option<IWbemServices>,
    media: Option<Sessions>,
    /// The song whose cover we have.
    covered: Option<(String, String)>,
    cover: Option<std::sync::Arc<Vec<u8>>>,
    /// Brightness goes through the display's cable, not the laptop's panel.
    outside: bool,
    /// Told when another player takes over.
    hears: bool,
    /// The player whose news we hear, and its two notices.
    followed: Option<(Session, EventRegistrationToken, EventRegistrationToken)>,
}

fn work(from: Receiver<Ask>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut w = Worker::default();
    while let Ok(first) = from.recv() {
        let mut waiting = vec![first];
        while let Ok(more) = from.try_recv() {
            waiting.push(more);
        }
        for a in latest(waiting) {
            let r = w.one(&a);
            if let Err(e) = r {
                elog!("control: {} failed: {}", name(&a), e.message());
            }
        }
        news();
    }
}

/// For the log: never what is playing or connected.
fn name(a: &Ask) -> &'static str {
    match a {
        Ask::All | Ask::Quick => "looking",
        Ask::Volume(_) | Ask::Muted(_) => "sound",
        Ask::Output(_) => "sound output",
        Ask::Brightness(_) => "brightness",
        Ask::Wifi(_) => "Wi-Fi",
        Ask::Bluetooth(_) => "Bluetooth",
        Ask::PlayPause | Ask::Next | Ask::Previous | Ask::Song => "media",
        Ask::Dark(_) => "appearance",
    }
}

fn change(f: impl FnOnce(&mut Values)) {
    f(lock(&VALUES).get_or_insert_with(Values::default));
}

impl Worker {
    fn one(&mut self, a: &Ask) -> Result<()> {
        match a {
            Ask::All => {
                self.quick();
                change(|v| v.known = true);
                // The rest takes longer: what's known shows meanwhile.
                news();
                let (wifi, bluetooth) = (radio(RadioKind::WiFi), radio(RadioKind::Bluetooth));
                let network = network();
                change(|v| {
                    v.wifi = wifi.as_ref().map(on);
                    v.bluetooth = bluetooth.as_ref().map(on);
                    v.network = network;
                });
                news();
                let b = self.brightness();
                change(|v| v.brightness = b);
                Ok(())
            }
            Ask::Song => {
                self.follow();
                let song = self.song();
                change(|v| v.song = song);
                Ok(())
            }
            Ask::Quick => {
                self.quick();
                Ok(())
            }
            Ask::Volume(v) => unsafe {
                let e = endpoint()?;
                e.SetMasterVolumeLevelScalar(v.clamp(0.0, 1.0), std::ptr::null())?;
                e.SetMute(false, std::ptr::null())?;
                Ok(())
            },
            Ask::Muted(on) => unsafe { endpoint()?.SetMute(*on, std::ptr::null()) },
            Ask::Output(id) => {
                choose_output(id)?;
                self.quick();
                Ok(())
            }
            Ask::Brightness(b) => self.set_brightness(*b),
            Ask::Wifi(on) => set_radio(RadioKind::WiFi, *on),
            Ask::Bluetooth(on) => set_radio(RadioKind::Bluetooth, *on),
            Ask::PlayPause => self.media(|s| s.TryTogglePlayPauseAsync()?.get()),
            Ask::Next => self.media(|s| s.TrySkipNextAsync()?.get()),
            Ask::Previous => self.media(|s| s.TrySkipPreviousAsync()?.get()),
            Ask::Dark(dark) => set_dark(*dark),
        }
    }

    fn quick(&mut self) {
        let sound = endpoint().and_then(|e| unsafe { Ok((e.GetMasterVolumeLevelScalar()?, e.GetMute()?.as_bool())) }).ok();
        let (outputs, output) = outputs().unwrap_or_default();
        let song = self.song();
        change(|v| {
            v.volume = sound.map(|s| s.0);
            v.muted = sound.is_some_and(|s| s.1);
            v.outputs = outputs;
            v.output = output;
            v.song = song;
        });
    }

    fn session(&mut self) -> Option<Session> {
        if self.media.is_none() {
            self.media = Sessions::RequestAsync().and_then(|r| r.get()).ok();
        }
        self.media.as_ref()?.GetCurrentSession().ok()
    }

    /// Hear of other songs, and of other players: each says so itself, so
    /// nobody has to keep looking.
    fn follow(&mut self) {
        let now = self.session();
        let Some(all) = self.media.clone() else { return };
        if !self.hears {
            self.hears = all.CurrentSessionChanged(&TypedEventHandler::new(|_, _| {
                ask(Ask::Song);
                Ok(())
            })).is_ok();
        }
        if self.followed.as_ref().map(|f| &f.0) == now.as_ref() {
            return;
        }
        if let Some((s, a, b)) = self.followed.take() {
            let _ = (s.RemoveMediaPropertiesChanged(a), s.RemovePlaybackInfoChanged(b));
        }
        self.followed = now.and_then(|s| {
            let a = s.MediaPropertiesChanged(&TypedEventHandler::new(|_, _| {
                ask(Ask::Song);
                Ok(())
            })).ok()?;
            let b = s.PlaybackInfoChanged(&TypedEventHandler::new(|_, _| {
                ask(Ask::Song);
                Ok(())
            })).ok()?;
            Some((s, a, b))
        });
    }

    fn media(&mut self, f: impl FnOnce(&Session) -> Result<bool>) -> Result<()> {
        match self.session() {
            Some(s) => f(&s).map(|_| ()),
            None => Ok(()),
        }
    }

    fn song(&mut self) -> Option<Song> {
        let s = self.session()?;
        let p = s.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
        let (title, artist) = (p.Title().ok()?.to_string(), p.Artist().map(|a| a.to_string()).unwrap_or_default());
        if title.is_empty() {
            return None;
        }
        let info = s.GetPlaybackInfo().ok()?;
        let playing = info.PlaybackStatus().map(|s| s == Playback::Playing).unwrap_or(false);
        let can = info.Controls().ok();
        let this = Some((title.clone(), artist.clone()));
        if self.covered != this || self.cover.is_none() {
            self.cover = p.Thumbnail().ok().and_then(|t| cover(&t).ok()).map(std::sync::Arc::new);
            self.covered = this;
        }
        Some(Song {
            title,
            artist,
            playing,
            next: can.as_ref().and_then(|c| c.IsNextEnabled().ok()).unwrap_or(false),
            previous: can.as_ref().and_then(|c| c.IsPreviousEnabled().ok()).unwrap_or(false),
            cover: self.cover.clone(),
        })
    }

    fn services(&mut self) -> Result<IWbemServices> {
        if let Some(w) = &self.wmi {
            return Ok(w.clone());
        }
        unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let none = BSTR::new();
            let w = locator.ConnectServer(&BSTR::from("ROOT\\WMI"), &none, &none, &none, 0, &none, None)?;
            // 10: NTLM; 0: no authorisation service.
            CoSetProxyBlanket(&w, 10, 0, PCWSTR::null(), RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)?;
            self.wmi = Some(w.clone());
            Ok(w)
        }
    }

    /// The first answer to a question about the laptop's own screen.
    fn panel(&mut self, what: &str) -> Result<IWbemClassObject> {
        unsafe {
            let w = self.services()?;
            let found = w.ExecQuery(&BSTR::from("WQL"), &BSTR::from(format!("SELECT * FROM {what} WHERE Active=TRUE")), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None)?;
            let mut row = [None];
            let mut n = 0;
            found.Next(2000, &mut row, &mut n).ok()?;
            row[0].take().ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
        }
    }

    fn brightness(&mut self) -> Option<f32> {
        let mut panel = || -> Result<f32> {
            let mut v = VARIANT::default();
            unsafe {
                self.panel("WmiMonitorBrightness")?.Get(windows::core::w!("CurrentBrightness"), 0, &mut v, None, None)?;
                Ok(v.Anonymous.Anonymous.Anonymous.bVal as f32 / 100.0)
            }
        };
        match panel() {
            Ok(b) => {
                self.outside = false;
                Some(b)
            }
            // No screen of its own: ask the display over its cable.
            Err(_) => {
                self.outside = true;
                outside(None)
            }
        }
    }

    fn set_brightness(&mut self, b: f32) -> Result<()> {
        if self.outside {
            outside(Some(b));
            return Ok(());
        }
        unsafe {
            let this = self.panel("WmiMonitorBrightnessMethods")?;
            let mut path = VARIANT::default();
            this.Get(windows::core::w!("__PATH"), 0, &mut path, None, None)?;
            let path = (*path.Anonymous.Anonymous.Anonymous.bstrVal).clone();
            let w = self.services()?;
            let mut class = None;
            w.GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), 0, None, Some(&mut class), None)?;
            let mut takes = None;
            class.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?.GetMethod(windows::core::w!("WmiSetBrightness"), 0, &mut takes, std::ptr::null_mut())?;
            let given = takes.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?.SpawnInstance(0)?;
            let number = |n: i32, kind: VARENUM| {
                let mut v = VARIANT::default();
                (*v.Anonymous.Anonymous).vt = kind;
                (*v.Anonymous.Anonymous).Anonymous.lVal = n;
                v
            };
            // At once, and the level in percent.
            given.Put(windows::core::w!("Timeout"), 0, &number(0, VT_I4), 0)?;
            given.Put(windows::core::w!("Brightness"), 0, &number((b.clamp(0.0, 1.0) * 100.0).round() as i32, VT_UI1), 0)?;
            w.ExecMethod(&path, &BSTR::from("WmiSetBrightness"), 0, None, &given, None, None)
        }
    }
}

/// The main display's own brightness, over its cable (DDC/CI); `to`: set it.
fn outside(to: Option<f32>) -> Option<f32> {
    unsafe {
        let m = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut n = 0;
        if !GetNumberOfPhysicalMonitorsFromHMONITOR(m, &mut n).as_bool() || n == 0 {
            return None;
        }
        let mut all = vec![PHYSICAL_MONITOR::default(); n as usize];
        if !GetPhysicalMonitorsFromHMONITOR(m, &mut all).as_bool() {
            return None;
        }
        let mut out = None;
        for p in &all {
            let handle = p.hPhysicalMonitor;
            let (mut low, mut now, mut high) = (0, 0, 0);
            if GetMonitorBrightness(handle, &mut low, &mut now, &mut high) != 0 && high > low {
                if let Some(b) = to {
                    now = low + (b.clamp(0.0, 1.0) * (high - low) as f32).round() as u32;
                    SetMonitorBrightness(handle, now);
                }
                out = out.or(Some((now - low) as f32 / (high - low) as f32));
            }
        }
        DestroyPhysicalMonitors(&all);
        out
    }
}

fn endpoint() -> Result<IAudioEndpointVolume> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        all.GetDefaultAudioEndpoint(eRender, eMultimedia)?.Activate(CLSCTX_ALL, None)
    }
}

unsafe fn owned(p: PWSTR) -> String {
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

/// Every place sound can go, and which it goes to now.
fn outputs() -> Result<(Vec<(String, String)>, usize)> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let now = all.GetDefaultAudioEndpoint(eRender, eMultimedia).and_then(|d| d.GetId()).map(|p| owned(p)).unwrap_or_default();
        let list = all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut out = Vec::new();
        for i in 0..list.GetCount()? {
            let d = list.Item(i)?;
            let id = owned(d.GetId()?);
            let v = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?;
            let name = v.Anonymous.Anonymous.Anonymous.pwszVal.to_string().unwrap_or_default();
            out.push((id, short_name(&name)));
        }
        let at = out.iter().position(|o| o.0 == now).unwrap_or(0);
        Ok((out, at))
    }
}

/// "Headphones (Some Long Driver Name)": the part people know.
fn short_name(name: &str) -> String {
    let (first, rest) = name.split_once(" (").unwrap_or((name, ""));
    let rest = rest.strip_suffix(')').unwrap_or(rest);
    // "Headphones (Buds Pro)" and the like: the brackets say which.
    let driver = ["Audio", "audio", "Realtek", "Array", "SST", "Smart Sound", "Definition"].iter().any(|d| rest.contains(d));
    if rest.is_empty() || driver { first.trim().to_string() } else { rest.trim().to_string() }
}

/// Make `id` where all sound goes. Windows has no public call for this;
/// every sound switcher uses this one (IPolicyConfig, the same since
/// Windows 7).
fn choose_output(id: &str) -> Result<()> {
    const CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const POLICY: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    /// SetDefaultEndpoint's place among its calls.
    const SET_DEFAULT: usize = 13;
    unsafe {
        let made: windows::core::IUnknown = CoCreateInstance(&CLIENT, None, CLSCTX_ALL)?;
        let mut policy = std::ptr::null();
        made.query(&POLICY, &mut policy).ok()?;
        let calls = *(policy as *const *const *const std::ffi::c_void);
        let set: unsafe extern "system" fn(*const std::ffi::c_void, PCWSTR, i32) -> HRESULT = std::mem::transmute(*calls.add(SET_DEFAULT));
        let id = HSTRING::from(id);
        let mut r = HRESULT(0);
        for role in [eConsole, eMultimedia, eCommunications] {
            r = set(policy, PCWSTR(id.as_ptr()), role.0);
        }
        // Ours to let go of.
        drop(windows::core::IUnknown::from_raw(policy as *mut _));
        r.ok()
    }
}

fn radio(kind: RadioKind) -> Option<Radio> {
    let all = Radio::GetRadiosAsync().ok()?.get().ok()?;
    all.into_iter().find(|r| r.Kind().map(|k| k == kind).unwrap_or(false))
}

fn on(r: &Radio) -> bool {
    r.State().map(|s| s == RadioState::On).unwrap_or(false)
}

fn set_radio(kind: RadioKind, to: bool) -> Result<()> {
    let _ = Radio::RequestAccessAsync().and_then(|r| r.get());
    let Some(r) = radio(kind) else { return Ok(()) };
    let done = r.SetStateAsync(if to { RadioState::On } else { RadioState::Off })?.get()?;
    if done != RadioAccessStatus::Allowed {
        elog!("control: Windows didn't let a radio be switched ({})", done.0);
    }
    let now = on(&r);
    change(|v| match kind {
        RadioKind::WiFi => v.wifi = Some(now),
        _ => v.bluetooth = Some(now),
    });
    Ok(())
}

fn network() -> Option<String> {
    let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
    if p.GetNetworkConnectivityLevel().ok()? == NetworkConnectivityLevel::None || !p.IsWlanConnectionProfile().ok()? {
        return None;
    }
    p.ProfileName().ok().map(|n| n.to_string()).filter(|n| !n.is_empty())
}

fn cover(t: &IRandomAccessStreamReference) -> Result<Vec<u8>> {
    use windows::Win32::Graphics::Imaging::*;
    let stream = t.OpenReadAsync()?.get()?;
    let size = stream.Size()?.min(16 << 20) as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.get()?;
    let mut bytes = vec![0u8; size as usize];
    reader.ReadBytes(&mut bytes)?;
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let from = wic.CreateStream()?;
        from.InitializeFromMemory(&bytes)?;
        let frame = wic.CreateDecoderFromStream(&from, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;
        // Its middle square.
        let side = w.min(h).max(1);
        let cut = wic.CreateBitmapClipper()?;
        cut.Initialize(&frame, &WICRect { X: ((w - side) / 2) as i32, Y: ((h - side) / 2) as i32, Width: side as i32, Height: side as i32 })?;
        let small = wic.CreateBitmapScaler()?;
        small.Initialize(&cut, COVER, COVER, WICBitmapInterpolationModeFant)?;
        let out = wic.CreateFormatConverter()?;
        out.Initialize(&small, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut px = vec![0u8; (COVER * COVER * 4) as usize];
        out.CopyPixels(std::ptr::null(), COVER * 4, &mut px)?;
        Ok(px)
    }
}

/// Windows and apps, light or dark, as Settings > Personalisation does.
fn set_dark(dark: bool) -> Result<()> {
    let light: u32 = if dark { 0 } else { 1 };
    let key = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    unsafe {
        for name in [windows::core::w!("AppsUseLightTheme"), windows::core::w!("SystemUsesLightTheme")] {
            RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_DWORD.0, Some(&light as *const _ as *const _), 4).ok()?;
        }
        let what = HSTRING::from("ImmersiveColorSet");
        SendMessageTimeoutW(HWND(0xFFFF), WM_SETTINGCHANGE, WPARAM(0), LPARAM(what.as_ptr() as isize), SMTO_ABORTIFHUNG, 300, None);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_of_a_drag_is_done() {
        let done = latest(vec![Ask::Volume(0.1), Ask::Volume(0.2), Ask::Muted(true), Ask::Volume(0.3), Ask::Next, Ask::Next]);
        assert_eq!(done, vec![Ask::Muted(true), Ask::Volume(0.3), Ask::Next, Ask::Next]);
    }

    #[test]
    fn sound_outputs_have_short_names() {
        assert_eq!(short_name("Speakers (Realtek(R) Audio)"), "Speakers");
        assert_eq!(short_name("Headphones (Buds Pro)"), "Buds Pro");
        assert_eq!(short_name("Monitor"), "Monitor");
    }

    #[test]
    fn a_change_shows_at_once() {
        pretend();
        ask(Ask::Volume(0.2));
        assert_eq!(values().volume, Some(0.2));
        ask(Ask::Wifi(false));
        assert_eq!((values().wifi, values().network), (Some(false), None));
        ask(Ask::Output("b".into()));
        assert_eq!(values().output, 1);
        // It has no brightness to change: none appears.
        assume(|v| v.brightness = None);
        ask(Ask::Brightness(0.5));
        assert_eq!(values().brightness, None);
        pretend();
    }

    /// Only looks: `cargo test looks_at_this_pc -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn looks_at_this_pc() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut w = Worker::default();
        for turn in 0..2 {
            let t = std::time::Instant::now();
            w.quick();
            let quick = t.elapsed();
            let t = std::time::Instant::now();
            let radios = (radio(RadioKind::WiFi).is_some(), radio(RadioKind::Bluetooth).is_some());
            let radio_ms = t.elapsed();
            let t = std::time::Instant::now();
            let brightness = w.brightness().is_some();
            println!("turn {turn}: quick {quick:?}, radios {radios:?} {radio_ms:?}, brightness {brightness} (outside {}) {:?}", w.outside, t.elapsed());
        }
        let v = lock(&VALUES).clone().unwrap();
        println!("volume {}, outputs {}, song {}, cover {}", v.volume.is_some(), v.outputs.len(), v.song.is_some(), v.song.is_some_and(|s| s.cover.is_some()));
    }
}
