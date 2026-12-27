//! Small drawn pictures for TIDE's own actions and Search's views: white on
//! a coloured tile as in the Mac's Settings, or plain in one colour.

use crate::control::{bluetooth_icon, cast, cup, half_moon, overview_icon, padlock, phone, speaker, sun, viewfinder, Pen};
use crate::kit::{gear, rgba, tile};
use crate::snap;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1SolidColorBrush};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sign {
    /// A window place (`snap::SPOTS`).
    Place(u8),
    Overview,
    Controls,
    Moon,
    Sun,
    Speaker,
    Muted,
    Display,
    Wifi,
    Bluetooth,
    Cup,
    Play,
    Next,
    Previous,
    Camera,
    Cast,
    Bell,
    Lock,
    Power,
    Restart,
    Leave,
    Bin,
    Gear,
    Timer,
    Note,
    Clipboard,
    Apps,
    Files,
    Actions,
    Search,
    /// A phone, and something on its way to it.
    Phone,
}

fn hex(c: u32) -> D2D1_COLOR_F {
    let v = |s: u32| ((c >> s) & 0xFF) as f32 / 255.0;
    rgba(v(16), v(8), v(0), 1.0)
}

impl Sign {
    /// The tile's colour: one of Apple's system colours.
    fn color(self) -> D2D1_COLOR_F {
        hex(match self {
            Sign::Place(_) | Sign::Overview | Sign::Wifi | Sign::Bluetooth | Sign::Display | Sign::Files | Sign::Apps => 0x0A84FF,
            Sign::Moon | Sign::Cast => 0x5E5CE6,
            Sign::Sun | Sign::Cup | Sign::Timer | Sign::Clipboard => 0xFF9F0A,
            Sign::Speaker | Sign::Muted | Sign::Play | Sign::Next | Sign::Previous => 0xFF375F,
            Sign::Power | Sign::Restart | Sign::Leave | Sign::Bell => 0xFF453A,
            Sign::Note => 0xF7B500,
            Sign::Camera => 0x30B0C7,
            Sign::Controls | Sign::Lock | Sign::Bin | Sign::Gear | Sign::Search => 0x8E8E93,
            Sign::Actions => 0xBF5AF2,
            Sign::Phone => 0x30C759,
        })
    }
}

/// `sign` on its tile, `size` px, at (x, y) px.
pub fn icon(dc: &ID2D1DeviceContext, sign: Sign, x: f32, y: f32, size: f32) -> Result<()> {
    let c = sign.color();
    let mix = |k: f32, to: f32| rgba(c.r + (to - c.r) * k, c.g + (to - c.g) * k, c.b + (to - c.b) * k, 1.0);
    tile(dc, x, y, size, mix(0.16, 1.0), mix(0.08, 0.0))?;
    let ink = unsafe { dc.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)? };
    glyph(dc, sign, &ink, x + size / 2.0, y + size / 2.0, size / 38.0)
}

/// `sign` alone in `ink`, its middle at (x, y) px; about 22 points across at
/// `s` = 1 px a point.
pub fn glyph(dc: &ID2D1DeviceContext, sign: Sign, ink: &ID2D1SolidColorBrush, x: f32, y: f32, s: f32) -> Result<()> {
    let p = Pen { dc, s, x, y };
    let b = ink;
    match sign {
        Sign::Place(n) => {
            p.ring(-12.0, -9.0, 24.0, 18.0, 4.0, 1.8, b);
            if n as usize == snap::BACK {
                // Back to where it was: an arrow turning left.
                p.arc(0.0, 0.8, 4.2, -180.0, 90.0, 1.8, b)?;
                p.shape(&[(-7.2, 0.6), (-1.2, 0.6), (-4.2, 4.4)], b)?;
            } else {
                for (x, y, w, h) in snap::picture(n as usize) {
                    p.round(-9.6 + x * 19.2, -6.6 + y * 13.2, w * 19.2, h * 13.2, 1.8, b);
                }
            }
        }
        Sign::Overview => overview_icon(&p, b, 0.0, 0.0),
        Sign::Controls => {
            for (y, on) in [(-5.4f32, false), (5.4, true)] {
                p.ring(-11.0, y - 4.2, 22.0, 8.4, 4.2, 1.7, b);
                p.disc(if on { 6.8 } else { -6.8 }, y, 4.2, b);
            }
        }
        Sign::Moon => half_moon(&p, b, 0.0, 0.0, 0.0)?,
        Sign::Sun => sun(&p, b, 0.0, 0.0, 1.35),
        Sign::Display => sun(&p, b, 0.0, 0.0, 1.35),
        Sign::Speaker => speaker(&Pen { s: s * 1.45, ..p }, b, -1.6, 0.0, 2)?,
        Sign::Muted => speaker(&Pen { s: s * 1.45, ..p }, b, 1.0, 0.0, -1)?,
        Sign::Wifi => {
            for r in [13.0f32, 8.4] {
                p.arc(0.0, 7.0, r, -135.0, -45.0, 2.6, b)?;
            }
            p.disc(0.0, 5.6, 2.5, b);
        }
        Sign::Bluetooth => bluetooth_icon(&p, b, 0.0, 0.0)?,
        Sign::Cup => cup(&p, b, 0.8, 0.6)?,
        Sign::Play => {
            p.shape(&[(-10.5, -6.5), (-0.5, 0.0), (-10.5, 6.5)], b)?;
            p.round(3.0, -7.0, 3.2, 14.0, 1.2, b);
            p.round(8.6, -7.0, 3.2, 14.0, 1.2, b);
        }
        Sign::Next | Sign::Previous => {
            let k = if sign == Sign::Next { 1.0 } else { -1.0 };
            p.shape(&[(-11.0 * k, -6.0), (-1.4 * k, 0.0), (-11.0 * k, 6.0)], b)?;
            p.shape(&[(-0.4 * k, -6.0), (9.2 * k, 0.0), (-0.4 * k, 6.0)], b)?;
        }
        Sign::Camera => viewfinder(&p, b, 0.0, 0.0),
        Sign::Cast => cast(&p, b, 0.0, 0.0)?,
        Sign::Bell => {
            p.shape(&[(-8.0, 5.0), (-5.6, 1.6), (-5.6, -3.0), (-2.8, -7.4), (2.8, -7.4), (5.6, -3.0), (5.6, 1.6), (8.0, 5.0)], b)?;
            p.disc(0.0, 8.6, 2.2, b);
        }
        Sign::Lock => padlock(&p, b, 0.0, 0.0)?,
        Sign::Power => {
            p.arc(0.0, 0.8, 8.6, -58.0, 238.0, 2.4, b)?;
            p.line(0.0, -10.0, 0.0, -1.4, 2.4, b);
        }
        Sign::Restart => {
            p.arc(0.0, 0.0, 8.6, -30.0, 262.0, 2.3, b)?;
            p.shape(&[(3.6, -4.6), (11.6, -4.0), (8.4, 2.0)], b)?;
        }
        Sign::Leave => {
            p.ring(-10.0, -9.5, 11.5, 19.0, 3.0, 2.0, b);
            p.line(-3.6, 0.0, 9.4, 0.0, 2.2, b);
            p.line(9.8, 0.0, 5.6, -4.2, 2.2, b);
            p.line(9.8, 0.0, 5.6, 4.2, 2.2, b);
        }
        Sign::Bin => {
            p.line(-8.6, -6.4, 8.6, -6.4, 2.0, b);
            p.line(-2.6, -9.4, 2.6, -9.4, 2.0, b);
            p.ring(-6.6, -6.4, 13.2, 16.0, 2.6, 2.0, b);
            p.line(-2.3, -2.2, -2.3, 5.8, 1.7, b);
            p.line(2.3, -2.2, 2.3, 5.8, 1.7, b);
        }
        Sign::Gear => gear(dc, b, x, y, 11.6 * s),
        Sign::Timer => {
            p.circle(0.0, 1.2, 9.0, 2.0, b);
            p.line(-2.4, -11.0, 2.4, -11.0, 2.0, b);
            p.line(0.0, 1.2, 0.0, -3.8, 2.0, b);
            p.line(0.0, 1.2, 3.2, 3.2, 2.0, b);
        }
        Sign::Note => {
            p.ring(-8.5, -10.0, 17.0, 20.0, 3.4, 1.9, b);
            for (y, w) in [(-4.4f32, 8.6f32), (0.0, 8.6), (4.4, 4.8)] {
                p.line(-4.3, y, -4.3 + w, y, 1.7, b);
            }
        }
        Sign::Clipboard => {
            p.ring(-8.0, -8.8, 16.0, 19.0, 3.2, 1.9, b);
            p.round(-4.6, -11.4, 9.2, 5.6, 2.0, b);
            for (y, w) in [(-0.6f32, 8.0f32), (4.2, 5.4)] {
                p.line(-4.0, y, -4.0 + w, y, 1.7, b);
            }
        }
        Sign::Apps => {
            // An A of three rounded strokes, as on the Applications folder.
            p.line(-7.4, 8.0, 1.6, -8.4, 2.4, b);
            p.line(7.4, 8.0, -1.6, -8.4, 2.4, b);
            p.line(-10.4, 3.6, 10.4, 3.6, 2.4, b);
        }
        Sign::Files => {
            p.shape(&[(-10.6, -7.0), (-3.6, -7.0), (-1.2, -4.4), (10.6, -4.4), (10.6, -2.6), (-10.6, -2.6)], b)?;
            p.round(-11.3, -1.6, 22.6, 10.2, 2.2, b);
        }
        Sign::Actions => {
            // Two layers seen from the side.
            p.shape(&[(0.0, -9.4), (10.6, -3.4), (0.0, 2.6), (-10.6, -3.4)], b)?;
            for (x0, x1) in [(-10.8f32, 0.0f32), (10.8, 0.0)] {
                p.line(x0, 2.2, x1, 8.4, 2.2, b);
            }
        }
        Sign::Search => {
            p.circle(-1.6, -1.6, 7.2, 2.1, b);
            p.line(4.3, 4.3, 8.3, 8.3, 2.4, b);
        }
        Sign::Phone => phone(&p, b, 0.0, 0.0)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::Kit;

    /// `cargo test pictures_of_signs -- --ignored`: every sign, on its tile
    /// and plain, to look at in target/pictures/signs.bmp.
    #[test]
    #[ignore]
    fn pictures_of_signs() {
        use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT};
        let _queue = unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA }).unwrap() };
        let kit = Kit::new(&crate::lens::create_device().unwrap()).unwrap();
        let mut all: Vec<Sign> = (0..snap::SPOTS.len() as u8).map(Sign::Place).collect();
        use Sign::*;
        all.extend([
            Overview, Controls, Moon, Sun, Speaker, Muted, Display, Wifi, Bluetooth, Cup, Play, Next, Previous, Camera, Cast, Bell, Lock, Power, Restart, Leave, Bin, Gear, Timer, Note, Clipboard, Apps, Files, Actions, Search, Phone,
        ]);
        let (across, cell) = (10u32, 84.0f32);
        let rows = (all.len() as u32).div_ceil(across);
        crate::kit::save_picture(&kit, across * cell as u32, rows * cell as u32 * 2, "signs", |dc| unsafe {
            dc.Clear(Some(&rgba(0.93, 0.93, 0.95, 1.0)));
            let ink = dc.CreateSolidColorBrush(&rgba(0.15, 0.15, 0.17, 1.0), None)?;
            for (i, s) in all.iter().enumerate() {
                let (x, y) = ((i as u32 % across) as f32 * cell, (i as u32 / across) as f32 * cell * 2.0);
                icon(dc, *s, x + 12.0, y + 12.0, 60.0)?;
                glyph(dc, *s, &ink, x + 42.0, y + cell + 42.0, 1.38)?;
            }
            Ok(())
        })
        .unwrap();
        crate::end();
    }
}
