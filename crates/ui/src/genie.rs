//! The macOS Genie minimize and restore, measured frame by frame from 60 fps
//! recordings (`out/ref/TAHOE-GENIE.md`): the window keeps its height and
//! slides down rigidly, while every screen row is squeezed horizontally into a
//! funnel that bends from the window's sides to the Dock icon along a cosine
//! S-curve over screen y. Rows are never compressed vertically, so the window
//! pours through the funnel and disappears behind the Dock bar.
//!
//! Pure and platform independent: the host captures the window once and asks
//! for one frame per display refresh. Buffers hold premultiplied pixels of 4
//! bytes in any channel order (pixels are only resampled and blended).

use std::f32::consts::PI;
use std::time::{Duration, Instant};

use crate::{WinRect, launch::Anchor};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Minimize,
    Restore,
}

/// Where a window goes, in screen px.
#[derive(Clone, Copy, Debug)]
pub struct Path {
    /// The window's visible frame at rest.
    pub win: Rect,
    /// The Dock icon's visible art; the funnel ends on its centre and width.
    pub icon: Rect,
    /// Rows from here down are behind the Dock bar (the screen bottom when the Dock is hidden).
    pub clip: f32,
    pub screen_h: f32,
    pub dock_visible: bool,
    /// Display scale, for the shadow.
    pub scale: f32,
}

// Minimize timeline in seconds from the first bend. macOS 26 (YG, 30 fps):
// the sides bend in 0.231 s and the top edge slides from 0.136 s for 0.396 s
// (smoothstep fits, rms 0.012 and 13 px). macOS 13 at 60 fps (MZ) has the same
// shape a little faster (0.209 / 0.067 / 0.422 s). Once bent, the funnel's
// neck widens from 0.39 to 0.95 of the icon width over 0.197 s (MZ).
const BEND_S: f32 = 0.231;
const SLIDE_AT_S: f32 = 0.136;
const SLIDE_S: f32 = 0.396;
const NECK_AT_S: f32 = BEND_S;
const NECK_S: f32 = 0.197;
const NECK_FROM: f32 = 0.39;
const NECK_TO: f32 = 0.95;
/// Restore is not the exact reverse: the bend is still half there when the top
/// edge arrives and relaxes about 3 frames later (MZ restore frames 113-125).
const RELAX_S: f32 = 0.18;
/// The S-curve ends this far above the Dock bar (Tahoe minimize 13 px, Ventura
/// restore 30 px) or this far below a hidden Dock's screen bottom (6 px).
const Y1_MINIMIZE: f32 = 13.0;
const Y1_RESTORE: f32 = 30.0;
const Y1_HIDDEN: f32 = 6.0;
/// The top edge ends 2 px below the screen bottom.
const END_BELOW: f32 = 2.0;
/// Shadow along the warped silhouette: wallpaper darkened by 0.159 / 0.146 /
/// 0.108 at 3 / 8 / 15 px from the edge, gone once the window is ~160 px wide.
const SHADOW_A: f32 = 0.17;
const SHADOW_SIGMA: f32 = 22.0;
const SHADOW_REACH: f32 = 40.0;
const SHADOW_TOP: f32 = 0.5;

pub fn duration(dir: Dir) -> f32 {
    match dir {
        Dir::Minimize => SLIDE_AT_S + SLIDE_S,
        Dir::Restore => SLIDE_S + RELAX_S / 2.0,
    }
}

fn smooth(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

fn cos_s(u: f32) -> f32 {
    0.5 - 0.5 * (PI * u.clamp(0.0, 1.0)).cos()
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The shape parameters at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// Bend amount, 0 (rectangle) to 1 (full funnel).
    pub k: f32,
    /// Screen y of the window's top edge.
    pub top: f32,
    /// Width of the funnel below the S-curve.
    pub neck: f32,
    /// Screen y where the S-curve reaches the neck.
    pub y1: f32,
}

pub fn frame(p: &Path, dir: Dir, t: f32) -> Frame {
    let (k, slide, neck_u) = match dir {
        Dir::Minimize => (smooth(t / BEND_S), smooth((t - SLIDE_AT_S) / SLIDE_S), (t - NECK_AT_S) / NECK_S),
        Dir::Restore => (
            1.0 - smooth((t - (SLIDE_S - RELAX_S / 2.0)) / RELAX_S),
            smooth((SLIDE_S - t) / SLIDE_S),
            // The neck replays the minimize backwards, slide aligned to slide.
            (duration(Dir::Minimize) - t - NECK_AT_S) / NECK_S,
        ),
    };
    let y1 = if p.dock_visible {
        p.clip - if dir == Dir::Minimize { Y1_MINIMIZE } else { Y1_RESTORE }
    } else {
        p.screen_h + Y1_HIDDEN
    };
    Frame {
        k,
        top: lerp(p.win.y, p.screen_h + END_BELOW, slide),
        neck: p.icon.w * lerp(NECK_FROM, NECK_TO, neck_u.clamp(0.0, 1.0)),
        y1,
    }
}

/// Left and right edge of the funnel at screen y.
pub fn span(p: &Path, f: &Frame, y: f32) -> (f32, f32) {
    let g = cos_s((y - p.win.y) / (f.y1 - p.win.y).max(1.0)) * f.k;
    let cx = p.icon.x + p.icon.w / 2.0;
    (lerp(p.win.x, cx - f.neck / 2.0, g), lerp(p.win.x + p.win.w, cx + f.neck / 2.0, g))
}

/// Whether any of the window is still above the Dock bar.
pub fn visible(p: &Path, f: &Frame) -> bool {
    f.top < p.clip
}

/// The Finder's shorter, reversible Genie. It shares the measured strip
/// renderer, but uses one curve for both directions and starts *at* the Dock
/// lip (no travel hidden below it). The system/window-capture path is unchanged.
#[derive(Clone, Copy)]
pub struct OwnPath {
    path: Path,
    surface: WinRect,
    /// The maximized client can extend below the top of the Dock. At rest
    /// retain that strip underneath the real Dock; it enters the throat
    /// continuously instead of disappearing on the first frame.
    rest_clip: f32,
}

impl OwnPath {
    /// A normal window can use the existing bounded software path.
    pub fn new(win: WinRect, monitor: WinRect, dock: Anchor, scale: f32, reduce_motion: bool) -> Option<Self> {
        Self::bounded(win, monitor, dock, scale, reduce_motion, false, false)
    }

    /// The large-window path uses measured physical client pixels, not
    /// workspace coordinates or a stretched normal-sized snapshot.
    /// The host must place the cover *under* the Dock before allowing overlap.
    pub fn maximized(win: WinRect, monitor: WinRect, dock: Anchor, scale: f32, below_dock: bool) -> Option<Self> {
        Self::bounded(win, monitor, dock, scale, false, true, below_dock)
    }

    fn bounded(
        win: WinRect, monitor: WinRect, dock: Anchor, scale: f32,
        reduce_motion: bool, large: bool, below_dock: bool,
    ) -> Option<Self> {
        let (mx, my, mw, mh) = (monitor.x as i64, monitor.y as i64, monitor.w as i64, monitor.h as i64);
        let (x, y, w, h) = (win.x as i64, win.y as i64, win.w as i64, win.h as i64);
        let (ax, ay, width, clip) = (dock.center.x as i64, dock.center.y as i64, dock.width as i64, dock.clip as i64);
        let (right, bottom) = (mx + mw, my + mh);
        let dock_zone = (180.0 * scale) as i64;
        let half = (width + 1) / 2;
        // Never allocate/warp a 4K frame on the Finder's UI thread. The
        // regular path keeps its old limit and a large maximized frame has
        // its own pixel budget and lower frame cap. Slow PCs can opt out at
        // runtime before or during the checked handoff.
        let (source_cap, surface_cap) = if large {
            (if wide_sampler_available() { 3_686_400 } else { 2_073_600 }, 3_932_160)
        } else {
            (1_260_000, 2_400_000)
        };
        let rest_clip = (y + h).max(clip);
        if reduce_motion || !(0.75..=4.0).contains(&scale) || !(8..=512).contains(&width)
            || !(1..=8192).contains(&mw) || !(1..=8192).contains(&mh)
            || [mx, my, right, bottom].into_iter().any(|c| c.abs() > (1 << 20))
            || w < 64 || h < 64 || w * h > source_cap
            || x < mx || x + w > right || y < my || y >= clip || rest_clip > bottom
            || (y + h > clip && !below_dock)
            || ax - width / 2 < mx || ax + half > right
            || !(bottom - dock_zone..bottom).contains(&ay) || clip < bottom - dock_zone
            || (ay - clip).abs() > (100.0 * scale) as i64
        {
            return None;
        }
        let margin = (SHADOW_REACH * scale).ceil() as i64;
        let left = (x.min(ax - half) - margin).max(mx);
        let right = ((x + w).max(ax + half) + margin).min(right);
        let top = if large { y } else { (y - margin).max(my) };
        if (right - left) * (rest_clip - top) > surface_cap {
            return None;
        }
        let surface = WinRect { x: left.try_into().ok()?, y: top.try_into().ok()?, w: (right - left) as i32, h: (rest_clip - top) as i32 };
        let path = Path {
            win: Rect { x: win.x as f32, y: win.y as f32, w: win.w as f32, h: win.h as f32 },
            icon: Rect { x: ax as f32 - width as f32 * 0.5, y: ay as f32 - width as f32 * 0.5, w: width as f32, h: width as f32 },
            clip: dock.clip as f32,
            screen_h: bottom as f32,
            dock_visible: true,
            scale,
        };
        Some(Self { path, surface, rest_clip: rest_clip as f32 })
    }

    fn path_for(self, phase: f32) -> Path {
        let t = smooth(phase / 0.36);
        Path { clip: lerp(self.rest_clip, self.path.clip, t), ..self.path }
    }

    pub fn surface(self) -> WinRect {
        self.surface
    }

    pub fn window_size(self) -> (usize, usize) {
        (self.path.win.w as usize, self.path.win.h as usize)
    }

    pub fn frame(self, phase: f32) -> Frame {
        let p = phase.clamp(0.0, 1.0);
        Frame {
            k: smooth(p / 0.50),
            top: lerp(self.path.win.y, self.path.clip, smooth((p - 0.09) / 0.91)),
            neck: self.path.icon.w * lerp(0.46, 0.93, smooth((p - 0.28) / 0.72)),
            y1: self.path.clip - 12.0 * self.path.scale,
        }
    }

    /// At phase 0 the interior is pixel-identical to the window. At phase 1
    /// not even a shadow pixel leaks across the Dock lip.
    pub fn draw(self, src: &Snapshot, phase: f32, dst: &mut Dst) -> Bounds {
        let f = self.frame(phase);
        let p = self.path_for(phase);
        if !visible(&p, &f) { return Bounds::default() }
        draw_inner::<false>(src, &p, &f, dst, true)
    }

    /// Renders the next frame in a transparent overlay. The buffer must
    /// start at zero on its first use, then `previous` is exactly the last
    /// result. No other writer may draw into this buffer. Every write is
    /// either a shadow, a window pixel or edge coverage, never both.
    pub fn draw_layer(self, src: &Snapshot, phase: f32, dst: &mut Dst, previous: Bounds) -> Bounds {
        clear(dst, previous);
        let f = self.frame(phase);
        let p = self.path_for(phase);
        if !visible(&p, &f) { return Bounds::default() }
        draw_inner::<true>(src, &p, &f, dst, true)
    }
}

pub const OWN_DURATION: Duration = Duration::from_millis(350);

/// Use a whole number of compositor refreshes per raster, at most 75 updates
/// per second. E.g. 120 Hz → 60 and 144 Hz → 72, not alternating vblanks.
pub fn own_frame_interval(hz: f64) -> Duration {
    cover_frame_interval(hz, false)
}

/// Larger covers leave more room for the DWM upload, without alternating
/// between vblanks at 120 Hz or 144 Hz.
pub fn cover_frame_interval(hz: f64, large: bool) -> Duration {
    let hz = if (24.0..=360.0).contains(&hz) { hz } else { 60.0 };
    let cap = if large { 60.0 } else { 75.0 };
    // A reported 60.01 or 120.01 Hz is the same divisor class as 60/120,
    // not a reason to double/third the presentation interval.
    Duration::from_secs_f64((hz / cap - 0.002).ceil().max(1.0) / hz)
}

/// A missed frame can be a one-off scheduler delay. Repeated pressure means
/// show the real window now rather than playing the remainder in slow bursts.
pub struct OwnBudget {
    interval: Duration,
    pressure: u8,
}

impl OwnBudget {
    pub fn new(interval: Duration) -> Self {
        Self { interval, pressure: 0 }
    }

    pub fn observe(&mut self, gap: Duration, work: Duration) -> bool {
        let late = gap > self.interval.mul_f32(2.25) || work > self.interval.mul_f32(0.90);
        self.pressure = if late { self.pressure.saturating_add(1) } else { self.pressure.saturating_sub(1) };
        self.pressure < 2
    }
}

/// A monotonic, time-based playhead. Reversing from the last *presented*
/// phase preserves geometry even when the renderer missed one or more ticks.
pub struct OwnClock {
    since: Instant,
    start: f32,
    dir: Dir,
}

impl OwnClock {
    pub fn new(now: Instant, dir: Dir) -> Self {
        let start = if dir == Dir::Restore { 1.0 } else { 0.0 };
        Self { since: now, start, dir }
    }

    pub fn retarget(&mut self, now: Instant, presented: f32, dir: Dir) {
        if self.dir != dir {
            *self = Self { since: now, start: presented.clamp(0.0, 1.0), dir };
        }
    }

    pub fn dir(&self) -> Dir {
        self.dir
    }

    pub fn frame(&self, now: Instant) -> (f32, bool) {
        let u = now.saturating_duration_since(self.since).as_secs_f32() / OWN_DURATION.as_secs_f32();
        let p = (if self.dir == Dir::Minimize { self.start + u } else { self.start - u }).clamp(0.0, 1.0);
        (p, if self.dir == Dir::Minimize { p >= 1.0 } else { p <= 0.0 })
    }
}

/// A captured window with horizontal mip levels (each half the width of the
/// one before), so a row squeezed many times over is sampled from a
/// prefiltered copy at constant cost per output pixel.
pub struct Snapshot {
    pub w: usize,
    pub h: usize,
    levels: Vec<(usize, Vec<u8>)>,
    /// Rows without transparent pixels, copied without blending.
    opaque: Vec<bool>,
}

impl Snapshot {
    /// `px`: `w * h` premultiplied 4-byte pixels. Only the full resolution
    /// exists until `build_levels`, so the first, unsqueezed frame can go on
    /// screen without waiting for the rest.
    pub fn new(px: Vec<u8>, w: usize, h: usize) -> Snapshot {
        assert_eq!(px.len(), w * h * 4, "snapshot size");
        let opaque = px.chunks_exact(w.max(1) * 4).map(|r| r.chunks_exact(4).all(|p| p[3] == 255)).collect();
        Snapshot { w, h, levels: vec![(w, px)], opaque }
    }

    /// Finder's client pixels never carry transparency until we cut their
    /// corners. Pack the BGRA and classify the few affected rows without a
    /// second full-size alpha scan on the click-to-first-frame path.
    pub fn from_finder_bgra(pixels: &[u32], w: usize, h: usize, radius: f32) -> Self {
        Self::from_finder_region(pixels, (w, h), (0, 0), (w, h), radius).expect("Finder snapshot size")
    }

    /// Trim only physically off-monitor pixels, using the original client
    /// row stride. This preserves the right/bottom pixels and DPI exactly.
    pub fn from_finder_region(
        pixels: &[u32], (stride, rows): (usize, usize), (x, y): (usize, usize),
        (w, h): (usize, usize), radius: f32,
    ) -> Option<Self> {
        let bottom = y.checked_add(h)?;
        let right = x.checked_add(w)?;
        if w == 0 || h == 0 || pixels.len() != stride.checked_mul(rows)? || right > stride || bottom > rows {
            return None;
        }
        let mut px = Vec::with_capacity(w.checked_mul(h)?.checked_mul(4)?);
        for row in pixels.chunks_exact(stride).skip(y).take(h) {
            px.extend(row[x..right].iter().flat_map(|&p| (p | 0xff00_0000).to_le_bytes()));
        }
        round_corners(&mut px, w, h, radius);
        let ri = radius.ceil() as usize;
        let mut opaque = vec![true; h];
        if radius > 0.0 && ri.saturating_mul(2) <= w.min(h) {
            for y in (0..ri).chain(h - ri..h) {
                let row = &px[y * w * 4..(y + 1) * w * 4];
                opaque[y] = row[..ri * 4].chunks_exact(4)
                    .chain(row[(w - ri) * 4..].chunks_exact(4)).all(|c| c[3] == 255);
            }
        }
        Some(Self { w, h, levels: vec![(w, px)], opaque })
    }

    pub fn has_levels(&self) -> bool {
        self.levels.len() > 1 || self.w < 16
    }

    /// Builds the half-width levels (rows in bands on up to four threads).
    /// Until then a squeezed row samples the full resolution and aliases.
    pub fn build_levels(&mut self) {
        self.build_levels_with(workers());
    }

    /// Build on the UI thread for the bounded-size Finder transition. No
    /// thread creation at each mip level on the latency-sensitive show path.
    pub fn build_levels_owned(&mut self) {
        self.build_levels_with(1);
    }

    fn build_levels_with(&mut self, threads: usize) {
        let h = self.h;
        while let Some((pw, prev)) = self.levels.last()
            && *pw >= 16
        {
            let (pw, nw) = (*pw, pw.div_ceil(2));
            let mut next = vec![0u8; nw * h * 4];
            let downsample = |s: &[u8], d: &mut [u8]| {
                for (s, d) in s.chunks_exact(pw * 4).zip(d.chunks_exact_mut(nw * 4)) {
                    for (pair, pixel) in s.chunks(8).zip(d.chunks_exact_mut(4)) {
                        if pair.len() == 8 {
                            let a = u32::from_le_bytes(pair[..4].try_into().unwrap());
                            let b = u32::from_le_bytes(pair[4..].try_into().unwrap());
                            // Per-byte average without carries between channels.
                            let m = (a & b) + (((a ^ b) & 0xfefe_fefe) >> 1);
                            pixel.copy_from_slice(&m.to_le_bytes());
                        } else {
                            pixel.copy_from_slice(pair);
                        }
                    }
                }
            };
            if threads == 1 {
                downsample(prev, &mut next);
            } else {
                let band = h.div_ceil(threads).max(1);
                std::thread::scope(|sc| {
                    for (i, chunk) in next.chunks_mut(band * nw * 4).enumerate() {
                        let prev = &prev[i * band * pw * 4..];
                        sc.spawn(move || downsample(prev, chunk));
                    }
                });
            }
            self.levels.push((nw, next));
        }
    }

    /// The full-resolution pixels.
    pub fn pixels(&self) -> &[u8] {
        &self.levels[0].1
    }

    /// The full-resolution pixels, for keeping the snapshot without its levels.
    pub fn into_pixels(mut self) -> Vec<u8> {
        self.levels.swap_remove(0).1
    }

    pub fn bytes(&self) -> usize {
        self.levels.iter().map(|l| l.1.len()).sum()
    }
}

pub struct Dst<'a> {
    pub px: &'a mut [u8],
    pub w: usize,
    pub h: usize,
    /// Screen position of the buffer's top-left pixel.
    pub x: i32,
    pub y: i32,
}

/// Pixels touched by a frame, in buffer coordinates, half-open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bounds {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Bounds {
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub fn union(self, o: Bounds) -> Bounds {
        if self.is_empty() {
            return o;
        }
        if o.is_empty() {
            return self;
        }
        Bounds { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }

    fn add(&mut self, x0: i32, x1: i32, y: i32) {
        if x1 > x0 {
            *self = self.union(Bounds { x0, y0: y, x1, y1: y + 1 });
        }
    }
}

/// Makes `b` transparent again.
pub fn clear(dst: &mut Dst, b: Bounds) {
    let (x0, x1) = (b.x0.clamp(0, dst.w as i32) as usize, b.x1.clamp(0, dst.w as i32) as usize);
    for y in b.y0.clamp(0, dst.h as i32) as usize..b.y1.clamp(0, dst.h as i32) as usize {
        dst.px[(y * dst.w + x0) * 4..(y * dst.w + x1) * 4].fill(0);
    }
}

/// Draws the buffer's `b` part (premultiplied, screen coordinates from
/// `layer.x, layer.y`) over `out`, an opaque premultiplied image whose
/// top-left pixel is at screen `ox, oy`: what a glass surface sees through
/// the Genie, which screen capture leaves out. `swap` exchanges the first
/// and third channel (a BGRA layer over an RGBA image). True if any pixel
/// of `out` was covered.
#[allow(clippy::too_many_arguments)]
pub fn composite(layer: &Dst, b: Bounds, out: &mut [u8], ow: usize, oh: usize, ox: i32, oy: i32, swap: bool) -> bool {
    let x0 = b.x0.max(layer.x).max(ox);
    let x1 = b.x1.min(layer.x + layer.w as i32).min(ox + ow as i32);
    let y0 = b.y0.max(layer.y).max(oy);
    let y1 = b.y1.min(layer.y + layer.h as i32).min(oy + oh as i32);
    if x1 <= x0 || y1 <= y0 || out.len() < ow * oh * 4 {
        return false;
    }
    let n = (x1 - x0) as usize;
    for y in y0..y1 {
        let s = ((y - layer.y) as usize * layer.w + (x0 - layer.x) as usize) * 4;
        let d = ((y - oy) as usize * ow + (x0 - ox) as usize) * 4;
        let (src, dst) = (&layer.px[s..s + n * 4], &mut out[d..d + n * 4]);
        for (c, o) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            let a = c[3] as u32;
            if a == 0 {
                continue;
            }
            let keep = 255 - a;
            let c = if swap { [c[2], c[1], c[0], c[3]] } else { [c[0], c[1], c[2], c[3]] };
            for k in 0..4 {
                o[k] = (c[k] as u32 + (o[k] as u32 * keep + 127) / 255).min(255) as u8;
            }
        }
    }
    true
}

/// Colour samples of a `w` x `h` image of 4-byte pixels on an `n` x `n`
/// grid inside a 10% margin (clear of rounded corners and the shadow).
pub fn grid_samples(px: &[u8], w: usize, h: usize, n: usize) -> Vec<[u8; 3]> {
    if w == 0 || h == 0 || px.len() < w * h * 4 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n * n);
    for j in 0..n {
        for i in 0..n {
            let o = (grid_at(j, h, n) * w + grid_at(i, w, n)) * 4;
            out.push([px[o], px[o + 1], px[o + 2]]);
        }
    }
    out
}

/// Coordinate of grid line `i` of `n` across `len` px, for `grid_samples`.
pub fn grid_at(i: usize, len: usize, n: usize) -> usize {
    (len / 10 + (len * 8 / 10) * (2 * i + 1) / (2 * n.max(1))).min(len.saturating_sub(1))
}

/// Mean absolute channel difference (0..255) of two sample sets.
pub fn sample_diff(a: &[[u8; 3]], b: &[[u8; 3]]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return 255.0;
    }
    let sum: u32 = a.iter().zip(b).map(|(p, q)| (0..3).map(|k| p[k].abs_diff(q[k]) as u32).sum::<u32>()).sum();
    sum as f32 / (a.len() * 3) as f32
}

/// Shadow alpha (0..255) by distance from the edge in quarter px.
struct ShadowLut(Vec<u8>);

impl ShadowLut {
    fn new(scale: f32, fade: f32) -> ShadowLut {
        let n = (SHADOW_REACH * scale * 4.0).ceil() as usize + 1;
        ShadowLut(
            (0..n)
                .map(|i| {
                    let u = i as f32 / 4.0 / (SHADOW_SIGMA * scale);
                    (SHADOW_A * (-u * u).exp() * fade * 255.0 + 0.5) as u8
                })
                .collect(),
        )
    }

    fn at(&self, d: f32) -> u8 {
        self.0.get((d.max(0.0) * 4.0) as usize).copied().unwrap_or(0)
    }
}

/// Darkens a premultiplied pixel by `a`/255 of black.
#[inline]
fn darken<const CLEAR: bool>(px: &mut [u8], a: u8) {
    if CLEAR {
        px.copy_from_slice(&[0, 0, 0, a]);
        return;
    }
    if a == 0 {
        return;
    }
    let keep = 255 - a as u32;
    for c in &mut px[..3] {
        *c = ((*c as u32 * keep + 127) / 255) as u8;
    }
    px[3] = (a as u32 + (px[3] as u32 * keep + 127) / 255) as u8;
}

/// Draws the window at frame `f` over what `dst` holds, with its shadow, and
/// returns the pixels it touched. Rows at and below `p.clip` are left out.
/// Large windows are drawn in row bands on up to four threads.
pub fn draw(src: &Snapshot, p: &Path, f: &Frame, dst: &mut Dst) -> Bounds {
    draw_inner::<false>(src, p, f, dst, false)
}

fn draw_inner<const CLEAR: bool>(src: &Snapshot, p: &Path, f: &Frame, dst: &mut Dst, round_shadow: bool) -> Bounds {
    if src.w == 0 || src.h == 0 || p.win.w < 1.0 || p.win.h < 1.0 {
        return Bounds::default();
    }
    let s = p.scale.max(0.5);
    let reach = SHADOW_REACH * s;
    let bottom = f.top + p.win.h;
    // The shadow fades out as the window narrows to a sliver.
    let (tl, tr) = span(p, f, f.top);
    let lut = ShadowLut::new(s, ((tr - tl - 100.0 * s) / (150.0 * s)).clamp(0.0, 1.0));
    let pass = Pass {
        src,
        p,
        f,
        shadow: lut.0.iter().any(|&a| a > 0),
        round_shadow,
        lut,
        reach,
        bottom,
        dst_x: dst.x,
        dst_y: dst.y,
        dst_w: dst.w,
    };
    let y0 = ((f.top - reach * SHADOW_TOP).floor() as i32 - dst.y).max(0);
    let y1 = ((bottom + reach).min(p.clip).ceil() as i32 - dst.y).min(dst.h as i32);
    if y1 <= y0 {
        return Bounds::default();
    }
    let rows = &mut dst.px[y0 as usize * dst.w * 4..y1 as usize * dst.w * 4];
    let area = (y1 - y0) as f32 * (tr - tl).max(p.win.w * f.k.max(0.3));
    // The small bounded Finder animation draws on the caller. Spawning
    // workers per frame adds scheduler jitter in exchange for throughput.
    let threads = if !round_shadow && area > 250_000.0 { workers() } else { 1 };
    if threads <= 1 {
        return pass.rows::<CLEAR>(rows, y0);
    }
    let band = ((y1 - y0) as usize).div_ceil(threads);
    std::thread::scope(|sc| {
        let pass = &pass;
        let jobs: Vec<_> = rows
            .chunks_mut(band * dst.w * 4)
            .enumerate()
            .map(|(i, chunk)| sc.spawn(move || pass.rows::<CLEAR>(chunk, y0 + (i * band) as i32)))
            .collect();
        jobs.into_iter().fold(Bounds::default(), |b, j| b.union(j.join().unwrap_or_default()))
    })
}

fn workers() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(4)))
}

/// One frame's constants, shared by the row bands.
struct Pass<'a> {
    src: &'a Snapshot,
    p: &'a Path,
    f: &'a Frame,
    lut: ShadowLut,
    shadow: bool,
    round_shadow: bool,
    reach: f32,
    bottom: f32,
    dst_x: i32,
    dst_y: i32,
    dst_w: usize,
}

impl Pass<'_> {
    /// Draws the rows in `buf`, which starts at buffer row `first`.
    fn rows<const CLEAR: bool>(&self, buf: &mut [u8], first: i32) -> Bounds {
        let (p, f, src) = (self.p, self.f, self.src);
        let mut out = Bounds::default();
        let ox = self.dst_x as f32;
        let dw = self.dst_w as i32;
        let src_step_y = src.h as f32 / p.win.h;
        for (k, row) in buf.chunks_exact_mut(self.dst_w * 4).enumerate() {
            let yy = first + k as i32;
            let yc = (yy + self.dst_y) as f32 + 0.5;
            let sample_y = if self.round_shadow { yc.clamp(f.top, self.bottom) } else { yc };
            let (xl, xr) = span(p, f, sample_y);
            let (xl, xr) = (xl - ox, xr - ox);
            if yc < f.top || yc >= self.bottom {
                // Above or below the window: its shadow only.
                let d = if yc < f.top { (f.top - yc) / SHADOW_TOP } else { yc - self.bottom };
                let a = self.lut.at(d);
                if a > 0 {
                    let (x0, x1) = ((xl.floor() as i32).max(0), (xr.ceil() as i32).min(dw));
                    for x in x0..x1 {
                        darken::<CLEAR>(&mut row[x as usize * 4..x as usize * 4 + 4], a);
                    }
                    out.add(x0, x1, yy);
                    if self.round_shadow {
                        // Continue the same shadow around the top corners;
                        // a rectangular cutoff creates a dark horizontal seam.
                        let reach = (self.reach * self.reach - d * d).max(0.0).sqrt();
                        let left = ((xl - reach).floor() as i32).max(0);
                        let right = ((xr + reach).ceil() as i32).min(dw);
                        for x in (left..x0.min(dw)).chain(x1.max(0)..right) {
                            let xc = x as f32 + 0.5;
                            let dx = (xl - xc).max(xc - xr).max(0.0);
                            darken::<CLEAR>(&mut row[x as usize * 4..x as usize * 4 + 4], self.lut.at((dx * dx + d * d).sqrt()));
                        }
                        out.add(left, right, yy);
                    }
                }
                continue;
            }
            if self.shadow {
                let (a0, a1) = (((xl - self.reach).floor() as i32).max(0), (xl.floor() as i32).min(dw));
                for x in a0..a1 {
                    darken::<CLEAR>(&mut row[x as usize * 4..x as usize * 4 + 4], self.lut.at(xl - (x as f32 + 0.5)));
                }
                out.add(a0, a1, yy);
                let (b0, b1) = ((xr.ceil() as i32).max(0), ((xr + self.reach).ceil() as i32).min(dw));
                for x in b0..b1 {
                    darken::<CLEAR>(&mut row[x as usize * 4..x as usize * 4 + 4], self.lut.at(x as f32 + 0.5 - xr));
                }
                out.add(b0, b1, yy);
            }
            let sr = (((yc - f.top) * src_step_y) as usize).min(src.h - 1);
            let (x0, x1) = ((xl.floor() as i32).max(0), (xr.ceil() as i32).min(dw));
            out.add(x0, x1, yy);
            resample_row::<CLEAR>(src, sr, xl, xr, row, x0, x1);
        }
        out
    }
}

/// Stretches source row `sr` onto [l, r) of a destination row: linear taps
/// on the mip level that is at most 2x squeezed, anti-aliased edges.
fn resample_row<const CLEAR: bool>(src: &Snapshot, sr: usize, l: f32, r: f32, row: &mut [u8], x0: i32, x1: i32) {
    let width = r - l;
    if width <= 0.0 || x1 <= x0 {
        return;
    }
    let step = src.w as f32 / width;
    let level = (step.max(1.0).log2().floor() as usize).min(src.levels.len() - 1);
    let (n, ref px) = src.levels[level];
    let line = &px[sr * n * 4..(sr + 1) * n * 4];
    let opaque = src.opaque[sr];
    // Unscaled on whole pixels: a straight copy (the first and last frames).
    if level == 0 && (step - 1.0).abs() < 1e-4 && l.fract() == 0.0 && l >= 0.0 {
        let off = l as usize;
        let (a, b) = (x0 as usize, (x1 as usize).min(off + n));
        if a >= b {
            return;
        }
        let (s, d) = (&line[(a - off) * 4..(b - off) * 4], &mut row[a * 4..b * 4]);
        if opaque || CLEAR {
            d.copy_from_slice(s);
        } else {
            for (d, s) in d.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
                over::<CLEAR>(d, s, 256);
            }
        }
        return;
    }
    // Source position in level px, 16.16 fixed point, of pixel centres.
    let lstep = step * n as f32 / src.w as f32;
    let dstep = (lstep * 65536.0) as i64;
    let last = (n as i64 - 1) << 16;
    let start = |x: i32| (((x as f32 + 0.5 - l) * lstep - 0.5) * 65536.0) as i64;
    let tap = |u: i64| -> [u8; 4] {
        let uc = u.clamp(0, last);
        let i = (uc >> 16) as usize;
        let fr = ((uc >> 8) & 0xff) as u32;
        let j = (i + 1).min(n - 1);
        let (a, b) = (&line[i * 4..i * 4 + 4], &line[j * 4..j * 4 + 4]);
        std::array::from_fn(|k| ((a[k] as u32 * (256 - fr) + b[k] as u32 * fr + 128) >> 8) as u8)
    };
    // Partial edge pixels blend by coverage; whole ones in between are copied
    // (or blended when the row has transparent corners).
    let (i0, i1) = ((l.ceil() as i32).max(x0), (r.floor() as i32).min(x1));
    for x in (x0..i0.min(x1)).chain(i1.max(i0).max(x0)..x1) {
        let xf = x as f32;
        let cov = (xf + 1.0).min(r) - xf.max(l);
        if cov > 0.0 {
            over::<CLEAR>(&mut row[x as usize * 4..x as usize * 4 + 4], &tap(start(x)), (cov.min(1.0) * 256.0) as u32);
        }
    }
    if i1 <= i0 {
        return;
    }
    let u0 = start(i0);
    let count = (i1 - i0) as i64;
    // Pixels whose two taps are both inside the row take the fast path.
    let (f0, f1) = if opaque && dstep > 0 {
        let f0 = if u0 >= 0 { 0 } else { (-u0 + dstep - 1) / dstep };
        let f1 = if u0 >= last { 0 } else { ((last - 1 - u0) / dstep + 1).min(count) };
        (f0.min(count), f1.max(f0.min(count)))
    } else {
        (count, count)
    };
    let inner = &mut row[i0 as usize * 4..i1 as usize * 4];
    let (head, rest) = inner.split_at_mut(f0 as usize * 4);
    let (fast, tail) = rest.split_at_mut((f1 - f0) as usize * 4);
    let slow = |d: &mut [u8], u: i64| {
        let c = tap(u);
        if CLEAR || c[3] == 255 {
            d.copy_from_slice(&c);
        } else {
            over::<CLEAR>(d, &c, 256);
        }
    };
    for (k, d) in head.chunks_exact_mut(4).enumerate() {
        slow(d, u0 + k as i64 * dstep);
    }
    for (k, d) in tail.chunks_exact_mut(4).enumerate() {
        slow(d, u0 + (f1 + k as i64) * dstep);
    }
    // Two taps on all four channels at once: two channels per u32, in
    // 16-bit lanes (255 * 256 still fits a lane).
    sample_opaque_row(line, fast, u0 + f0 * dstep, dstep);
}

fn wide_sampler_available() -> bool {
    #[cfg(target_arch = "x86_64")]
    { std::is_x86_feature_detected!("avx2") }
    #[cfg(not(target_arch = "x86_64"))]
    { false }
}

fn sample_opaque_row(line: &[u8], out: &mut [u8], u: i64, step: i64) {
    #[cfg(target_arch = "x86_64")]
    let count = out.len() / 4;
    #[cfg(target_arch = "x86_64")]
    let prefix = if count >= 24 && wide_sampler_available() && step > 0 && step <= i64::from(i32::MAX)
        && u >= 0 && u + (count as i64 - 1) * step < (((line.len() / 4 - 1) as i64) << 16)
        && u + (count as i64 - 1) * step <= i64::from(i32::MAX)
    {
        let n = count - count % 8;
        // The clipped coordinates above prove that both taps and the
        // eight-lane positions are in bounds. Baseline x64 keeps the exact
        // same fixed-point arithmetic on the scalar path.
        unsafe { sample_opaque_wide(line, &mut out[..n * 4], u as i32, step as i32); }
        n
    } else { 0 };
    #[cfg(not(target_arch = "x86_64"))]
    let prefix = 0usize;
    sample_opaque_scalar(line, &mut out[prefix * 4..], u + prefix as i64 * step, step);
}

fn sample_opaque_scalar(line: &[u8], out: &mut [u8], mut u: i64, step: i64) {
    for d in out.chunks_exact_mut(4) {
        let i = (u >> 16) as usize * 4;
        let fr = ((u >> 8) & 0xff) as u32;
        let ab = &line[i..i + 8];
        let a = u32::from_le_bytes([ab[0], ab[1], ab[2], ab[3]]);
        let b = u32::from_le_bytes([ab[4], ab[5], ab[6], ab[7]]);
        let rb = (((a & 0x00ff_00ff) * (256 - fr) + (b & 0x00ff_00ff) * fr + 0x0080_0080) >> 8) & 0x00ff_00ff;
        let ga = (((a >> 8) & 0x00ff_00ff) * (256 - fr) + ((b >> 8) & 0x00ff_00ff) * fr + 0x0080_0080) & 0xff00_ff00;
        d.copy_from_slice(&(rb | ga).to_le_bytes());
        u += step;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn sample_opaque_wide(line: &[u8], out: &mut [u8], u: i32, step: i32) {
    use std::arch::x86_64::*;
    unsafe {
        let mask = _mm256_set1_epi32(0x00ff_00ff);
        let round = _mm256_set1_epi32(0x0080_0080);
        let ff = _mm256_set1_epi32(255);
        let b256 = _mm256_set1_epi32(256);
        let mut at = _mm256_add_epi32(_mm256_set1_epi32(u), _mm256_mullo_epi32(
            _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7), _mm256_set1_epi32(step),
        ));
        let d = _mm256_set1_epi32(step.wrapping_mul(8));
        let base = line.as_ptr().cast::<i32>();
        for row in out.chunks_exact_mut(32) {
            let at_px = _mm256_srli_epi32::<16>(at);
            let weight = _mm256_and_si256(_mm256_srli_epi32::<8>(at), ff);
            let keep = _mm256_sub_epi32(b256, weight);
            let a = _mm256_i32gather_epi32::<4>(base, at_px);
            let b = _mm256_i32gather_epi32::<4>(base, _mm256_add_epi32(at_px, _mm256_set1_epi32(1)));
            let blend = |a, b| {
                _mm256_add_epi32(
                    _mm256_add_epi32(
                        _mm256_mullo_epi32(_mm256_and_si256(a, mask), keep),
                        _mm256_mullo_epi32(_mm256_and_si256(b, mask), weight),
                    ),
                    round,
                )
            };
            let rb = _mm256_and_si256(_mm256_srli_epi32::<8>(blend(a, b)), mask);
            let ga = _mm256_andnot_si256(mask, blend(_mm256_srli_epi32::<8>(a), _mm256_srli_epi32::<8>(b)));
            _mm256_storeu_si256(row.as_mut_ptr().cast::<__m256i>(), _mm256_or_si256(rb, ga));
            at = _mm256_add_epi32(at, d);
        }
    }
}

/// Source-over of a premultiplied pixel with coverage `cov`/256.
#[inline]
fn over<const CLEAR: bool>(d: &mut [u8], c: &[u8], cov: u32) {
    if CLEAR {
        for (d, &c) in d.iter_mut().zip(c) {
            *d = ((u32::from(c) * cov) >> 8) as u8;
        }
        return;
    }
    let ca = (c[3] as u32 * cov) >> 8;
    let keep = 255 - ca;
    for k in 0..4 {
        d[k] = (((c[k] as u32 * cov) >> 8) + (d[k] as u32 * keep + 127) / 255).min(255) as u8;
    }
}

/// Cuts a snapshot's corners to radius `r` (premultiplied, anti-aliased):
/// the capture of a rounded window holds the desktop in its corners.
pub fn round_corners(px: &mut [u8], w: usize, h: usize, r: f32) {
    let ri = r.ceil() as usize;
    if r <= 0.0 || !r.is_finite() || ri.saturating_mul(2) > w.min(h) {
        return;
    }
    for y in 0..ri {
        for x in 0..ri {
            let (dx, dy) = (r - (x as f32 + 0.5), r - (y as f32 + 0.5));
            let a = (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            if a >= 1.0 {
                continue;
            }
            for (cx, cy) in [(x, y), (w - 1 - x, y), (x, h - 1 - y), (w - 1 - x, h - 1 - y)] {
                let i = (cy * w + cx) * 4;
                for c in &mut px[i..i + 4] {
                    *c = (*c as f32 * a + 0.5) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::Point;

    fn owned() -> (WinRect, WinRect, Anchor) {
        (
            WinRect { x: -1700, y: -140, w: 940, h: 620 },
            WinRect { x: -1920, y: -260, w: 1920, h: 1080 },
            Anchor { center: Point { x: -480, y: 780 }, width: 64, clip: 752 },
        )
    }

    #[test]
    fn own_genie_refuses_clipped_cross_monitor_and_motion_disabled_runs() {
        let (win, monitor, a) = owned();
        for scale in [1.0, 1.25, 2.0] {
            let p = OwnPath::new(win, monitor, a, scale, false).unwrap();
            let r = p.surface();
            assert!(r.x <= win.x && r.x + r.w >= a.center.x && r.y <= win.y);
            assert_eq!(r.y + r.h, a.clip);
            assert!(OwnPath::new(win, monitor, a, scale, true).is_none());
        }
        assert!(OwnPath::new(WinRect { x: -400, ..win }, monitor, a, 1.0, false).is_none());
        assert!(OwnPath::new(WinRect { y: 400, ..win }, monitor, a, 1.0, false).is_none());
        assert!(OwnPath::new(win, monitor, Anchor { center: Point { x: 50, ..a.center }, ..a }, 1.0, false).is_none());
        assert!(OwnPath::new(win, monitor, Anchor { width: 0, ..a }, 1.0, false).is_none());
        assert!(OwnPath::new(win, monitor, a, f32::NAN, false).is_none());
    }

    #[test]
    fn own_genie_keeps_actual_start_and_pulls_its_neck_to_the_dock() {
        let (win, monitor, a) = owned();
        let p = OwnPath::new(win, monitor, a, 1.25, false).unwrap();
        let mut last_y = win.y as f32;
        for i in 0..=180 {
            let f = p.frame(i as f32 / 180.0);
            assert!(f.top >= last_y && f.top <= a.clip as f32);
            let (l, r) = span(&p.path, &f, (f.top + 300.0).min(a.clip as f32));
            assert!(r > l);
            last_y = f.top;
        }
        assert_eq!(span(&p.path, &p.frame(0.0), 330.0), (win.x as f32, (win.x + win.w) as f32));
        let f = p.frame(0.70);
        let (left, right) = span(&p.path, &f, a.clip as f32 - 1.0);
        assert!((right - left) < win.w as f32 * 0.1);
        assert!(((left + right) * 0.5 - a.center.x as f32).abs() < 0.01);
        assert!(!visible(&p.path, &p.frame(1.0)));
    }

    #[test]
    fn own_genie_handoff_matches_the_opaque_interior_and_clears_old_pixels() {
        let (win, monitor, a) = owned();
        let p = OwnPath::new(win, monitor, a, 1.0, false).unwrap();
        let r = p.surface();
        let sw = win.w as usize;
        let sh = win.h as usize;
        let pixels: Vec<_> = (0..sw * sh).flat_map(|i| [(i % 251) as u8, (i / sw % 253) as u8, 93, 255]).collect();
        let src = Snapshot::new(pixels, sw, sh);
        let (w, h) = (r.w as usize, r.h as usize);
        let mut px = vec![0; w * h * 4];
        let mut dst = Dst { px: &mut px, w, h, x: r.x, y: r.y };
        let first = p.draw(&src, 0.0, &mut dst);
        let (dx, dy) = ((win.x - r.x) as usize, (win.y - r.y) as usize);
        for y in 0..sh {
            let i = ((dy + y) * w + dx) * 4;
            assert_eq!(&dst.px[i..i + sw * 4], &src.pixels()[y * sw * 4..(y + 1) * sw * 4]);
        }
        clear(&mut dst, first);
        let last = p.draw(&src, 1.0, &mut dst);
        assert!(last.is_empty() && dst.px.iter().all(|&c| c == 0));
    }

    #[test]
    fn fast_owned_snapshot_and_overlay_match_the_reference_byte_for_byte() {
        let (_, monitor, a) = owned();
        let path = OwnPath::new(
            WinRect { x: -720, y: 500, w: 151, h: 117 }, monitor, a, 1.25, false
        ).unwrap();
        let (w, h) = path.window_size();
        let source: Vec<u32> = (0..w * h).map(|i| 0xff00_0000 | ((i as u32 * 173) % 0x00ff_ffff)).collect();
        let mut reference: Vec<_> = source.iter().flat_map(|p| p.to_le_bytes()).collect();
        round_corners(&mut reference, w, h, 12.5);
        let mut reference = Snapshot::new(reference, w, h);
        reference.build_levels_owned();
        let mut fast = Snapshot::from_finder_bgra(&source, w, h, 12.5);
        fast.build_levels_owned();
        assert_eq!(fast.levels, reference.levels);
        assert_eq!(fast.opaque, reference.opaque);
        let r = path.surface();
        let (dw, dh) = (r.w as usize, r.h as usize);
        let (mut a, mut b) = (vec![0; dw * dh * 4], vec![0; dw * dh * 4]);
        let mut slow_out = Dst { px: &mut a, w: dw, h: dh, x: r.x, y: r.y };
        let mut fast_out = Dst { px: &mut b, w: dw, h: dh, x: r.x, y: r.y };
        let (mut prev_slow, mut prev_fast) = (Bounds::default(), Bounds::default());
        for phase in (0..=40).chain((0..=40).rev()).map(|p| p as f32 / 40.0) {
            clear(&mut slow_out, prev_slow);
            prev_slow = path.draw(&reference, phase, &mut slow_out);
            prev_fast = path.draw_layer(&fast, phase, &mut fast_out, prev_fast);
            assert_eq!(prev_slow, prev_fast, "bounds at phase {phase:.3}");
            let mismatch = slow_out.px.iter().zip(fast_out.px.iter()).position(|(l, r)| l != r);
            assert!(mismatch.is_none(), "pixel mismatch at phase {phase:.3} in byte {mismatch:?}");
        }
    }

    #[test]
    fn maximized_cover_preserves_bottom_under_dock_then_clears_all() {
        let monitor = WinRect { x: -640, y: -100, w: 640, h: 480 };
        let win = WinRect { x: -640, y: -80, w: 640, h: 460 };
        let anchor = Anchor {
            center: crate::launch::Point { x: -220, y: 352 },
            width: 52,
            clip: 320,
        };
        assert!(OwnPath::new(win, monitor, anchor, 1.0, false).is_none());
        assert!(OwnPath::maximized(win, monitor, anchor, 1.0, false).is_none());
        let path = OwnPath::maximized(win, monitor, anchor, 1.0, true).unwrap();
        let r = path.surface();
        assert_eq!(r.y + r.h, win.y + win.h);
        assert!(path.path_for(0.18).clip < path.path_for(0.0).clip);
        assert_eq!(path.path_for(0.36).clip, anchor.clip as f32);
        let source_size = (win.w * win.h) as usize;
        let pixels: Vec<_> = (0..source_size).map(|p| (p as u32 & 0x00ff_ffff) | 0xff00_0000).collect();
        let mut source = Snapshot::from_finder_bgra(&pixels, win.w as usize, win.h as usize, 0.0);
        source.build_levels_owned();
        let mut buffer = vec![0; (r.w * r.h * 4) as usize];
        let mut dst = Dst { px: &mut buffer, w: r.w as usize, h: r.h as usize, x: r.x, y: r.y };
        let first = path.draw_layer(&source, 0.0, &mut dst, Bounds::default());
        let bottom = ((win.y + win.h - 1 - r.y) * r.w * 4) as usize;
        assert_eq!(&dst.px[bottom..bottom + win.w as usize * 4], &source.pixels()[source.pixels().len() - win.w as usize * 4..]);
        let mid = path.draw_layer(&source, 0.36, &mut dst, first);
        assert!(dst.px[((anchor.clip - r.y) * r.w * 4) as usize..].iter().all(|&b| b == 0));
        assert!(path.draw_layer(&source, 1.0, &mut dst, mid).is_empty());
        assert!(dst.px.iter().all(|&b| b == 0));
    }

    #[test]
    fn large_cover_checks_pixel_cap_monitor_and_dpi() {
        let m = WinRect { x: 0, y: 0, w: 1920, h: 1080 };
        let a = Anchor { center: crate::launch::Point { x: 960, y: 1040 }, width: 54, clip: 1002 };
        assert!(OwnPath::maximized(m, m, a, 1.5, true).is_some());
        assert!(OwnPath::maximized(WinRect { x: -20, ..m }, m, a, 1.5, true).is_none());
        let different = Anchor { center: crate::launch::Point { x: 1950, ..a.center }, ..a };
        assert!(OwnPath::maximized(m, m, different, 1.5, true).is_none());
        assert!(OwnPath::maximized(m, m, a, 0.0, true).is_none());
        let uhd = WinRect { x: 0, y: 0, w: 3840, h: 2160 };
        let a4 = Anchor { center: crate::launch::Point { x: 1920, y: 2120 }, width: 64, clip: 2082 };
        assert!(OwnPath::maximized(uhd, uhd, a4, 2.0, true).is_none());
        assert!((cover_frame_interval(144.0, true).as_secs_f64() - 3.0 / 144.0).abs() < 1e-8);
        assert!((cover_frame_interval(120.0, true).as_secs_f64() - 1.0 / 60.0).abs() < 1e-8);
        assert!(cover_frame_interval(60.01, true) < Duration::from_millis(17));
        assert!(cover_frame_interval(120.01, true) < Duration::from_millis(17));
    }

    #[test]
    fn cropped_snapshot_uses_real_stride_and_checked_bounds() {
        let source: Vec<_> = (0..35).collect::<Vec<u32>>();
        let p = Snapshot::from_finder_region(&source, (7, 5), (2, 1), (3, 3), 0.0).unwrap();
        let samples: Vec<_> = p.pixels().chunks_exact(4).map(|px| (px[0], px[3])).collect();
        assert_eq!(samples, [9u8, 10, 11, 16, 17, 18, 23, 24, 25].map(|n| (n,255)));
        assert!(Snapshot::from_finder_region(&source, (7, 5), (6, 1), (3, 3), 0.0).is_none());
        assert!(Snapshot::from_finder_region(&source, (6, 5), (0, 0), (1, 1), 0.0).is_none());
        assert!(Snapshot::from_finder_region(&source, (7, 5), (usize::MAX, 1), (3, 3), 0.0).is_none());
    }

    #[test]
    fn wide_opaque_resampling_matches_scalar_including_tails() {
        let mut entropy = 0xffd0_5556u32;
        let line: Vec<_> = (0..2048).flat_map(|_| {
            entropy = entropy.wrapping_mul(1664525).wrapping_add(1013904223);
            (entropy | 0xff00_0000).to_le_bytes()
        }).collect();
        for count in [23, 24, 25, 99, 511] {
            for step in [811, 16139, 65536, 108810] {
                let mut wanted = vec![0u8; count * 4];
                let mut actual = wanted.clone();
                sample_opaque_scalar(&line, &mut wanted, 36149, step);
                sample_opaque_row(&line, &mut actual, 36149, step);
                assert_eq!(actual, wanted);
            }
        }
    }

    #[test]
    fn own_genie_clock_reverses_the_same_frames_without_a_jump() {
        let now = Instant::now();
        let forward = OwnClock::new(now, Dir::Minimize);
        let backward = OwnClock::new(now, Dir::Restore);
        for dt in [0, 10, 30, 90, 173, 289, 350] {
            let p = forward.frame(now + Duration::from_millis(dt)).0;
            let q = backward.frame(now + OWN_DURATION - Duration::from_millis(dt)).0;
            assert!((p - q).abs() <= f32::EPSILON);
        }
        let displayed = forward.frame(now + Duration::from_millis(93)).0;
        let late = now + Duration::from_millis(121);
        let mut reversing = forward;
        reversing.retarget(late, displayed, Dir::Restore);
        assert_eq!(reversing.frame(late), (displayed, false));
        reversing.retarget(late, 0.7, Dir::Restore); // duplicate commands don't reset a run
        assert_eq!(reversing.frame(late), (displayed, false));
        assert_eq!(reversing.frame(late + OWN_DURATION * 2), (0.0, true));
        assert_eq!(backward.frame(now), (1.0, false));
    }

    #[test]
    fn bounded_genie_mip_prep_matches_parallel_prep_including_odd_edges() {
        let (w, h) = (405usize, 119usize);
        let px: Vec<u8> = (0..w * h * 4).map(|i| (i * 13 % 251) as u8).collect();
        let mut serial = Snapshot::new(px.clone(), w, h);
        let mut parallel = Snapshot::new(px, w, h);
        serial.build_levels_owned();
        parallel.build_levels_with(4);
        assert_eq!(serial.levels, parallel.levels);
        assert_eq!(&serial.levels[1].1[(w.div_ceil(2) - 1) * 4..w.div_ceil(2) * 4], &serial.pixels()[(w - 1) * 4..w * 4]);
    }

    #[test]
    fn owned_pacing_is_a_divisor_of_display_refresh_and_degrades_under_load() {
        for (monitor_hz, result_hz) in [(59.94, 59.94), (60.0, 60.0), (120.0, 60.0), (144.0, 72.0), (165.0, 55.0), (f64::NAN, 60.0)] {
            assert!((1.0 / own_frame_interval(monitor_hz).as_secs_f64() - result_hz).abs() < 0.001);
        }
        let ms = Duration::from_millis;
        let mut b = OwnBudget::new(own_frame_interval(60.0));
        assert!(b.observe(ms(16), ms(3)));
        assert!(b.observe(ms(47), ms(6))); // a single skipped frame is not fatal
        assert!(b.observe(ms(17), ms(4))); // recover
        assert!(b.observe(ms(19), ms(17)));
        assert!(!b.observe(ms(19), ms(17)));
    }

    #[test]
    fn composite_puts_the_layer_over_the_image_with_its_alpha() {
        // A 4x2 BGRA layer at screen (10, 20): one opaque blue pixel, one
        // half-transparent black (shadow) pixel, the rest empty.
        let mut px = vec![0u8; 4 * 2 * 4];
        px[0..4].copy_from_slice(&[255, 0, 0, 255]);
        px[4..8].copy_from_slice(&[0, 0, 0, 128]);
        let layer = Dst { px: &mut px, w: 4, h: 2, x: 10, y: 20 };
        // A 3x3 white RGBA image at screen (10, 19).
        let mut out = vec![255u8; 3 * 3 * 4];
        let b = Bounds { x0: 10, y0: 20, x1: 14, y1: 22 };
        assert!(composite(&layer, b, &mut out, 3, 3, 10, 19, true));
        // Row 1 of the image is row 0 of the layer: blue in RGBA order...
        assert_eq!(&out[12..16], &[0, 0, 255, 255]);
        // ...then white half darkened...
        assert_eq!(&out[16..20], &[127, 127, 127, 255]);
        // ...then untouched; row 0 is above the layer.
        assert_eq!(&out[20..24], &[255, 255, 255, 255]);
        assert!(out[..12].iter().all(|&c| c == 255));
        // Nothing to do when the bounds miss the image.
        let far = Bounds { x0: 100, y0: 100, x1: 110, y1: 110 };
        assert!(!composite(&layer, far, &mut out, 3, 3, 10, 19, true));
    }

    #[test]
    fn grid_samples_tell_a_painted_window_from_a_blank_one() {
        let (w, h) = (200usize, 100usize);
        let img: Vec<u8> = (0..w * h).flat_map(|i| [(i % w) as u8, (i / w) as u8, 40, 255]).collect();
        let blank = vec![255u8; w * h * 4];
        let a = grid_samples(&img, w, h, 8);
        assert_eq!(a.len(), 64);
        assert_eq!(sample_diff(&a, &grid_samples(&img, w, h, 8)), 0.0);
        assert!(sample_diff(&a, &grid_samples(&blank, w, h, 8)) > 100.0);
        // The margin keeps the samples off the edges.
        assert!(a.iter().all(|p| p[0] >= 20 && p[0] < 180 && p[1] >= 10 && p[1] < 90));
    }

    fn path() -> Path {
        Path {
            win: Rect { x: 579.0, y: 178.0, w: 705.0, h: 683.0 },
            icon: Rect { x: 1397.0, y: 1012.0, w: 58.0, h: 58.0 },
            clip: 1008.0,
            screen_h: 1080.0,
            dock_visible: true,
            scale: 1.0,
        }
    }

    #[test]
    fn minimize_starts_as_the_window_and_ends_behind_the_dock() {
        let p = path();
        let f = frame(&p, Dir::Minimize, 0.0);
        assert_eq!(f.k, 0.0);
        assert_eq!(f.top, p.win.y);
        for y in [200.0, 500.0, 850.0] {
            assert_eq!(span(&p, &f, y), (p.win.x, p.win.x + p.win.w));
        }
        let end = frame(&p, Dir::Minimize, duration(Dir::Minimize));
        assert!(!visible(&p, &end));
        assert!((end.neck - 0.95 * p.icon.w).abs() < 1e-3);
        assert!((duration(Dir::Minimize) - 0.532).abs() < 1e-3);
    }

    #[test]
    fn funnel_follows_the_measured_cosine_curve() {
        // MZ frames 28-41: G at y 454/574/694/814/934/1054 = .31/.48/.67/.83/.94/1.00
        // for wy 83.5 and Y1 1086.4 (hidden Dock).
        let p = Path {
            win: Rect { x: 892.0, y: 83.5, w: 536.0, h: 713.0 },
            icon: Rect { x: 1320.3, y: 994.0, w: 52.0, h: 66.0 },
            clip: 1080.0,
            screen_h: 1080.0,
            dock_visible: false,
            scale: 1.0,
        };
        let f = frame(&p, Dir::Minimize, 0.3);
        assert_eq!(f.k, 1.0);
        assert!((f.y1 - 1086.0).abs() < 1e-3);
        let cx = 1346.3;
        for (y, g) in [(454.0, 0.31), (574.0, 0.48), (694.0, 0.67), (814.0, 0.83), (934.0, 0.94), (1054.0, 1.0)] {
            let (l, _) = span(&p, &f, y);
            let got = (l - p.win.x) / (cx - f.neck / 2.0 - p.win.x);
            assert!((got - g).abs() < 0.08, "y {y}: G {got} vs {g}");
        }
    }

    #[test]
    fn restore_ends_as_the_window_and_relaxes_after_the_slide() {
        let p = path();
        let at_arrival = frame(&p, Dir::Restore, SLIDE_S);
        assert!((at_arrival.top - p.win.y).abs() < 1e-3);
        assert!((at_arrival.k - 0.5).abs() < 1e-3);
        let start = frame(&p, Dir::Restore, 0.0);
        assert!(!visible(&p, &start));
        assert_eq!(start.k, 1.0);
        let end = frame(&p, Dir::Restore, duration(Dir::Restore));
        assert_eq!(end.k, 0.0);
        assert_eq!(span(&p, &end, 500.0), (p.win.x, p.win.x + p.win.w));
    }

    #[test]
    fn edges_move_monotonically_toward_the_icon() {
        let p = path();
        // The icon is right of the window here, so both edges move right.
        let mut prev = (p.win.x, p.win.x + p.win.w);
        for i in 0..=30 {
            let f = frame(&p, Dir::Minimize, i as f32 / 30.0 * BEND_S);
            let s = span(&p, &f, 800.0);
            assert!(s.0 >= prev.0 - 1e-3 && s.1 >= prev.1 - 1e-3 && s.0 < s.1);
            prev = s;
        }
        assert!(prev.1 > p.win.x + p.win.w);
    }

    fn snapshot(w: usize, h: usize) -> Vec<u8> {
        (0..w * h).flat_map(|i| [(i % w * 255 / w) as u8, (i / w * 255 / h) as u8, 90, 255]).collect()
    }

    #[test]
    fn first_frame_reproduces_the_snapshot() {
        let p = path();
        let (w, h) = (p.win.w as usize, p.win.h as usize);
        let px = snapshot(w, h);
        let mut buf = vec![0u8; 1920 * 1080 * 4];
        let mut dst = Dst { px: &mut buf, w: 1920, h: 1080, x: 0, y: 0 };
        let snap = Snapshot::new(px.clone(), w, h);
        let b = draw(&snap, &p, &frame(&p, Dir::Minimize, 0.0), &mut dst);
        assert!(b.x0 <= 579 && b.x1 >= 1284 && b.y0 <= 178 && b.y1 >= 861);
        for (x, y) in [(0, 0), (w - 1, 0), (300, 400), (w - 1, h - 1)] {
            let d = ((178 + y) * 1920 + 579 + x) * 4;
            let s = (y * w + x) * 4;
            assert_eq!(&buf[d..d + 4], &px[s..s + 4], "pixel {x},{y}");
        }
    }

    #[test]
    fn nothing_is_drawn_behind_the_dock_and_clear_empties_it() {
        let p = path();
        let (w, h) = (p.win.w as usize, p.win.h as usize);
        let px = snapshot(w, h);
        let mut buf = vec![0u8; 1920 * 1080 * 4];
        let mut dst = Dst { px: &mut buf, w: 1920, h: 1080, x: 0, y: 0 };
        let f = frame(&p, Dir::Minimize, 0.33);
        let b = draw(&Snapshot::new(px, w, h), &p, &f, &mut dst);
        assert!(b.y1 <= 1008, "drew below the Dock top: {b:?}");
        // The neck row lands on the icon centre.
        let (l, r) = span(&p, &f, 1000.0);
        assert!(((l + r) / 2.0 - 1426.0).abs() < 0.5);
        clear(&mut dst, b);
        assert!(buf.iter().all(|&v| v == 0));
    }

    #[test]
    fn levels_halve_the_width_and_average_pairs() {
        let px: Vec<u8> =
            (0..40 * 3).flat_map(|i| if i % 2 == 0 { [200, 100, 0, 255] } else { [100, 50, 0, 255] }).collect();
        let mut s = Snapshot::new(px, 40, 3);
        assert!(!s.has_levels());
        s.build_levels();
        assert!(s.has_levels());
        assert_eq!(s.levels.iter().map(|l| l.0).collect::<Vec<_>>(), vec![40, 20, 10]);
        assert_eq!(&s.levels[1].1[..4], &[150, 75, 0, 255]);
        assert_eq!(s.levels[2].1.len(), 10 * 3 * 4);
    }

    #[test]
    fn corners_are_cut_and_edges_kept() {
        let mut px = vec![255u8; 40 * 30 * 4];
        round_corners(&mut px, 40, 30, 8.0);
        assert_eq!(px[3], 0);
        assert_eq!(px[(29 * 40 + 39) * 4 + 3], 0);
        assert_eq!(px[(15 * 40) * 4 + 3], 255);
        assert_eq!(px[20 * 4 + 3], 255);
    }

    #[test]
    fn squeezed_rows_keep_the_average_colour() {
        let line: Vec<u8> =
            (0..1000).flat_map(|i| if i % 2 == 0 { [255, 255, 255, 255] } else { [0, 0, 0, 255] }).collect();
        let mut snap = Snapshot::new(line, 1000, 1);
        snap.build_levels();
        let mut row = vec![0u8; 100 * 4];
        resample_row::<false>(&snap, 0, 10.0, 60.0, &mut row, 10, 60);
        for x in 10..60 {
            assert!((row[x * 4] as i32 - 128).abs() <= 2, "x {x}: {}", row[x * 4]);
            assert_eq!(row[x * 4 + 3], 255);
        }
        assert_eq!(row[9 * 4 + 3], 0);
    }
}
