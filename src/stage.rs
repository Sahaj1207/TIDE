//! A stand-in desktop for testing (`tide --stage`): a colourful scene with
//! text drawn behind the bar, so the glass can be judged in screenshots
//! without showing anything of the real desktop. The bar's glass is drawn
//! from the same pixels (lens::Lens::show_still) instead of a live capture.

use windows::core::{w, Result};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Stage {
    #[allow(dead_code)]
    pub hwnd: HWND,
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub origin: (i32, i32),
    pub light: bool,
}

fn color(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a }
}

/// Paint the scene into BGRA pixels (premultiplied, opaque).
fn paint(width: u32, height: u32, scale: f32, light: bool) -> Result<Vec<u8>> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let bitmap = wic.CreateBitmap(width, height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let target = factory.CreateWicBitmapRenderTarget(
            &bitmap,
            &D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            },
        )?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let (w, h) = (width as f32, height as f32);
        target.BeginDraw();
        // Wallpaper: a dusk gradient.
        let stops = if light {
            [
                D2D1_GRADIENT_STOP { position: 0.0, color: color(0xf4, 0xf6, 0xfb, 1.0) },
                D2D1_GRADIENT_STOP { position: 0.6, color: color(0xdc, 0xe6, 0xf7, 1.0) },
                D2D1_GRADIENT_STOP { position: 1.0, color: color(0xf7, 0xe1, 0xe8, 1.0) },
            ]
        } else {
            [
                D2D1_GRADIENT_STOP { position: 0.0, color: color(0x5b, 0x3f, 0xd6, 1.0) },
                D2D1_GRADIENT_STOP { position: 0.55, color: color(0xd9, 0x46, 0xa8, 1.0) },
                D2D1_GRADIENT_STOP { position: 1.0, color: color(0xff, 0x7a, 0x59, 1.0) },
            ]
        };
        let collection = target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        let gradient = target.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: 0.0, y: 0.0 }, endPoint: D2D_POINT_2F { x: w, y: h } },
            None,
            &collection,
        )?;
        target.FillRectangle(&D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: h }, &gradient);

        // A window with text, under the left half of the bar.
        let paper = target.CreateSolidColorBrush(&color(255, 255, 255, 1.0), None)?;
        let ink = target.CreateSolidColorBrush(&color(0x1d, 0x1d, 0x1f, 1.0), None)?;
        let s = scale;
        let doc = D2D_RECT_F { left: 60.0 * s, top: 70.0 * s, right: 520.0 * s, bottom: h - 40.0 * s };
        target.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: doc, radiusX: 12.0 * s, radiusY: 12.0 * s }, &paper);
        let format = dwrite.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 17.0 * s, w!("en-us"))?;
        let title = dwrite.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 26.0 * s, w!("en-us"))?;
        let heading: Vec<u16> = "Weekly plan".encode_utf16().collect();
        target.DrawText(&heading, &title, &D2D_RECT_F { left: doc.left + 28.0 * s, top: doc.top + 22.0 * s, right: doc.right - 20.0 * s, bottom: doc.top + 70.0 * s }, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        let body: Vec<u16> = "Finish the launcher spike and measure how fast the bar opens. Check the glass over text, colour and white windows. Review the search ranking with real apps and files, then plan the preview pane and the actions menu for next week."
            .encode_utf16()
            .collect();
        target.DrawText(&body, &format, &D2D_RECT_F { left: doc.left + 28.0 * s, top: doc.top + 78.0 * s, right: doc.right - 28.0 * s, bottom: doc.bottom - 20.0 * s }, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);

        // Bright colour under the right half: what glass should carry through.
        for (x, c) in [(600.0, color(0xff, 0xb3, 0x47, 1.0)), (760.0, color(0x3e, 0xc7, 0xff, 1.0)), (920.0, color(0x34, 0xc7, 0x59, 1.0))] {
            let b = target.CreateSolidColorBrush(&c, None)?;
            target.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: x * s, y: h * 0.5 }, radiusX: 70.0 * s, radiusY: 70.0 * s }, &b);
        }
        target.EndDraw(None, None)?;

        let mut pixels = vec![0u8; (width * height * 4) as usize];
        bitmap.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        Ok(pixels)
    }
}

unsafe extern "system" fn stage_proc(hwnd: HWND, msg: u32, wparam: windows::Win32::Foundation::WPARAM, lparam: windows::Win32::Foundation::LPARAM) -> windows::Win32::Foundation::LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

impl Stage {
    /// A stage covering `area` (desktop px), shown just under the bar.
    pub fn new(area: RECT, scale: f32, light: bool) -> Result<Stage> {
        let (width, height) = ((area.right - area.left) as u32, (area.bottom - area.top) as u32);
        let pixels = paint(width, height, scale, light)?;
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let class = w!("TIDE.Stage");
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(stage_proc), hInstance: instance.into(), lpszClassName: class, ..Default::default() });
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                class,
                w!("TIDE stage"),
                WS_POPUP,
                area.left,
                area.top,
                width as i32,
                height as i32,
                None,
                None,
                instance,
                None,
            );
            // Show the pixels with UpdateLayeredWindow.
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(screen);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0 as u32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let dib = CreateDIBSection(memory, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
            let old = SelectObject(memory, dib);
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(
                hwnd,
                screen,
                Some(&POINT { x: area.left, y: area.top }),
                Some(&SIZE { cx: width as i32, cy: height as i32 }),
                memory,
                Some(&POINT { x: 0, y: 0 }),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(memory, old);
            DeleteObject(dib);
            DeleteDC(memory);
            ReleaseDC(None, screen);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Ok(Stage { hwnd, pixels, width, height, origin: (area.left, area.top), light })
        }
    }
}
