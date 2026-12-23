//! The icon under the pointer while it's dragged off the Dock: its own
//! small window, so it can go anywhere on the screen.

use crate::bar::Palette;
use crate::kit::{timespan, Kit};
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("TIDE.Drag");
const HIDE_TIMER: usize = 1;
const GONE_MS: f32 = 200.0;

pub struct DragIcon {
    hwnd: HWND,
    kit: Kit,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    icon: SpriteVisual,
    tag: SpriteVisual,
    /// The window's size and the icon's middle in it, px.
    size: (i32, i32),
    middle: (f32, f32),
}

unsafe extern "system" fn drag_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_TIMER {
        let _ = KillTimer(hwnd, HIDE_TIMER);
        ShowWindow(hwnd, SW_HIDE);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

impl DragIcon {
    pub fn new(kit: &Kit) -> Result<DragIcon> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(drag_proc), hInstance: instance.into(), lpszClassName: CLASS, ..Default::default() });
            let style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP;
            let hwnd = CreateWindowExW(style, CLASS, w!("TIDE Drag"), WS_POPUP, 0, 0, 1, 1, None, None, instance, None);
            if hwnd.0 == 0 {
                return Err(windows::core::Error::from_win32());
            }
            let target = kit.target(hwnd)?;
            let c = &kit.compositor;
            let root = c.CreateContainerVisual()?;
            root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
            target.SetRoot(&root)?;
            let icon = c.CreateSpriteVisual()?;
            root.Children()?.InsertAtTop(&icon)?;
            let tag = c.CreateSpriteVisual()?;
            root.Children()?.InsertAtTop(&tag)?;
            Ok(DragIcon { hwnd, kit: kit.clone(), _target: target, root, icon, tag, size: (1, 1), middle: (0.0, 0.0) })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Show `picture`, `px` square, its middle at `x`, `y` on the desktop.
    pub fn show(&mut self, picture: &CompositionDrawingSurface, px: f32, palette: &Palette, scale: f32, x: i32, y: i32) -> Result<()> {
        let brush = self.kit.compositor.CreateSurfaceBrushWithSurface(picture)?;
        brush.SetStretch(CompositionStretch::Fill)?;
        self.icon.StopAnimation(&HSTRING::from("Scale"))?;
        self.root.StopAnimation(&HSTRING::from("Opacity"))?;
        self.icon.SetScale(Vector3 { X: 1.0, Y: 1.0, Z: 1.0 })?;
        self.root.SetOpacity(1.0)?;
        self.icon.SetBrush(&brush)?;
        self.icon.SetSize(Vector2 { X: px, Y: px })?;
        let (tag, tw, th) = crate::dock::name_tag(&self.kit, palette, "Remove", scale)?;
        self.tag.SetBrush(&self.kit.picture(&tag)?)?;
        self.tag.SetSize(Vector2 { X: tw, Y: th })?;
        let w = px.max(tw).ceil();
        let gap = 8.0 * scale;
        self.size = (w as i32, (px + th + gap).ceil() as i32);
        self.middle = (w / 2.0, th + gap + px / 2.0);
        self.icon.SetOffset(Vector3 { X: (w - px) / 2.0, Y: th + gap, Z: 0.0 })?;
        self.icon.SetCenterPoint(Vector3 { X: px / 2.0, Y: px / 2.0, Z: 0.0 })?;
        // The picture's own margin already leaves room above it.
        self.tag.SetOffset(Vector3 { X: ((w - tw) / 2.0).round(), Y: gap, Z: 0.0 })?;
        self.tag.SetIsVisible(false)?;
        unsafe {
            let _ = KillTimer(self.hwnd, HIDE_TIMER);
        }
        self.move_to(x, y);
        unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        Ok(())
    }

    pub fn move_to(&self, x: i32, y: i32) {
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, x - self.middle.0 as i32, y - self.middle.1 as i32, self.size.0, self.size.1, SWP_NOACTIVATE);
        }
    }

    /// Away from the Dock: letting go here takes the app off it.
    pub fn away(&self, away: bool) {
        let _ = self.tag.SetIsVisible(away);
    }

    pub fn hide(&self) {
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    /// Let go away from the Dock: it shrinks into nothing.
    pub fn vanish(&self) -> Result<()> {
        self.tag.SetIsVisible(false)?;
        let c = &self.kit.compositor;
        let small = c.CreateVector3KeyFrameAnimation()?;
        small.InsertKeyFrame(1.0, Vector3 { X: 0.3, Y: 0.3, Z: 1.0 })?;
        small.SetDuration(timespan(GONE_MS))?;
        self.icon.StartAnimation(&HSTRING::from("Scale"), &small)?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrame(1.0, 0.0)?;
        fade.SetDuration(timespan(GONE_MS))?;
        self.root.StartAnimation(&HSTRING::from("Opacity"), &fade)?;
        unsafe { SetTimer(self.hwnd, HIDE_TIMER, GONE_MS as u32 + 20, None) };
        Ok(())
    }
}
