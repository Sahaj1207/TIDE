//! How app icons look in the Dock and in Search: each on the same rounded
//! tile, as on a Mac, in one of four looks (Default, Dark, Clear, Tinted).
//!
//! Windows' icons come in every shape. One that's a filled square already is
//! cut to the tile's shape; any other is set on a tile in a colour of its
//! own. For the other looks the icon is told apart from what's behind it, so
//! that a white sign on blue becomes a blue sign on black, as Apple does it.
//!
//! Plain pixels in, plain pixels out, worked out by the helper (helper.rs).
//! The user's own pictures for single apps are kept here too.

use crate::index::Icon;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

pub const DARK: u8 = 1;
pub const CLEAR: u8 = 2;
pub const TINTED: u8 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Style {
    /// On a Mac's tile. The looks need it.
    pub tile: bool,
    /// `prefs::ICONS`' place, less one.
    pub look: u8,
    /// Tinted icons in the light appearance: white on the colour.
    pub light: bool,
    /// The colour of the Tinted look.
    pub tint: [u8; 3],
}

impl Style {
    /// From the settings: `ICONS`' place, the appearance and the colour.
    pub fn new(icons: u8, dark: bool, tint: [u8; 3]) -> Style {
        let tinted = icons == TINTED + 1;
        Style { tile: icons > 0, look: icons.saturating_sub(1), light: tinted && !dark, tint: if tinted { tint } else { [0; 3] } }
    }

    pub fn plain(&self) -> bool {
        !self.tile
    }

    pub fn bytes(&self) -> [u8; 6] {
        [self.tile as u8, self.look, self.light as u8, self.tint[0], self.tint[1], self.tint[2]]
    }

    pub fn from(b: [u8; 6]) -> Style {
        Style { tile: b[0] == 1, look: b[1], light: b[2] == 1, tint: [b[3], b[4], b[5]] }
    }
}

static NOW: Mutex<Style> = Mutex::new(Style { tile: false, look: 0, light: false, tint: [0, 0, 0] });
/// App -> the picture the user chose for it.
static OWN: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Use this from now on. True if it's another than before.
pub fn use_style(s: Style) -> bool {
    std::mem::replace(&mut *lock(&NOW), s) != s
}

pub fn now() -> Style {
    *lock(&NOW)
}

/// How this icon is to look now. Files, the Recycle Bin and TIDE's own
/// pictures stay as they are.
pub fn of(icon: &Icon) -> Style {
    match app_key(icon) {
        Some(_) => *lock(&NOW),
        None => Style::default(),
    }
}

/// TIDE Settings' icon, `size` px, as icons look now.
pub fn settings_icon(kit: &crate::kit::Kit, size: u32) -> windows::core::Result<Vec<u8>> {
    let look = now();
    let n = if look.plain() { size } else { size.max(128) };
    let bgra = kit.pixels(n, n, |dc| crate::kit::settings_icon(dc, n as f32))?;
    Ok(if look.plain() { bgra } else { apply(&bgra, n, size, look) })
}

/// One of TIDE's own signs as an icon, `size` px, as icons look now.
pub fn sign_icon(kit: &crate::kit::Kit, sign: crate::signs::Sign, size: u32) -> windows::core::Result<Vec<u8>> {
    let look = now();
    let n = if look.plain() { size } else { size.max(128) };
    // The room around it that app icons have.
    let (at, side) = (n as f32 * 0.04, n as f32 * 0.92);
    let bgra = kit.pixels(n, n, |dc| crate::signs::icon(dc, sign, at, at, side))?;
    Ok(if look.plain() { bgra } else { apply(&bgra, n, size, look) })
}

/// What an app's own picture is remembered by, if this is an app's icon.
pub fn app_key(icon: &Icon) -> Option<String> {
    match icon {
        Icon::App(id) => Some(format!("app:{}", id.to_lowercase())),
        Icon::File(p) => {
            let p = p.to_lowercase();
            p.ends_with(".exe").then(|| format!("exe:{p}"))
        }
        _ => None,
    }
}

fn folder() -> PathBuf {
    // The stage keeps nothing of anyone's.
    if crate::on_stage() { std::env::temp_dir().join("tide-stage-icons") } else { crate::index::usage_path().with_file_name("icons") }
}

fn list() -> PathBuf {
    folder().join("icons.tsv")
}

fn own() -> MutexGuard<'static, Option<HashMap<String, String>>> {
    let mut o = lock(&OWN);
    if o.is_none() {
        // The stage shows no one's own pictures.
        let text = if crate::on_stage() { String::new() } else { std::fs::read_to_string(list()).unwrap_or_default() };
        *o = Some(text.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t')).map(|(k, v)| (k.to_string(), v.to_string())).collect());
    }
    o
}

/// The picture the user chose for this app.
pub fn own_picture(icon: &Icon) -> Option<String> {
    let name = own().as_ref()?.get(&app_key(icon)?)?.clone();
    Some(folder().join(name).to_string_lossy().into_owned())
}

/// Use a picture for this app (None: its own icon again). The picture is
/// copied, so the original can go.
pub fn set_own(icon: &Icon, picture: Option<&std::path::Path>) -> std::io::Result<()> {
    let Some(key) = app_key(icon) else { return Ok(()) };
    let mut o = own();
    let Some(all) = o.as_mut() else { return Ok(()) };
    let old = all.remove(&key);
    let mut done = Ok(());
    if let Some(p) = picture {
        let kind = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        // A new name each time, so nothing shows the old one.
        let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let name = format!("{when:x}.{kind}");
        done = std::fs::create_dir_all(folder()).and_then(|_| std::fs::copy(p, folder().join(&name))).map(|_| ());
        match (&done, old.clone()) {
            (Ok(_), _) => {
                all.insert(key, name);
            }
            (Err(_), Some(old)) => {
                all.insert(key, old);
                return done;
            }
            _ => return done,
        }
    }
    if let Some(old) = old {
        let _ = std::fs::remove_file(folder().join(old));
    }
    let mut text = String::from("# TIDE: pictures chosen for apps\n");
    for (k, v) in all.iter() {
        text.push_str(&format!("{k}\t{v}\n"));
    }
    std::fs::create_dir_all(folder())?;
    std::fs::write(list(), text).and(done)
}

type Rgb = [f32; 3];
/// Straight colour and how solid it is, 0 to 1.
type Px = (Rgb, f32);

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn light(c: Rgb) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// How colourful, 0 to 1.
fn vivid(c: Rgb) -> f32 {
    let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    hi - lo
}

fn apart(a: Rgb, b: Rgb) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

const WHITE: Rgb = [1.0; 3];

/// How much of a px at (x, y), from -1 to 1 across the tile, is inside it.
/// `half`: the tile's half size, px.
fn inside(x: f32, y: f32, half: f32) -> f32 {
    // A superellipse of power 5 is the shape of Apple's icons.
    let r = (x.abs().powi(5) + y.abs().powi(5)).powf(0.2);
    ((1.0 - r) * half + 0.5).clamp(0.0, 1.0)
}

struct Picture<'a> {
    bgra: &'a [u8],
    n: usize,
}

impl Picture<'_> {
    /// Premultiplied, 0 to 1.
    fn raw(&self, x: i32, y: i32) -> [f32; 4] {
        if x < 0 || y < 0 || x >= self.n as i32 || y >= self.n as i32 {
            return [0.0; 4];
        }
        let i = (y as usize * self.n + x as usize) * 4;
        let p = &self.bgra[i..i + 4];
        [p[2] as f32 / 255.0, p[1] as f32 / 255.0, p[0] as f32 / 255.0, p[3] as f32 / 255.0]
    }

    /// The colour at a place, smoothly, over `w` px (more than 1 when it's
    /// made smaller).
    fn at(&self, x: f32, y: f32, w: f32) -> Px {
        let steps = (w.ceil() as i32).clamp(1, 6);
        let mut sum = [0.0f32; 4];
        for j in 0..steps {
            for i in 0..steps {
                let off = |k: i32| ((k as f32 + 0.5) / steps as f32 - 0.5) * w.max(1.0) * if steps == 1 { 0.0 } else { 1.0 };
                let (px, py) = (x + off(i) - 0.5, y + off(j) - 0.5);
                let (fx, fy) = (px.floor(), py.floor());
                let (tx, ty) = (px - fx, py - fy);
                let (ix, iy) = (fx as i32, fy as i32);
                let (a, b, c, d) = (self.raw(ix, iy), self.raw(ix + 1, iy), self.raw(ix, iy + 1), self.raw(ix + 1, iy + 1));
                for k in 0..4 {
                    sum[k] += (a[k] * (1.0 - tx) + b[k] * tx) * (1.0 - ty) + (c[k] * (1.0 - tx) + d[k] * tx) * ty;
                }
            }
        }
        let n = (steps * steps) as f32;
        let a = sum[3] / n;
        if a < 0.002 {
            return ([0.0; 3], 0.0);
        }
        ([sum[0] / n / a, sum[1] / n / a, sum[2] / n / a].map(|v| v.clamp(0.0, 1.0)), a.min(1.0))
    }

    /// The part that's drawn: left, top, right, bottom.
    fn drawn(&self) -> Option<(f32, f32, f32, f32)> {
        let n = self.n;
        let (mut l, mut t, mut r, mut b) = (n, n, 0, 0);
        for y in 0..n {
            for x in 0..n {
                if self.bgra[(y * n + x) * 4 + 3] > 40 {
                    (l, r, t, b) = (l.min(x), r.max(x + 1), t.min(y), b.max(y + 1));
                }
            }
        }
        (r > l && b > t).then_some((l as f32, t as f32, r as f32, b as f32))
    }
}

/// A colour that changes evenly across the tile.
struct Even {
    middle: Rgb,
    across: Rgb,
    down: Rgb,
    /// How far the samples are from it.
    off: f32,
}

impl Even {
    fn at(&self, x: f32, y: f32) -> Rgb {
        [0, 1, 2].map(|k| (self.middle[k] + self.across[k] * x + self.down[k] * y).clamp(0.0, 1.0))
    }

    /// Fitted to what's along the tile's edge.
    fn fit(samples: &[(f32, f32, Rgb)]) -> Even {
        let mut e = Even { middle: [0.0; 3], across: [0.0; 3], down: [0.0; 3], off: 1.0 };
        let n = samples.len() as f32;
        if n == 0.0 {
            return e;
        }
        // The samples lie evenly round the middle, so each part stands alone.
        let (xx, yy) = samples.iter().fold((1e-6, 1e-6), |s, p| (s.0 + p.0 * p.0, s.1 + p.1 * p.1));
        for k in 0..3 {
            e.middle[k] = samples.iter().map(|p| p.2[k]).sum::<f32>() / n;
            e.across[k] = samples.iter().map(|p| p.0 * p.2[k]).sum::<f32>() / xx;
            e.down[k] = samples.iter().map(|p| p.1 * p.2[k]).sum::<f32>() / yy;
        }
        let mut far: Vec<f32> = samples.iter().map(|p| apart(e.at(p.0, p.1), p.2)).collect();
        far.sort_by(f32::total_cmp);
        // A sign that touches the edge here and there doesn't count.
        e.off = far[(far.len() * 3 / 4).min(far.len() - 1)];
        e
    }
}

/// What an icon is made of.
struct Parts {
    /// Where the icon's middle is and px of it per tile half.
    middle: (f32, f32),
    per_half: f32,
    /// What's behind the sign, if the icon has a tile of its own.
    behind: Option<Even>,
    /// Its own tile, but a picture through and through.
    whole: bool,
    /// Its main colour, and how light it is altogether.
    main: Rgb,
    mean: f32,
    /// The sign's darkest and lightest.
    dim: f32,
    bright: f32,
}

/// Is it a filled square already? Else how it's to sit on a tile.
fn look_at(p: &Picture) -> Option<Parts> {
    let (l, t, r, b) = p.drawn()?;
    let (w, h) = (r - l, b - t);
    let middle = ((l + r) / 2.0, (t + b) / 2.0);
    let square = (w / h).max(h / w) < 1.07;
    let half = w.max(h) / 2.0;
    let (mut solid, mut all) = (0, 0);
    const N: i32 = 24;
    for j in -N..=N {
        for i in -N..=N {
            let (x, y) = (i as f32 / N as f32, j as f32 / N as f32);
            // A little less than the tile, as others' corners are rounder.
            if inside(x / 0.93, y / 0.93, 1000.0) > 0.5 {
                all += 1;
                solid += (p.at(middle.0 + x * half, middle.1 + y * half, 1.0).1 > 0.9) as i32;
            }
        }
    }
    // Two pictures over each other leave gaps by the corners.
    let corners = [(-0.74, -0.74), (0.74, -0.74), (-0.74, 0.74), (0.74, 0.74)].iter().all(|(x, y)| p.at(middle.0 + x * half, middle.1 + y * half, 1.0).1 > 0.9);
    let own_tile = square && corners && solid as f32 >= all as f32 * 0.965;

    let edge: Vec<(f32, f32, Rgb)> = (0..64)
        .filter_map(|k| {
            let a = k as f32 / 64.0 * std::f32::consts::TAU;
            let (c, s) = (a.cos(), a.sin());
            // Along the tile's outline, a little inside.
            let d = 0.86 / (c.abs().powi(5) + s.abs().powi(5)).powf(0.2);
            let (x, y) = (c * d, s * d);
            let (col, a) = p.at(middle.0 + x * half, middle.1 + y * half, 1.5);
            (a > 0.9).then_some((x, y, col))
        })
        .collect();
    let even = own_tile.then(|| Even::fit(&edge)).filter(|e| e.off < 0.10);

    // Colours by hue, the more colourful the more they count.
    let mut hues = [(0.0f32, [0.0f32; 3]); 24];
    let (mut sum, mut weight) = (0.0, 0.0);
    let mut lights = Vec::new();
    for j in -N..=N {
        for i in -N..=N {
            let (x, y) = (i as f32 / N as f32, j as f32 / N as f32);
            let (c, a) = p.at(middle.0 + x * half, middle.1 + y * half, 1.0);
            if a < 0.3 {
                continue;
            }
            sum += light(c) * a;
            weight += a;
            let sign = even.as_ref().map_or(a, |e| over(c, e.at(x, y)).1);
            if sign > 0.6 {
                lights.push(light(c));
            }
            let v = vivid(c);
            if v > 0.12 {
                let hue = hue_of(c);
                let slot = &mut hues[((hue * 24.0) as usize).min(23)];
                slot.0 += v * a;
                (0..3).for_each(|k| slot.1[k] += c[k] * v * a);
            }
        }
    }
    let best = hues.iter().max_by(|a, b| a.0.total_cmp(&b.0)).filter(|b| b.0 > weight * 0.02);
    let main = best.map_or([0.5; 3], |b| b.1.map(|v| v / b.0));
    lights.sort_by(f32::total_cmp);
    let part = |q: f32| lights.get(((lights.len() as f32 * q) as usize).min(lights.len().saturating_sub(1))).copied().unwrap_or(1.0);
    let whole = own_tile && even.is_none();
    // Round and square icons may be bigger on the tile than long ones.
    let fill = if own_tile { 1.0 } else { 0.74 };
    Some(Parts { middle, per_half: half / fill, behind: even, whole, main, mean: if weight > 0.0 { sum / weight } else { 0.5 }, dim: part(0.05), bright: part(0.95) })
}

fn hue_of(c: Rgb) -> f32 {
    let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let d = (hi - lo).max(1e-5);
    let h = if hi == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if hi == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    (h / 6.0).clamp(0.0, 0.9999)
}

/// What lies over `behind` to make `c`: its colour, and how solid it is.
fn over(c: Rgb, behind: Rgb) -> Px {
    let a = ((apart(c, behind) - 0.05) / 0.30).clamp(0.0, 1.0);
    if a < 0.01 {
        return (c, 0.0);
    }
    ([0, 1, 2].map(|k| ((c[k] - behind[k] * (1.0 - a)) / a).clamp(0.0, 1.0)), a)
}

/// A colour made strong enough to be seen on black.
fn glowing(c: Rgb) -> Rgb {
    let hi = c[0].max(c[1]).max(c[2]).max(0.05);
    let c = c.map(|v| v / hi);
    let l = light(c);
    if l < 0.45 { mix(c, WHITE, (0.45 - l) * 0.9) } else { c }
}

/// The icon as `s` has it: `n` x `n` px in and `out` x `out` px back, both
/// premultiplied BGRA.
pub fn apply(bgra: &[u8], n: u32, out: u32, s: Style) -> Vec<u8> {
    let p = Picture { bgra, n: n as usize };
    let size = out as usize;
    let mut done = vec![0u8; size * size * 4];
    let Some(parts) = look_at(&p) else { return done };
    let half = size as f32 / 2.0;
    let per_px = parts.per_half / half;
    let tint = s.tint.map(|v| v as f32 / 255.0);
    let span = parts.bright - parts.dim;
    // A sign's own shades, brightest at 1; a plain one is all bright.
    let shade = |c: Rgb| if span < 0.18 { 1.0 } else { ((light(c) - parts.dim) / span).clamp(0.0, 1.0) };
    let grey = vivid(parts.main) < 0.12;
    for j in 0..size {
        for i in 0..size {
            let (x, y) = ((i as f32 + 0.5) / half - 1.0, (j as f32 + 0.5) / half - 1.0);
            let cover = inside(x, y, half);
            if cover <= 0.0 {
                continue;
            }
            let (c, a) = p.at(parts.middle.0 + x * parts.per_half, parts.middle.1 + y * parts.per_half, per_px);
            let down = (y + 1.0) / 2.0;
            // The sign and what's behind it, in the icon's own colours.
            let ((sign, solid), own) = match &parts.behind {
                Some(e) => {
                    let back = e.at(x, y);
                    // Rounder corners than the tile's are filled up.
                    let c = mix(back, c, a);
                    (over(c, back), back)
                }
                None if parts.whole => ((c, a), parts.main),
                None => ((c, a), parts.main),
            };
            let night = mix([0.215, 0.215, 0.235], [0.075, 0.075, 0.085], down);
            let (mut colour, mut alpha) = match s.look {
                DARK => {
                    let ink = if parts.whole {
                        sign.map(|v| v * 0.74)
                    } else if parts.behind.is_some() && light(sign) > 0.8 && vivid(sign) < 0.2 && vivid(own) > 0.2 {
                        // White on a colour: the colour on black.
                        glowing(own)
                    } else if parts.bright < 0.42 && vivid(sign) < 0.25 {
                        // All of it dark: light on black.
                        mix([0.93; 3], sign, light(sign))
                    } else if light(sign) < 0.34 {
                        // Its darker parts stay apart from the tile.
                        mix(sign, [0.5, 0.5, 0.53], 0.22)
                    } else {
                        sign
                    };
                    (mix(night, ink, solid), 1.0)
                }
                TINTED if s.light => {
                    let back = mix(mix(tint, WHITE, 0.16), tint.map(|v| v * 0.88), down);
                    (mix(back, WHITE, solid * (0.30 + 0.70 * shade(sign))), 1.0)
                }
                TINTED => {
                    let ink = tint.map(|v| v * (0.30 + 0.70 * shade(sign)));
                    let ink = mix(ink, WHITE, ((shade(sign) - 0.6) / 0.4).clamp(0.0, 1.0) * 0.16);
                    (mix(night, ink, solid), 1.0)
                }
                CLEAR => {
                    // Glass, and the sign in white.
                    let glass = 0.30 - 0.12 * down;
                    let ink = solid * if parts.whole { 0.25 + 0.70 * shade(sign) } else { 0.45 + 0.52 * shade(sign) };
                    (WHITE, glass + (1.0 - glass) * ink)
                }
                _ => match &parts.behind {
                    Some(e) => (mix(e.at(x, y), c, a), 1.0),
                    None if parts.whole => (mix(parts.main, c, a), 1.0),
                    None => {
                        let back = if parts.mean > 0.80 {
                            // A light sign needs something darker.
                            let deep = if grey { [0.30, 0.31, 0.34] } else { mix(parts.main.map(|v| v * 0.55), [0.2; 3], 0.25) };
                            mix(deep, deep.map(|v| v * 0.62), down)
                        } else if grey {
                            mix(WHITE, [0.90, 0.90, 0.92], down)
                        } else {
                            mix(mix(WHITE, parts.main, 0.03), mix(WHITE, parts.main, 0.20), down)
                        };
                        (mix(back, c, a), 1.0)
                    }
                },
            };
            // The light along its edge, strongest at the top.
            let rim = 1.0 - inside(x, y, half - 0.0).min(((1.0 - (x.abs().powi(5) + y.abs().powi(5)).powf(0.2)) * half - 0.4 - half * 0.008).clamp(0.0, 1.0));
            if rim > 0.0 {
                let shine = match s.look {
                    CLEAR => 0.75 - 0.45 * down,
                    DARK | TINTED => 0.24 - 0.14 * down,
                    _ => 0.30 - 0.22 * down,
                };
                if s.look == CLEAR {
                    alpha += (1.0 - alpha) * shine * rim;
                } else {
                    colour = mix(colour, WHITE, shine * rim);
                }
                if s.look == 0 && light(colour) > 0.86 {
                    // White on white would have no edge.
                    colour = mix(colour, [0.45, 0.45, 0.5], 0.20 * rim);
                }
            }
            alpha *= cover;
            let to = (j * size + i) * 4;
            for (k, v) in [colour[2], colour[1], colour[0]].into_iter().enumerate() {
                done[to + k] = (v.clamp(0.0, 1.0) * alpha * 255.0 + 0.5) as u8;
            }
            done[to + 3] = (alpha * 255.0 + 0.5) as u8;
        }
    }
    done
}

/// The same picture at another size.
pub fn smaller(bgra: &[u8], n: u32, out: u32) -> Vec<u8> {
    let p = Picture { bgra, n: n as usize };
    let k = n as f32 / out as f32;
    let mut done = Vec::with_capacity((out * out * 4) as usize);
    for j in 0..out {
        for i in 0..out {
            let (c, a) = p.at((i as f32 + 0.5) * k, (j as f32 + 0.5) * k, k);
            done.extend([c[2] * a, c[1] * a, c[0] * a, a].map(|v| (v * 255.0 + 0.5) as u8));
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 128;

    fn draw(f: impl Fn(f32, f32) -> Option<[u8; 3]>) -> Vec<u8> {
        let mut out = vec![0u8; N * N * 4];
        for y in 0..N {
            for x in 0..N {
                let at = |v: usize| (v as f32 + 0.5) / N as f32 * 2.0 - 1.0;
                if let Some([r, g, b]) = f(at(x), at(y)) {
                    out[(y * N + x) * 4..][..4].copy_from_slice(&[b, g, r, 255]);
                }
            }
        }
        out
    }

    fn px(v: &[u8], x: f32, y: f32) -> [u8; 4] {
        let at = |v: f32| ((v + 1.0) / 2.0 * N as f32) as usize;
        let i = (at(y) * N + at(x)) * 4;
        [v[i + 2], v[i + 1], v[i], v[i + 3]]
    }

    fn styled(p: &[u8], look: u8) -> Vec<u8> {
        apply(p, N as u32, N as u32, Style { tile: true, look, light: false, tint: [255, 60, 60] })
    }

    /// A blue square with a white dot in the middle.
    fn sign() -> Vec<u8> {
        draw(|x, y| Some(if x.hypot(y) < 0.4 { [255, 255, 255] } else { [20, 90, 230] }))
    }

    /// A red ring with nothing round it.
    fn ring() -> Vec<u8> {
        draw(|x, y| (0.5..0.95).contains(&x.hypot(y)).then_some([220, 30, 40]))
    }

    #[test]
    fn a_square_icon_is_cut_to_the_tile_and_keeps_its_colours() {
        let o = styled(&sign(), 0);
        assert_eq!(px(&o, -0.99, -0.99)[3], 0, "the corner is cut");
        assert_eq!(px(&o, 0.0, 0.0), [255, 255, 255, 255]);
        let [r, g, b, a] = px(&o, 0.0, 0.7);
        assert!(r < 40 && (80..100).contains(&g) && b > 220 && a == 255, "{r} {g} {b} {a}");
    }

    #[test]
    fn any_other_gets_a_tile_in_a_colour_of_its_own() {
        let o = styled(&ring(), 0);
        let [r, g, b, a] = px(&o, 0.0, 0.88);
        assert!(a == 255 && r > g && g.abs_diff(b) < 25 && g > 180, "light red below: {r} {g} {b}");
        let [r, g, _, _] = px(&o, 0.0, 0.5);
        assert!(r > 200 && g < 60, "the ring, smaller: {r} {g}");
        // One that's nearly white isn't set on white.
        let o = styled(&draw(|x, y| (x.hypot(y) < 0.9).then_some([250, 250, 250])), 0);
        assert!(px(&o, 0.0, 0.85)[0] < 140);
    }

    #[test]
    fn dark_turns_a_white_sign_on_blue_into_a_blue_one_on_black() {
        let o = styled(&sign(), DARK);
        let [r, g, b, _] = px(&o, 0.0, 0.0);
        assert!(b > 230 && b > r + 60 && b > g + 30, "{r} {g} {b}");
        assert!(px(&o, 0.0, 0.7).iter().take(3).all(|v| *v < 60));
    }

    #[test]
    fn tinted_is_all_one_colour_and_clear_lets_through() {
        let o = styled(&ring(), TINTED);
        let [r, g, b, _] = px(&o, 0.0, 0.5);
        assert!(r > 200 && g < 120 && b < 120, "{r} {g} {b}");
        let o = apply(&ring(), N as u32, N as u32, Style { tile: true, look: TINTED, light: true, tint: [255, 60, 60] });
        assert!(px(&o, 0.0, 0.5)[1] > 220, "white on the colour when it's light");
        let [r, g, _, _] = px(&o, 0.0, 0.88);
        assert!(r > 200 && g < 110, "{r} {g}");
        let o = styled(&sign(), CLEAR);
        assert!(px(&o, 0.0, 0.0)[3] > 235);
        assert!((30..90).contains(&px(&o, 0.0, 0.7)[3]));
        for p in o.chunks_exact(4) {
            assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3], "premultiplied");
        }
    }

    #[test]
    fn small_and_big_agree_and_nothing_stays_nothing() {
        let s = Style { tile: true, look: 0, light: false, tint: [0; 3] };
        let small = apply(&sign(), N as u32, 40, s);
        assert_eq!(small.len(), 40 * 40 * 4);
        assert_eq!(small[(20 * 40 + 20) * 4 + 3], 255);
        assert!(apply(&vec![0u8; N * N * 4], N as u32, 40, s).iter().all(|v| *v == 0));
    }

    #[test]
    fn only_apps_are_styled() {
        assert_eq!(app_key(&Icon::App("Some.App!X".into())).as_deref(), Some("app:some.app!x"));
        assert_eq!(app_key(&Icon::File("C:\\A\\B.EXE".into())).as_deref(), Some("exe:c:\\a\\b.exe"));
        assert_eq!(app_key(&Icon::File("C:\\letter.pdf".into())), None);
        assert_eq!(app_key(&Icon::Item("::{645FF040}".into())), None);
        let s = Style { tile: true, look: 3, light: true, tint: [1, 2, 3] };
        assert_eq!(Style::from(s.bytes()), s);
    }

    /// `cargo test -- --ignored pictures_of_styles`: Windows' own apps in
    /// every look, in target/pictures.
    #[test]
    #[ignore]
    fn pictures_of_styles() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        const APPS: [&str; 12] = [
            "Microsoft.Windows.Explorer", "MSEdge", "Microsoft.WindowsStore_8wekyb3d8bbwe!App", crate::index::SETTINGS_APP, crate::index::CALCULATOR_APP, "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App",
            "Microsoft.Paint_8wekyb3d8bbwe!App", "Microsoft.Windows.Photos_8wekyb3d8bbwe!App", "Microsoft.WindowsAlarms_8wekyb3d8bbwe!App", "Microsoft.ScreenSketch_8wekyb3d8bbwe!App", "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", "Microsoft.WindowsCamera_8wekyb3d8bbwe!App",
        ];
        const SIZE: usize = 128;
        const GAP: usize = 16;
        let (w, h) = (APPS.len() * (SIZE + GAP) + GAP, 6 * (SIZE + GAP) + GAP);
        let mut sheet = vec![0u8; w * h * 3];
        for (i, p) in sheet.chunks_exact_mut(3).enumerate() {
            let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
            p.copy_from_slice(&[(90.0 + 90.0 * x) as u8, (110.0 + 60.0 * y) as u8, (170.0 - 70.0 * x) as u8]);
        }
        for (col, app) in APPS.iter().enumerate() {
            let Some(px) = crate::index::load_icon(&Icon::App(app.to_string()), SIZE as u32) else { continue };
            for row in 0..6 {
                let t = std::time::Instant::now();
                let p = if row == 0 { px.clone() } else { apply(&px, SIZE as u32, SIZE as u32, Style { tile: true, look: (row as u8 - 1).min(TINTED), light: row == 5, tint: if row == 5 { [255, 45, 100] } else { [255, 159, 10] } }) };
                if col == 0 {
                    println!("look {row}: {:.1} ms", t.elapsed().as_secs_f32() * 1000.0);
                }
                for y in 0..SIZE {
                    for x in 0..SIZE {
                        let s = &p[(y * SIZE + x) * 4..][..4];
                        let d = &mut sheet[((GAP + row * (SIZE + GAP) + y) * w + GAP + col * (SIZE + GAP) + x) * 3..][..3];
                        for k in 0..3 {
                            d[k] = (s[2 - k] as u32 + d[k] as u32 * (255 - s[3] as u32) / 255).min(255) as u8;
                        }
                    }
                }
            }
        }
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/pictures");
        let _ = std::fs::create_dir_all(&folder);
        let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
        out.extend(sheet);
        std::fs::write(folder.join("styles.ppm"), out).unwrap();
    }
}
