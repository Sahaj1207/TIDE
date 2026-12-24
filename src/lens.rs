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
//! Capture runs only while the glass is showing. A frame arrives whenever the
//! screen changes; only the area around the island is copied and redrawn.

use std::sync::atomic::{AtomicU8, Ordering};
use windows::core::{s, ComInterface, PCSTR};
use windows::Foundation::Numerics::Vector2;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureAccess, GraphicsCaptureAccessKind, GraphicsCaptureItem,
    GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus;
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D_DRIVER_TYPE_HARDWARE, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
use windows::Win32::System::WinRT::Composition::ICompositorInterop;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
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

/// Mirrors `cbuffer Lens` in lens.hlsl.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Constants {
    origin: [f32; 2],
    screen_size: [f32; 2],
    rects: [[f32; 4]; 3],
    corners: [[f32; 4]; 3],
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
    _pad: f32,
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

struct Capture {
    /// None for a still picture (`show_still`), used by TIDE's test stage.
    _session: Option<GraphicsCaptureSession>,
    pool: Option<Direct3D11CaptureFramePool>,
    /// The part of the screen the glass reads: only the strip around the
    /// window (plus the lens's reach), not the whole monitor.
    strip: Option<Strip>,
    size: (u32, u32),
    /// Monitor top-left on the desktop.
    origin: (i32, i32),
    monitor: HMONITOR,
    /// The newest frame, kept open so a moved island can copy its new area
    /// (the pool has two buffers: this one and the next).
    held: Option<Direct3D11CaptureFrame>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(frame) = self.held.take() {
            let _ = frame.Close();
        }
        if let Some(pool) = &self.pool {
            let _ = pool.Close();
        }
        if let Some(session) = &self._session {
            let _ = session.Close();
        }
    }
}

/// The renderer. Lives on the backdrop thread, with the composition objects.
pub struct Lens {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    dxgi: IDXGIDevice,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    constants: ID3D11Buffer,
    swapchain: IDXGISwapChain1,
    size: (u32, u32),
    surface: windows::UI::Composition::ICompositionSurface,
    capture: Option<Capture>,
    /// The monitor's capture item, kept: making one takes Windows 60-100 ms.
    items: std::cell::RefCell<Vec<(isize, GraphicsCaptureItem)>>,
    /// Told (with `message`) when a new frame arrives.
    notify: HWND,
    message: u32,
    /// Whether the texture holds anything yet.
    primed: bool,
    /// The most the window grows to (px): the screen under all of it is
    /// kept, so moving glass never runs past what was copied.
    cover: (i32, i32),
    /// Only screen changes inside this (desktop px) count; None: all do.
    watch: Option<RECT>,
    /// The glass's own window (desktop px): its redraws aren't changes.
    own: Option<RECT>,
}

/// Whether any part of the screen that changed in `frame` (Windows 11
/// 24H2 says which) falls inside `area`, in the frame's own pixels. None
/// where Windows can't say.
/// Changes wholly inside `own` are the glass's own window being redrawn
/// (Windows reports them though the window is left out of the capture).
fn changed_inside(frame: &Direct3D11CaptureFrame, area: RECT, own: Option<RECT>) -> Option<bool> {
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
        let n = regions.Size().ok()?;
        for i in 0..n {
            let r = regions.GetAt(i).ok()?;
            if r.X < area.right && r.X + r.Width > area.left && r.Y < area.bottom && r.Y + r.Height > area.top {
                let mine = own.is_some_and(|o| r.X >= o.left && r.Y >= o.top && r.X + r.Width <= o.right && r.Y + r.Height <= o.bottom);
                if !mine {
                    return Some(true);
                }
            }
        }
        Some(false)
    }
}

impl Lens {
    /// `device`: share an existing Direct3D device (one device per app
    /// saves memory); None makes one.
    pub fn new(compositor: &Compositor, notify: HWND, message: u32, device: Option<ID3D11Device>) -> windows::core::Result<Lens> {
        unsafe {
            let device = match device {
                Some(d) => d,
                None => create_device()?,
            };
            let context = device.GetImmediateContext()?;
            if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                mt.SetMultithreadProtected(true);
            }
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
            let dxgi: IDXGIDevice = device.cast()?;
            let swapchain = swapchain(&device, 8, 8)?;
            let surface = compositor.cast::<ICompositorInterop>()?.CreateCompositionSurfaceForSwapChain(&swapchain)?;
            Ok(Lens {
                device,
                context,
                dxgi,
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                sampler: sampler.unwrap(),
                constants: constants.unwrap(),
                swapchain,
                size: (8, 8),
                surface,
                capture: None,
                items: Default::default(),
                notify,
                message,
                primed: false,
                cover: (0, 0),
                watch: None,
                own: None,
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
        self.watch = area;
    }

    /// Draw from the next frame whatever changed (the glass moved).
    pub fn invalidate(&mut self) {
        if self.capture.as_ref().is_some_and(|c| c.pool.is_some()) {
            self.primed = false;
        }
    }

    /// The screen is being captured now.
    pub fn capturing(&self) -> bool {
        self.capture.is_some()
    }

    /// Where the glass's own window draws (desktop px).
    pub fn own(&mut self, area: Option<RECT>) {
        self.own = area;
    }

    /// Running and drawn at least once, so the brush shows the glass.
    pub fn ready(&self) -> bool {
        self.capture.is_some() && self.primed
    }

    /// Capture `monitor`, if not already. False if it can't.
    pub fn start(&mut self, monitor: HMONITOR) -> bool {
        if self.capture.as_ref().is_some_and(|c| c.monitor == monitor) {
            return true;
        }
        self.stop();
        match self.start_capture(monitor) {
            Ok(capture) => {
                self.capture = Some(capture);
                self.primed = false;
                true
            }
            Err(e) => {
                give_up(&format!("capture failed to start: {}", e.message()));
                false
            }
        }
    }

    pub fn stop(&mut self) {
        self.capture = None;
        self.primed = false;
    }

    /// The capture item for `monitor`, made once.
    fn item(&self, monitor: HMONITOR) -> windows::core::Result<GraphicsCaptureItem> {
        if let Some((_, item)) = self.items.borrow().iter().find(|(m, _)| *m == monitor.0) {
            return Ok(item.clone());
        }
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor)? };
        self.items.borrow_mut().push((monitor.0, item.clone()));
        Ok(item)
    }

    /// Make the capture item for `monitor` ahead of time.
    pub fn prepare(&self, monitor: HMONITOR) {
        let _ = self.item(monitor);
    }

    /// Displays changed: items for the old layout are stale.
    pub fn forget_monitors(&mut self) {
        self.stop();
        self.items.borrow_mut().clear();
    }

    fn start_capture(&self, monitor: HMONITOR) -> windows::core::Result<Capture> {
        unsafe {
            let t = std::time::Instant::now();
            let ms = |t: &std::time::Instant| t.elapsed().as_secs_f32() * 1000.0;
            let item = self.item(monitor)?;
            let a = ms(&t);
            let size = item.Size()?;
            let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&self.dxgi)?.cast()?;
            // One buffer: each frame is copied (only the strip) and let go at
            // once, so Windows always has a buffer to write the next into.
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 1, size)?;
            let b = ms(&t);
            let (notify, message) = (self.notify.0, self.message);
            pool.FrameArrived(&windows::Foundation::TypedEventHandler::new(move |_, _| {
                let _ = PostMessageW(HWND(notify), message, WPARAM(0), LPARAM(0));
                Ok(())
            }))?;
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsCursorCaptureEnabled(false);
            // Never a yellow border around the screen: if Windows insists,
            // the island keeps the system blur.
            session.SetIsBorderRequired(false)?;
            let c = ms(&t);
            session.StartCapture()?;
            let d = ms(&t);
            crate::log::write("INFO", &format!("capture start: item {a:.1}, pool {b:.1}, session {c:.1}, start {d:.1} ms"));
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            GetMonitorInfoW(monitor, &mut info);
            Ok(Capture {
                _session: Some(session),
                pool: Some(pool),
                strip: None,
                size: (size.Width as u32, size.Height as u32),
                origin: (info.rcMonitor.left, info.rcMonitor.top),
                monitor,
                held: None,
            })
        }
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
            self.capture = Some(Capture {
                _session: None,
                pool: None,
                strip: Some(Strip { texture, view, at: (0, 0), size: (width, height) }),
                size: (width, height),
                origin,
                monitor: HMONITOR(0),
                held: None,
            });
            self.primed = true;
        }
        Ok(())
    }

    /// A frame arrived: keep the newest. True if there was one.
    pub fn take_frame(&mut self) -> bool {
        let Some(capture) = self.capture.as_mut() else { return false };
        let Some(pool) = capture.pool.as_ref() else { return false };
        let mut latest = None;
        // Anything changed behind the glass (or no way to tell)?
        let (x, y) = capture.origin;
        let local = |w: RECT| RECT { left: w.left - x, top: w.top - y, right: w.right - x, bottom: w.bottom - y };
        let area = self.watch.map(local);
        let own = self.own.map(local);
        let mut changed = area.is_none() || !self.primed;
        while let Ok(frame) = pool.TryGetNextFrame() {
            if !changed {
                changed = area.and_then(|a| changed_inside(&frame, a, own)).unwrap_or(true);
            }
            if let Some(old) = latest.replace(frame) {
                let _ = old.Close();
            }
        }
        let Some(frame) = latest else { return false };
        if !changed {
            let _ = frame.Close();
            return false;
        }
        if let Some(old) = capture.held.replace(frame) {
            let _ = old.Close();
        }
        true
    }

    /// Copy the part of the held frame under `window` (desktop px, plus the
    /// lens's reach) into the texture the shader reads.
    fn copy(&mut self, window: RECT, reach: i32) {
        let device = self.device.clone();
        let cover = self.cover;
        let Some(capture) = self.capture.as_mut() else { return };
        if capture.pool.is_none() {
            // A still picture: already in the texture.
            return;
        }
        let Some(frame) = capture.held.as_ref() else { return };
        let _ = (|| -> windows::core::Result<()> {
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
            let source: ID3D11Texture2D = unsafe { access.GetInterface()? };
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { source.GetDesc(&mut desc) };
            if (desc.Width, desc.Height) != capture.size {
                // The display changed size: start over on the next apply.
                return Err(windows::core::Error::from(windows::Win32::Foundation::E_FAIL));
            }
            let (w, h) = (capture.size.0 as i32, capture.size.1 as i32);
            let (x, y) = capture.origin;
            let window = RECT { right: window.right.max(window.left + cover.0), bottom: window.bottom.max(window.top + cover.1), ..window };
            let region = D3D11_BOX {
                left: (window.left - x - reach).clamp(0, w) as u32,
                top: (window.top - y - reach).clamp(0, h) as u32,
                right: (window.right - x + reach).clamp(0, w) as u32,
                bottom: (window.bottom - y + reach).clamp(0, h) as u32,
                front: 0,
                back: 1,
            };
            if region.right > region.left && region.bottom > region.top {
                let size = (region.right - region.left, region.bottom - region.top);
                if capture.strip.as_ref().map(|s| s.size) != Some(size) {
                    let (texture, view) = mip_texture(&device, size.0, size.1)?;
                    capture.strip = Some(Strip { texture, view, at: (0, 0), size });
                }
                let strip = capture.strip.as_mut().unwrap();
                strip.at = (region.left, region.top);
                unsafe {
                    self.context.CopySubresourceRegion(&strip.texture, 0, 0, 0, 0, &source, 0, Some(&region));
                    self.context.GenerateMips(&strip.view);
                }
            }
            Ok(())
        })()
        .map(|_| self.primed = true)
        .map_err(|_| self.capture = None);
        // TIDE's window doesn't move while shown: release the frame now.
        if let Some(c) = self.capture.as_mut() {
            if let Some(frame) = c.held.take() {
                let _ = frame.Close();
            }
        }
    }

    /// Draw the glass for `shapes` in the island window at `window` (desktop
    /// px), light turned `light` degrees from rest, at `scale` px per logical px.
    pub fn render(&mut self, window: RECT, shapes: &[LensShape], light: f32, scale: f32, tone: Tone) {
        if self.capture.is_none() || shapes.is_empty() {
            return;
        }
        // The bevel fits the smallest shape, so a slim pill isn't all edge.
        let smallest = shapes.iter().map(|s| s.half_height.min(s.half_width)).fold(f32::MAX, f32::min);
        let bevel = (BEVEL * scale).min(smallest * 0.8).max(2.0 * scale);
        let refraction = bevel * REFRACTION_PER_BEVEL;
        let blur = blur_for(tone.tint) * scale;
        let reach = (refraction * (1.0 + CHROMA) + blur).ceil() as i32 + 2;
        self.copy(window, reach);
        let Some(capture) = self.capture.as_ref() else { return };
        if !self.primed {
            return;
        }
        let Some(strip) = capture.strip.as_ref() else { return };
        let (width, height) = ((window.right - window.left).max(1) as u32, (window.bottom - window.top).max(1) as u32);
        let mut c = Constants {
            // The window's top-left within the strip the shader reads.
            origin: [(window.left - capture.origin.0 - strip.at.0 as i32) as f32, (window.top - capture.origin.1 - strip.at.1 as i32) as f32],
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
            ..Default::default()
        };
        for (i, s) in shapes.iter().take(3).enumerate() {
            c.rects[i] = [s.cx, s.cy, s.half_width, s.half_height];
            c.corners[i] = [s.top_radius, s.bottom_radius, s.power, 1.0];
        }
        let view = strip.view.clone();
        if let Err(e) = self.draw(width, height, &c, &view) {
            crate::elog!("[LENS] draw failed: {}", e.message());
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

/// A hardware Direct3D 11 device that Direct2D can draw with too.
pub fn create_device() -> windows::core::Result<ID3D11Device> {
    unsafe {
        let mut device = None;
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE(0), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, None)?;
        Ok(device.unwrap())
    }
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
