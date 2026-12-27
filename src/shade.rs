//! The highlight colour that goes with the wallpaper: its most lively
//! colour, made as strong as the other choices are.
//!
//! Colours are weighed in OKLab, where equal steps look equal, so a big soft
//! sky doesn't lose to a few loud pixels, nor the other way round.

use crate::info;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{GetSysColor, COLOR_BACKGROUND};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// For a wallpaper without colour: Graphite.
const GREY: [u8; 3] = [142, 142, 147];
/// Until the first look at the wallpaper.
const FIRST: [u8; 3] = [0, 122, 255];

struct Shade {
    colour: Option<[u8; 3]>,
    /// The picture it's from, and when that was made.
    from: Option<(String, Option<SystemTime>)>,
}

static NOW: Mutex<Shade> = Mutex::new(Shade { colour: None, from: None });

fn kept() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("TIDE").join("wallpaper-colour.txt"))
}

/// The wallpaper's colour as last seen.
pub fn colour() -> [u8; 3] {
    let mut now = NOW.lock().unwrap_or_else(|e| e.into_inner());
    if now.colour.is_none() && !crate::on_stage() {
        // As it was last time, so that nothing changes colour at the start.
        now.colour = kept().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| read(&t));
    }
    now.colour.unwrap_or(FIRST)
}

fn read(t: &str) -> Option<[u8; 3]> {
    let n: Vec<u8> = t.split_whitespace().map_while(|n| n.parse().ok()).collect();
    n.try_into().ok()
}

/// On the stage: the stand-in desktop's colour.
pub fn learn_from(bgra: &[u8]) {
    let c = of(bgra);
    info!("wallpaper colour: {c:?}");
    NOW.lock().unwrap_or_else(|e| e.into_inner()).colour = Some(c);
}

/// Look at the wallpaper again, and send `message` to `hwnd` if its colour is
/// another one.
pub fn learn(hwnd: HWND, message: u32) {
    if crate::on_stage() {
        return;
    }
    let hwnd = hwnd.0;
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let file = crate::menubar::wallpaper_file();
        let from = file.clone().map(|f| {
            let made = std::fs::metadata(&f).and_then(|m| m.modified()).ok();
            (f, made)
        });
        // Windows says "something changed" for many reasons.
        if from.is_some() && NOW.lock().unwrap_or_else(|e| e.into_inner()).from == from {
            return;
        }
        let px = match file.map(|f| crate::menubar::wallpaper(&f, 96)) {
            Some(Ok((px, _, _))) => px,
            // Being written just now, perhaps: the next look will do.
            Some(Err(_)) => return,
            None => {
                let c = unsafe { GetSysColor(COLOR_BACKGROUND) };
                vec![(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]
            }
        };
        let c = of(&px);
        let was = {
            let mut now = NOW.lock().unwrap_or_else(|e| e.into_inner());
            now.from = from;
            now.colour.replace(c)
        };
        if was != Some(c) {
            info!("wallpaper colour: {c:?}");
            if let Some(p) = kept() {
                let _ = std::fs::write(p, format!("{} {} {}", c[0], c[1], c[2]));
            }
            unsafe { PostMessageW(HWND(hwnd), message, WPARAM(0), LPARAM(0)) };
        }
    });
}

/// The highlight colour for a picture, BGRA.
fn of(bgra: &[u8]) -> [u8; 3] {
    const BINS: usize = 36;
    // How much there is of each hue, and where its middle is.
    let mut much = [0.0f32; BINS];
    let mut middle = [(0.0f32, 0.0f32); BINS];
    let mut n = 0.0f32;
    for p in bgra.chunks_exact(4) {
        let (l, a, b) = lab([p[2], p[1], p[0]]);
        let c = (a * a + b * b).sqrt();
        n += 1.0;
        // Greys have no hue; nearly black and nearly white show none.
        if c < 0.025 || !(0.12..0.97).contains(&l) {
            continue;
        }
        let i = (b.atan2(a).to_degrees().rem_euclid(360.0) / 360.0 * BINS as f32) as usize % BINS;
        much[i] += c;
        middle[i].0 += a;
        middle[i].1 += b;
    }
    // Neighbours count too: a hue seldom ends where a bin does.
    let around = |i: usize| (0..3).map(move |k| (i + BINS + k - 1) % BINS);
    let best = (0..BINS).max_by(|x, y| {
        let sum = |i: usize| around(i).map(|k| much[k]).sum::<f32>();
        sum(*x).total_cmp(&sum(*y))
    });
    let Some(best) = best.filter(|b| around(*b).map(|k| much[k]).sum::<f32>() > 0.004 * n) else { return GREY };
    let (a, b) = around(best).fold((0.0, 0.0), |s, k| (s.0 + middle[k].0, s.1 + middle[k].1));
    lively(b.atan2(a))
}

/// A hue as strong as a highlight is to be: white words can be read on it,
/// and yellow is still yellow.
fn lively(hue: f32) -> [u8; 3] {
    let deg = hue.to_degrees().rem_euclid(360.0);
    let from_yellow = (deg - 95.0).abs().min(360.0 - (deg - 95.0).abs());
    let l = 0.62 + 0.17 * (1.0 - from_yellow / 45.0).max(0.0);
    let mut c = 0.20;
    loop {
        if let Some(rgb) = rgb(l, c * hue.cos(), c * hue.sin()) {
            return rgb;
        }
        c -= 0.005;
        if c <= 0.0 {
            return GREY;
        }
    }
}

/// sRGB to OKLab (Björn Ottosson).
fn lab(rgb: [u8; 3]) -> (f32, f32, f32) {
    let [r, g, b] = rgb.map(|v| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    });
    let l = (0.41222147 * r + 0.53633254 * g + 0.051445995 * b).cbrt();
    let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171884 * g + 0.6299787 * b).cbrt();
    (0.21045426 * l + 0.7936178 * m - 0.004072047 * s, 1.9779985 * l - 2.4285922 * m + 0.4505937 * s, 0.025904037 * l + 0.78277177 * m - 0.80867577 * s)
}

/// Back to sRGB, if a screen can show it.
fn rgb(l: f32, a: f32, b: f32) -> Option<[u8; 3]> {
    let x = (l + 0.39633778 * a + 0.21580376 * b).powi(3);
    let y = (l - 0.105561346 * a - 0.06385417 * b).powi(3);
    let z = (l - 0.08948418 * a - 1.2914855 * b).powi(3);
    let all = [4.0767417 * x - 3.3077116 * y + 0.23096994 * z, -1.268438 * x + 2.6097574 * y - 0.34131938 * z, -0.0041960863 * x - 0.7034186 * y + 1.7076147 * z];
    if all.iter().any(|v| !(-0.002..=1.002).contains(v)) {
        return None;
    }
    Some(all.map(|v| {
        let v = v.clamp(0.0, 1.0);
        ((if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) * 255.0).round() as u8
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `parts`: colours, and how many pixels of each.
    fn picture(parts: &[([u8; 3], usize)]) -> Vec<u8> {
        parts.iter().flat_map(|(c, n)| std::iter::repeat([c[2], c[1], c[0], 255]).take(*n)).flatten().collect()
    }

    fn hue(c: [u8; 3]) -> f32 {
        let (_, a, b) = lab(c);
        b.atan2(a).to_degrees().rem_euclid(360.0)
    }

    fn near(a: f32, b: f32) -> bool {
        let d = (a - b).abs();
        d.min(360.0 - d) < 12.0
    }

    #[test]
    fn colours_go_there_and_back() {
        for c in [[0u8, 0, 0], [255, 255, 255], [18, 200, 90], [250, 60, 60], [1, 2, 200]] {
            let (l, a, b) = lab(c);
            let back = rgb(l, a, b).unwrap();
            assert!((0..3).all(|i| back[i].abs_diff(c[i]) <= 1), "{c:?} {back:?}");
        }
    }

    #[test]
    fn it_takes_after_the_wallpaper() {
        // A blue sky over a little green; a forest; a sunset with a dark
        // foreground; red dots on a big soft blue.
        let sky = of(&picture(&[([120, 170, 230], 700), ([60, 110, 50], 200), ([250, 250, 250], 100)]));
        assert!(near(hue(sky), hue([120, 170, 230])), "{sky:?}");
        let forest = of(&picture(&[([40, 80, 35], 800), ([90, 70, 50], 200)]));
        assert!(near(hue(forest), hue([40, 80, 35])), "{forest:?}");
        let sunset = of(&picture(&[([20, 15, 20], 600), ([240, 120, 40], 300), ([120, 60, 110], 100)]));
        assert!(near(hue(sunset), hue([240, 120, 40])), "{sunset:?}");
        let dots = of(&picture(&[([150, 190, 230], 980), ([255, 0, 0], 20)]));
        assert!(near(hue(dots), hue([150, 190, 230])), "{dots:?}");
    }

    #[test]
    fn without_colour_it_is_graphite() {
        assert_eq!(of(&picture(&[([0, 0, 0], 500), ([200, 200, 200], 500)])), GREY);
        assert_eq!(of(&picture(&[([255, 255, 255], 999), ([255, 0, 0], 1)])), GREY);
        assert_eq!(of(&[]), GREY);
    }

    #[test]
    fn every_hue_makes_a_good_highlight() {
        for d in 0..360 {
            let c = lively((d as f32).to_radians());
            let (l, a, b) = lab(c);
            assert!((0.58..0.82).contains(&l), "{d}: {c:?}");
            assert!((a * a + b * b).sqrt() > 0.09, "{d}: {c:?} is dull");
        }
    }

    #[test]
    fn a_kept_colour_is_read_or_left() {
        assert_eq!(read("12 200 7"), Some([12, 200, 7]));
        assert_eq!(read("12 200"), None);
        assert_eq!(read("12 200 700"), None);
        assert_eq!(read(""), None);
    }
}
