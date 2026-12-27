//! Clear glass: the island's glass drawn by FLOAT itself.
//!
//! Windows' own blur (the host backdrop brush in backdrop.rs) is strong and
//! fixed, and can't bend the view at the island's edge, so it can't look like
//! Apple's glass. Here the screen behind the island is captured
//! (Windows.Graphics.Capture), and a shader (lens.hlsl) draws it lightly
//! blurred, more colourful, and bent like a lens at the rim, into a swap
//! chain the compositor shows through a surface brush. That brush replaces
//! the blur in backdrop.rs and liquid.rs; the tint, rim, sheen and shadow
//! still sit on top.
//!
//! The cost of capturing: the island's windows have to be left out of every
//! capture (otherwise the glass would show a ghost of the island itself), so
//! while clear glass is on FLOAT doesn't appear in screenshots or screen
//! sharing. It needs Windows to capture without the yellow border; where it
//! won't, the island keeps the system blur.
//!
//! The capture itself (screen.rs) is shared by all of TIDE's glass and runs
//! only while some is showing. Only the area around the glass is copied and
//! redrawn.

use crate::screen;
use std::sync::atomic::{AtomicU8, Ordering};
use windows::core::{s, ComInterface, PCSTR};
use windows::Foundation::Numerics::Vector2;
use windows::Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind, GraphicsCaptureSession};
use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus;
use windows::Win32::Foundation::{CloseHandle, BOOLEAN, HANDLE, HMODULE, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Composition::ICompositorInterop;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::Threading::{CreateEventW, RegisterWaitForSingleObject, UnregisterWaitEx, INFINITE, WT_EXECUTEONLYONCE};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE};
use windows::UI::Composition::{CompositionBrush, CompositionStretch, Compositor};

const SHADER: &str = include_str!("lens.hlsl");

/// The look, in logical px (tuned in examples/mac_glass.rs).
///
/// How far what's behind blurs follows the Glass setting, from clear to
/// frosted, as Apple's Liquid Glass slider does: 3 px at the clear end
/// (Apple's clear glass: shapes and even large text show through), 12 px at
/// the default (Apple's regular glass: text becomes soft smudges), 22 px at
/// the frosted end (only colour and light get through).
fn blur_for(tint: f32) -> f32 {
    let t = tint.clamp(0.1, 0.9);
    if t <= 0.45 {
        3.0 + (t - 0.1) / 0.35 * 9.0
    } else {
        12.0 + (t - 0.45) / 0.45 * 10.0
    }
}
const BEVEL: f32 = 16.0;
/// How far the edge bends the view, per px of bevel.
const REFRACTION_PER_BEVEL: f32 = 1.4;
const CHROMA: f32 = 0.12;
/// The lit edge: a crisp hairline just inside the rim, bright where it faces
/// the light, a fainter glint opposite, as on Apple's glass. 0 = none.
const EDGE_LIGHT: f32 = 0.95;
/// Colour lift before the brightness is squeezed (Apple's web glass uses 180%).
const SATURATION: f32 = 1.8;
/// The light's resting direction: up and to the left, as the lit rim's.
const LIGHT_REST_DEGREES: f32 = 225.0;

/// Whether Windows lets FLOAT capture without the yellow border:
/// 0 = not asked yet, 1 = asking, 2 = yes, 3 = no.
static ACCESS: AtomicU8 = AtomicU8::new(0);

/// One glass shape, in physical px of the island window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensShape {
    pub cx: f32,
    pub cy: f32,
    pub half_width: f32,
    pub half_height: f32,
    pub top_radius: f32,
    pub bottom_radius: f32,
    /// Corner p-norm: 2 = circular, higher = continuous (squircle).
    pub power: f32,
}

/// The most pieces one window's glass can have (as in lens.hlsl).
pub const MOST: usize = 12;

/// Mirrors `cbuffer Lens` in lens.hlsl.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Constants {
    origin: [f32; 2],
    screen_size: [f32; 2],
    rects: [[f32; 4]; MOST],
    corners: [[f32; 4]; MOST],
    bevel: f32,
    refraction: f32,
    blur_radius: f32,
    chroma: f32,
    saturation: f32,
    glass_light: f32,
    light_angle: f32,
    scale: f32,
    tint: f32,
    edge_light: f32,
    merge: f32,
    count: f32,
}

/// How far apart (logical px) two pieces still flow together. Pieces
/// resting 8 px apart stay apart; closer, a liquid neck joins them.
const MERGE: f32 = 14.0;

/// What the glass is made of right now: how light (0 dark, 1 light) and the
/// Glass tint setting (0.1 clear to 0.9 dense).
#[derive(Clone, Copy)]
pub struct Tone {
    pub light: f32,
    pub tint: f32,
}

/// Ask Windows, once, off the calling thread (it can take a moment), whether
/// capture may run without the yellow border. `then` runs when it's known.
pub fn request_access(then: impl FnOnce() + Send + 'static) {
    if ACCESS.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("lens-access".into()).spawn(move || {
        let allowed = (|| -> windows::core::Result<bool> {
            if !GraphicsCaptureSession::IsSupported()? {
                return Ok(false);
            }
            let status = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)?.get()?;
            Ok(status == AppCapabilityAccessStatus::Allowed)
        })();
        let allowed = match allowed {
            Ok(allowed) => allowed,
            Err(e) => {
                crate::elog!("[LENS] capture access unknown: {}", e.message());
                false
            }
        };
        crate::log::write("INFO", if allowed { "[LENS] clear glass available" } else { "[LENS] clear glass unavailable: capture needs a border" });
        ACCESS.store(if allowed { 2 } else { 3 }, Ordering::SeqCst);
        then();
    });
}

/// Clear glass can be used (borderless capture allowed).
pub fn available() -> bool {
    ACCESS.load(Ordering::SeqCst) == 2
}

/// Never again this run (something failed that would show a border or a ghost).
pub fn give_up(why: &str) {
    crate::elog!("[LENS] clear glass off: {why}");
    ACCESS.store(3, Ordering::SeqCst);
}

/// Leave the island's windows out of every capture (or put them back).
pub fn exclude_from_capture(windows: &[HWND], exclude: bool) -> bool {
    let affinity = if exclude { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    windows.iter().filter(|h| h.0 != 0).all(|&h| unsafe { SetWindowDisplayAffinity(h, affinity).as_bool() })
}

struct Strip {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    /// Top-left in the capture, px.
    at: (u32, u32),
    size: (u32, u32),
}

/// A texture with a full mip chain (for the wide blur).
fn mip_texture(device: &ID3D11Device, width: u32, height: u32) -> windows::core::Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
    unsafe {
        let mut texture = None;
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 0,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_FLAG(D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0),
                MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS,
                ..Default::default()
            },
            None,
            Some(&mut texture),
        )?;
        let texture = texture.unwrap();
        let mut view = None;
        device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
        Ok((texture, view.unwrap()))
    }
}

/// The renderer. Lives on the backdrop thread, with the composition objects.
pub struct Lens {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    constants: ID3D11Buffer,
    swapchain: IDXGISwapChain1,
    size: (u32, u32),
    surface: windows::UI::Composition::ICompositionSurface,
    /// Its number among the glass that shares the screen's capture.
    id: u32,
    /// The part of the screen the glass reads: only the strip around the
    /// window (plus the lens's reach), not the whole display.
    strip: Option<Strip>,
    /// Which frame the strip was copied from, and which part of it.
    copied: Option<(u64, [u32; 4])>,
    /// The captured display's top left on the desktop.
    origin: (i32, i32),
    /// The strip is a still picture (`show_still`): TIDE's test stage.
    still: bool,
    /// Whether the strip holds anything yet.
    primed: bool,
    /// The most the window grows to (px): the screen under all of it is
    /// kept, so moving glass never runs past what was copied.
    cover: (i32, i32),
}

impl Lens {
    /// Every lens draws with the same device on the graphics card (`card`).
    /// Fails while Frosted glass is chosen: nothing uses the card then.
    pub fn new(compositor: &Compositor, notify: HWND, message: u32) -> windows::core::Result<Lens> {
        if !crate::prefs::get().liquid() {
            return Err(windows::core::Error::new(windows::Win32::Foundation::E_ABORT, windows::core::h!("Frosted glass is chosen").clone()));
        }
        unsafe {
            let device = card()?;
            let context = device.GetImmediateContext()?;
            let (vs_code, ps_code) = shaders()?;
            let mut vs = None;
            device.CreateVertexShader(vs_code, None, Some(&mut vs))?;
            let mut ps = None;
            device.CreatePixelShader(ps_code, None, Some(&mut ps))?;
            let mut sampler = None;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            let mut constants = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: (std::mem::size_of::<Constants>() as u32 + 15) & !15,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE,
                    ..Default::default()
                },
                None,
                Some(&mut constants),
            )?;
            let swapchain = swapchain(&device, 8, 8)?;
            let surface = compositor.cast::<ICompositorInterop>()?.CreateCompositionSurfaceForSwapChain(&swapchain)?;
            let id = screen::join(&device, notify, message)?;
            Ok(Lens {
                device,
                context,
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                sampler: sampler.unwrap(),
                constants: constants.unwrap(),
                swapchain,
                size: (8, 8),
                surface,
                id,
                strip: None,
                copied: None,
                origin: (0, 0),
                still: false,
                primed: false,
                cover: (0, 0),
            })
        }
    }

    /// Another brush on the same glass, for a second visual whose top-left
    /// sits at (x, y) px in the window.
    pub fn brush_at(&self, compositor: &Compositor, x: f32, y: f32) -> windows::core::Result<CompositionBrush> {
        let b = compositor.CreateSurfaceBrushWithSurface(&self.surface)?;
        b.SetStretch(CompositionStretch::None)?;
        b.SetHorizontalAlignmentRatio(0.0)?;
        b.SetVerticalAlignmentRatio(0.0)?;
        b.SetOffset(Vector2 { X: -x, Y: -y })?;
        b.cast()
    }

    /// The window's largest size (px), for what to copy of the screen.
    pub fn set_cover(&mut self, width: i32, height: i32) {
        self.cover = (width, height);
    }

    /// Redraw only for screen changes inside `area` (desktop px): for
    /// glass that sits still, like the Dock.
    pub fn watch(&mut self, area: Option<RECT>) {
        screen::watch(self.id, area);
    }

    /// Where the glass's own window draws (desktop px).
    pub fn own(&mut self, area: Option<RECT>) {
        screen::own(self.id, area);
    }

    /// The screen is being captured for it now, or about to be.
    pub fn capturing(&self) -> bool {
        self.still || screen::wanted(self.id)
    }

    /// Running and drawn at least once, so the brush shows the glass.
    pub fn ready(&self) -> bool {
        self.primed && self.capturing()
    }

    /// Show `monitor` from now on. It never waits: `message` comes when
    /// there's a frame, unless one's here already (`take_frame` says).
    /// False if it can't.
    pub fn start(&mut self, monitor: HMONITOR) -> bool {
        self.still = false;
        screen::want(self.id, monitor)
    }

    pub fn stop(&mut self) {
        self.still = false;
        self.primed = false;
        self.copied = None;
        screen::rest(self.id);
    }

    /// Make the capture item for `monitor` ahead of time.
    pub fn prepare(&self, monitor: HMONITOR) {
        screen::prepare(monitor);
    }

    /// Displays changed: captures of the old layout are stale.
    pub fn forget_monitors(&mut self) {
        self.primed = false;
        self.copied = None;
        screen::forget();
    }

    /// Show the glass over a still picture instead of the screen: BGRA
    /// pixels, `width` x `height`, whose top-left is at `origin` on the
    /// desktop. For TIDE's test stage, so the glass can be checked in
    /// screenshots (live capture leaves the bar out of them).
    pub fn show_still(&mut self, pixels: &[u8], width: u32, height: u32, origin: (i32, i32)) -> windows::core::Result<()> {
        self.stop();
        unsafe {
            let (texture, view) = mip_texture(&self.device, width, height)?;
            self.context.UpdateSubresource(&texture, 0, None, pixels.as_ptr() as *const _, width * 4, 0);
            self.context.GenerateMips(&view);
            self.strip = Some(Strip { texture, view, at: (0, 0), size: (width, height) });
        }
        self.origin = origin;
        self.still = true;
        self.primed = true;
        Ok(())
    }

    /// Is there anything new behind the glass to draw?
    pub fn take_frame(&mut self) -> bool {
        screen::take(self.id)
    }

    /// Copy the part of the newest frame under `window` (desktop px, plus
    /// the lens's reach) into the texture the shader reads, unless it's
    /// there already.
    fn copy(&mut self, window: RECT, reach: i32) {
        if self.still {
            return;
        }
        let (id, cover, had) = (self.id, self.cover, self.copied);
        let (device, context, strip) = (&self.device, &self.context, &mut self.strip);
        let copied = screen::see(id, |v| -> windows::core::Result<Option<(u64, [u32; 4])>> {
            let (w, h) = (v.size.0 as i32, v.size.1 as i32);
            let (x, y) = v.origin;
            let window = RECT { right: window.right.max(window.left + cover.0), bottom: window.bottom.max(window.top + cover.1), ..window };
            let part = [
                (window.left - x - reach).clamp(0, w) as u32,
                (window.top - y - reach).clamp(0, h) as u32,
                (window.right - x + reach).clamp(0, w) as u32,
                (window.bottom - y + reach).clamp(0, h) as u32,
            ];
            if had == Some((v.count, part)) || part[2] <= part[0] || part[3] <= part[1] {
                return Ok(had);
            }
            let access: IDirect3DDxgiInterfaceAccess = v.frame.Surface()?.cast()?;
            let source: ID3D11Texture2D = unsafe { access.GetInterface()? };
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { source.GetDesc(&mut desc) };
            if (desc.Width, desc.Height) != v.size {
                // The display changed size: Windows says so soon after.
                return Ok(had);
            }
            let size = (part[2] - part[0], part[3] - part[1]);
            if strip.as_ref().map(|s| s.size) != Some(size) {
                let (texture, view) = mip_texture(device, size.0, size.1)?;
                *strip = Some(Strip { texture, view, at: (0, 0), size });
            }
            if let Some(s) = strip.as_mut() {
                s.at = (part[0], part[1]);
                let region = D3D11_BOX { left: part[0], top: part[1], right: part[2], bottom: part[3], front: 0, back: 1 };
                unsafe {
                    context.CopySubresourceRegion(&s.texture, 0, 0, 0, 0, &source, 0, Some(&region));
                    context.GenerateMips(&s.view);
                }
            }
            Ok(Some((v.count, part)))
        });
        match copied {
            Some(Ok(done)) => {
                self.copied = done;
                self.primed = self.primed || done.is_some();
                if let Some(o) = screen::see(id, |v| v.origin) {
                    self.origin = o;
                }
            }
            Some(Err(e)) => crate::elog!("[LENS] copy failed: {}", e.message()),
            None => {}
        }
    }

    /// Draw the glass for `shapes` in the island window at `window` (desktop
    /// px), light turned `light` degrees from rest, at `scale` px per logical px.
    pub fn render(&mut self, window: RECT, shapes: &[LensShape], light: f32, scale: f32, tone: Tone) {
        if !self.capturing() || shapes.is_empty() {
            return;
        }
        // The bevel fits the smallest shape, so a slim pill isn't all edge.
        let smallest = shapes.iter().map(|s| s.half_height.min(s.half_width)).fold(f32::MAX, f32::min);
        let bevel = (BEVEL * scale).min(smallest * 0.8).max(2.0 * scale);
        let refraction = bevel * REFRACTION_PER_BEVEL;
        let blur = blur_for(tone.tint) * scale;
        let reach = (refraction * (1.0 + CHROMA) + blur).ceil() as i32 + 2;
        self.copy(window, reach);
        if !self.primed {
            return;
        }
        let Some(strip) = self.strip.as_ref() else { return };
        let (width, height) = ((window.right - window.left).max(1) as u32, (window.bottom - window.top).max(1) as u32);
        let mut c = Constants {
            // The window's top-left within the strip the shader reads.
            origin: [(window.left - self.origin.0 - strip.at.0 as i32) as f32, (window.top - self.origin.1 - strip.at.1 as i32) as f32],
            screen_size: [strip.size.0 as f32, strip.size.1 as f32],
            bevel,
            refraction,
            blur_radius: blur,
            chroma: CHROMA,
            saturation: SATURATION,
            glass_light: tone.light.clamp(0.0, 1.0),
            light_angle: (LIGHT_REST_DEGREES + light).to_radians(),
            scale,
            tint: tone.tint.clamp(0.1, 0.9),
            edge_light: EDGE_LIGHT,
            merge: MERGE * scale,
            count: shapes.len().min(MOST) as f32,
            ..Default::default()
        };
        for (i, s) in shapes.iter().take(MOST).enumerate() {
            c.rects[i] = [s.cx, s.cy, s.half_width, s.half_height];
            c.corners[i] = [s.top_radius, s.bottom_radius, s.power, 0.0];
        }
        let view = strip.view.clone();
        if let Err(e) = self.draw(width, height, &c, &view) {
            crate::elog!("[LENS] draw failed: {}", e.message());
            if card_gone().is_some() {
                say_gone();
            }
        }
    }

    fn draw(&mut self, width: u32, height: u32, c: &Constants, screen: &ID3D11ShaderResourceView) -> windows::core::Result<()> {
        unsafe {
            if self.size != (width, height) {
                self.swapchain.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, 0)?;
                self.size = (width, height);
            }
            let target: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
            let mut rtv = None;
            self.device.CreateRenderTargetView(&target, None, Some(&mut rtv))?;
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&self.constants, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            std::ptr::copy_nonoverlapping(c as *const Constants as *const u8, mapped.pData as *mut u8, std::mem::size_of::<Constants>());
            self.context.Unmap(&self.constants, 0);
            self.context.OMSetRenderTargets(Some(&[rtv]), None);
            self.context.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: width as f32, Height: height as f32, MaxDepth: 1.0, ..Default::default() }]));
            self.context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.vs, None);
            self.context.PSSetShader(&self.ps, None);
            self.context.PSSetShaderResources(0, Some(&[Some(screen.clone())]));
            self.context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            self.context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            self.context.Draw(3, 0);
            self.context.OMSetRenderTargets(None, None);
            // No vsync wait: the compositor picks the frame up on its own beat.
            self.swapchain.Present(0, 0).ok()
        }
    }
}

impl Drop for Lens {
    fn drop(&mut self) {
        screen::part(self.id);
    }
}

/// A Direct3D 11 device that Direct2D can draw with too.
fn create(kind: D3D_DRIVER_TYPE) -> windows::core::Result<ID3D11Device> {
    unsafe {
        let mut device = None;
        D3D11CreateDevice(None, kind, HMODULE(0), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, None)?;
        device.ok_or_else(windows::core::Error::from_win32)
    }
}

/// What everything but Mac glass is drawn with: Windows' own drawing on the
/// processor (WARP). TIDE's pictures are small and drawn once; moving and
/// blurring them is the compositor's work, on the graphics card either way.
/// The card's driver would keep 40 to 50 MB in TIDE only to draw letters and
/// icons no faster, and could be reset under it.
pub fn create_device() -> windows::core::Result<ID3D11Device> {
    create(D3D_DRIVER_TYPE_WARP).or_else(|_| create(D3D_DRIVER_TYPE_HARDWARE))
}

/// The device on the graphics card, there while anything is made of Mac
/// glass. It can go at any moment: a driver that's updated or reset takes
/// it along, and Windows says so through `Loss`.
struct Card {
    device: ID3D11Device,
    _loss: Option<Loss>,
}

/// Windows' word that the device is gone, turned into a message.
struct Loss {
    device: ID3D11Device4,
    cookie: u32,
    event: HANDLE,
    wait: HANDLE,
}

thread_local! {
    static CARD: std::cell::RefCell<Option<Card>> = const { std::cell::RefCell::new(None) };
}
/// Who's told (window, message) when the graphics card's device is gone.
static TELL: std::sync::Mutex<(isize, u32)> = std::sync::Mutex::new((0, 0));

pub fn tell_of_loss(hwnd: HWND, message: u32) {
    *TELL.lock().unwrap_or_else(|e| e.into_inner()) = (hwnd.0, message);
}

unsafe extern "system" fn gone(_: *mut std::ffi::c_void, _: BOOLEAN) {
    say_gone();
}

/// Safe from any thread, and more than once: whoever's told looks itself.
pub fn say_gone() {
    let (hwnd, message) = *TELL.lock().unwrap_or_else(|e| e.into_inner());
    if hwnd != 0 {
        unsafe { PostMessageW(HWND(hwnd), message, WPARAM(0), LPARAM(0)) };
    }
}

impl Loss {
    fn watch(device: &ID3D11Device) -> windows::core::Result<Loss> {
        unsafe {
            let device: ID3D11Device4 = device.cast()?;
            let event = CreateEventW(None, true, false, None)?;
            let cookie = match device.RegisterDeviceRemovedEvent(event) {
                Ok(c) => c,
                Err(e) => {
                    CloseHandle(event);
                    return Err(e);
                }
            };
            let mut wait = HANDLE(0);
            if !RegisterWaitForSingleObject(&mut wait, event, Some(gone), None, INFINITE, WT_EXECUTEONLYONCE).as_bool() {
                let e = windows::core::Error::from_win32();
                device.UnregisterDeviceRemoved(cookie);
                CloseHandle(event);
                return Err(e);
            }
            Ok(Loss { device, cookie, event, wait })
        }
    }
}

impl Drop for Loss {
    fn drop(&mut self) {
        unsafe {
            // Waits for `gone` to finish, should it be running.
            let _ = UnregisterWaitEx(self.wait, INVALID_HANDLE_VALUE);
            self.device.UnregisterDeviceRemoved(self.cookie);
            CloseHandle(self.event);
        }
    }
}

fn card() -> windows::core::Result<ID3D11Device> {
    CARD.with(|c| {
        let mut c = c.borrow_mut();
        if let Some(c) = c.as_ref() {
            return Ok(c.device.clone());
        }
        let device = create(D3D_DRIVER_TYPE_HARDWARE)?;
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            unsafe { mt.SetMultithreadProtected(true) };
        }
        let loss = Loss::watch(&device);
        if let Err(e) = &loss {
            crate::elog!("[LENS] won't hear of a driver reset: {}", e.message());
        }
        *c = Some(Card { device: device.clone(), _loss: loss.ok() });
        Ok(device)
    })
}

/// Nothing is made of Mac glass any more: the graphics card's device goes,
/// and its driver's memory with it (screen.rs says when).
pub fn let_card_go() {
    if CARD.with(|c| c.borrow_mut().take()).is_some() {
        crate::info!("[LENS] the graphics card isn't needed now");
    }
}

/// Why the graphics card's device is gone, if it is.
pub fn card_gone() -> Option<windows::core::Error> {
    CARD.with(|c| c.borrow().as_ref().and_then(|c| unsafe { c.device.GetDeviceRemovedReason() }.err()))
}

fn swapchain(device: &ID3D11Device, width: u32, height: u32) -> windows::core::Result<IDXGISwapChain1> {
    unsafe {
        let factory: IDXGIFactory2 = CreateDXGIFactory2(0)?;
        factory.CreateSwapChainForComposition(
            device,
            &DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            },
            None,
        )
    }
}

/// The compiled shaders, made once for every lens.
static SHADERS: std::sync::OnceLock<(Vec<u8>, Vec<u8>)> = std::sync::OnceLock::new();

fn shaders() -> windows::core::Result<(&'static [u8], &'static [u8])> {
    // Compiling takes a fifth of a second: the first to ask does it, any
    // others wait for that.
    let made = SHADERS.get_or_init(|| {
        let code = |entry, target| compile(entry, target).map(|b| blob(&b).to_vec()).unwrap_or_default();
        (code(s!("vs"), s!("vs_5_0")), code(s!("ps"), s!("ps_5_0")))
    });
    if made.0.is_empty() || made.1.is_empty() {
        return Err(windows::core::Error::from(windows::Win32::Foundation::E_FAIL));
    }
    Ok((&made.0, &made.1))
}

/// Compile the shaders on another thread, before they're needed.
pub fn warm() {
    std::thread::spawn(|| {
        let _ = shaders();
    });
}

fn compile(entry: PCSTR, target: PCSTR) -> windows::core::Result<ID3DBlob> {
    unsafe {
        let mut code = None;
        let mut errors = None;
        let result = D3DCompile(SHADER.as_ptr() as *const _, SHADER.len(), s!("lens.hlsl"), None, None, entry, target, 0, 0, &mut code, Some(&mut errors));
        if result.is_err() {
            if let Some(errors) = errors {
                crate::elog!("[LENS] shader: {}", String::from_utf8_lossy(blob(&errors)));
            }
        }
        result.map(|_| code.unwrap())
    }
}

fn blob(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }
}

#[cfg(test)]
mod tests {
    use super::blur_for;

    #[test]
    fn glass_runs_from_clear_to_frosted() {
        assert!((blur_for(0.1) - 3.0).abs() < 1e-4);
        assert!((blur_for(0.45) - 12.0).abs() < 1e-4);
        assert!((blur_for(0.9) - 22.0).abs() < 1e-4);
        assert!(blur_for(0.3) < blur_for(0.6));
    }
}
