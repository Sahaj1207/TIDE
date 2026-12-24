# Mac Dock: research notes

## 0. Measured from a real MacBook Air (recording of 19 December 2026)

These numbers replace the guesses further down wherever they overlap. The recording shows the Dock with auto-hide and magnification both on.

**Quality.** The file is 544 x 352 px, 60 fps with some dropped frames. The window buttons, desktop widgets and Terminal text all put the screen at 1280 x 832 pt, so 1 video px is about 2.35 pt. Sizes are good to about +/-2 pt, times to about +/-20 ms.

### Sizes (Mac points)

| Detail | Mac | TIDE now |
|---|---|---|
| Icon body (the visible rounded square) | 50.5 | 52.5 |
| Centre to centre | 68.5 | 64 |
| Space between two icon bodies | 18 | 11.5 |
| Glass height | 83 | 76 |
| Icon body to the glass's top, bottom and end | 15-16 on every side | 9.75 top and ends |
| Glass corner radius | 23-27 | 26 |
| Extra room a divider takes | about 30 | 16 |
| Divider height | about 60 (0.72 of the glass) | 0.56 of the glass |
| Dot: size, centre above the glass's bottom | about 4, 5.6 | 4, 6 |
| Glass to the bottom of the screen | 0-4 (the video's edge hides it) | 4 |
| Label: height, side padding | 23, 12 | 24, 10 |
| Label shape | capsule with a small tail, about 7 pt, pointing at the icon | rounded rectangle, no tail |

The icon size is this Mac's setting. It may or may not be the factory default, but the proportions hold.

### Magnification

- Best fit: `scale = 1 + (peak - 1) * cos^2(pi/2 * d/R)`, the curve TIDE already uses. d is measured in rest positions.
- **Reach R = 3.5 icons** (TIDE: 2.6). A quarter cosine with R = 2.75 fits almost as well (error 0.0121 against 0.0117), so the shape near the far edge is not certain.
- **Peak 1.20** on this Mac (TIDE: 1.5). This is a user's slider setting, not a rule.
- Icons grow from a fixed bottom edge; the glass keeps its height and only widens.

### Auto-hide (three shows, two hides fitted)

| Moment | Time |
|---|---|
| Pointer touches the bottom edge until the Dock starts to move | about 0.19 s (0.18, 0.19, 0.19) |
| Slide in | about 0.22 s, slowing into place |
| Touch until fully shown | 0.40 s, 0.40 s, 0.41 s |
| Pointer leaves the glass until it starts to hide | none seen (under 30 ms) |
| Slide out | about 0.22 s, starting slowly |

- The curve fits an ease-in-out; other easings fit nearly as well at this quality.
- The Dock slides in **already magnified** under the pointer, and the name label fades in during the slide.
- It also slides out still magnified, with the label fading as it goes.
- The often-quoted 0.5 s delay is not what this Mac does.

### Menu bar

- Its text is centred 13.7 and 14.0 pt from the top in two frames, so the bar is about 28 pt tall. The recording is small (2.7 pt per px), so this could be off by a point or two.
- Found as the rows with the most change from left to right in the top strip, at 2.70 pt per recorded px.

### Not in the recording

Launch and attention bounces, press darkening, magnification easing in on a Dock that is already showing, minimising, the right-click menu, dragging. The `defaults read com.apple.dock` command failed there, so the exact settings are unknown.

---

# Earlier desk research

What is known about the real Mac Dock's sizes, magnification and timing, how sure each fact is, and where TIDE stands. "Unverified" means only community sources say so; it must be measured on a real Mac before TIDE copies it.

## 1. Sizes

| Fact | Value | Confidence | TIDE now |
|---|---|---|---|
| Icon size setting (`tilesize`) | 16–128 pt in System Settings; up to 128 via `defaults` | Good (several guides) | `ICON` 64 |
| Factory default icon size | 48 or 64 pt: sources disagree. Apple's own sample profile uses 40, which is only an example | **Unverified** | 64 |
| Magnified size (`largesize`) | Up to 128 pt in Settings (512 via `defaults`); Apple's sample uses 100 | Range good, default unverified | 1.5 × 64 = 96 |
| Magnification on by default | Off on a new Mac | Good | **On**: mismatch |
| MacBook Air 13" screen | 1470 × 956 pt by default (some M4 reports say 1280 × 832) | Good / mixed | n/a |
| Dock height share of the screen | (tile + margins) ÷ 956 pt; needs the real margins measured | To measure | ~76 ÷ 1086 Mac pt on your screen |

Your screen in Mac points: 1920 × 1200 px ÷ 1.105 px per pt ≈ **1737 × 1086 pt**. That is between a 13" Air (1470 × 956) and a 16" Pro, so a Dock of the same point size takes a slightly smaller share of your screen, as it would on a larger MacBook.

## 2. Magnification

Apple has never published its formula. Every public version is a re-creation:

- **cos² falloff:** `scale(d) = 1 + (peak − 1) · cos²(π/2 · d/R)` for d < R, otherwise 1. It has zero slope at the pointer and at the edge, which makes growth and shrinking smooth. (Used by a KDE Dock project.)
- **Raised cosine:** `(1 + cos(π·d/R)) / 2`, which is the same curve as cos² written differently.
- Others use Gaussian or quadratic curves; these look less like the Mac at the edges.
- Neighbours move outward so the icon under the pointer stays put, and the Dock's background widens every frame to fit.

TIDE today: a bell curve, peak `MAGNIFY` 1.5, reach `REACH` 2.6 icons. **To fit from a real Mac recording:** the exact shape, the reach R in icons, how much the glass widens, and whether the reach grows with the magnified size.

## 3. Auto-hide timing

| Fact | Value | Confidence |
|---|---|---|
| `autohide-delay` (pause before showing) | ~0.5 s commonly quoted | **Unverified** |
| `autohide-time-modifier` (slide speed) | 1.0 = normal; 0 = instant | Good for meaning, base duration unknown |
| Base slide duration | Unknown; must be measured | To measure |

## 4. Still unknown (needs a real Mac)

1. The factory icon size (`defaults read com.apple.dock tilesize` on a fresh account).
2. The gaps: icon to icon, icon to Dock edge, Dock to screen bottom, the divider, the dots.
3. The magnification curve and reach, frame by frame at 60 fps.
4. Times: auto-hide delay and slide, label fade, magnify in and out, launch bounce (height, hops, rhythm).

**Ways to get them:** a recording of a real MacBook Dock (best), or published high-frame-rate videos with a known reference, such as an icon's known size.

## Sources

- https://github.com/cesarconte/kdock (cos² falloff)
- https://miguelbatalha.com/blog/designing-for-the-pointer/ (raised cosine)
- https://albert101255.github.io/albert-macos-dock/ (neighbour displacement)
- https://developer.apple.com/documentation/devicemanagement/dock.md (Dock keys; example values only)
- https://www.intego.com/mac-security-blog/?p=69007 (128 / 512 sizes)
- https://macmost.com/customize-macos-dock-hiding.html (auto-hide keys)
- https://forums.macrumors.com/threads/default-looks-like-screen-resolution-for-m2-air.2360072 (1470 × 956)
