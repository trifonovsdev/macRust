//! Drawing primitives on top of tiny-skia: continuous-corner shapes, cached
//! nine-slice shadows, box blur and mipmapped images.

use std::cell::OnceCell;

use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LinearGradient, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, Rect, Shader,
    SpreadMode, Stroke, Transform,
};

pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color::from_rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a.clamp(0.0, 1.0))
        .unwrap_or(Color::BLACK)
}

pub fn fade(c: Color, mul: f32) -> Color {
    let mut c = c;
    c.apply_opacity(mul.clamp(0.0, 1.0));
    c
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::from_rgba(
        a.red() + (b.red() - a.red()) * t,
        a.green() + (b.green() - a.green()) * t,
        a.blue() + (b.blue() - a.blue()) * t,
        a.alpha() + (b.alpha() - a.alpha()) * t,
    )
    .unwrap_or(a)
}

// Bezier constants of the iOS 7+ continuous-curvature rounded rect: the corner
// starts 1.528 r before the vertex instead of r, which removes the visible
// "kink" a circular arc makes where it meets the straight edge.
const C0: f32 = 1.528_664_8;
const C1: f32 = 1.088_493_2;
const C2: f32 = 0.868_406_9;
const C3: f32 = 0.631_494;
const C4: f32 = 0.074_911_39;
const C5: f32 = 0.372_823_9;
const C6: f32 = 0.169_060_13;

/// A continuous corner has to start *before* its nominal radius. When two
/// corners meet (a toolbar pill, a slider or a circular button), switch to
/// true semicircles instead of squeezing the corners into a rounded box.
pub fn surface(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let a = w.min(h) * 0.5;
    if a <= 0.0 || r < a - 0.01 {
        return squircle(x, y, w, h, r);
    }
    let b = x + w;
    let d = y + h;
    let k = a * 0.552_284_8;
    let mut p = PathBuilder::new();
    p.move_to(x + a, y);
    p.line_to(b - a, y);
    p.cubic_to(b - a + k, y, b, y + a - k, b, y + a);
    p.line_to(b, d - a);
    p.cubic_to(b, d - a + k, b - a + k, d, b - a, d);
    p.line_to(x + a, d);
    p.cubic_to(x + a - k, d, x, d - a + k, x, d - a);
    p.line_to(x, y + a);
    p.cubic_to(x, y + a - k, x + a - k, y, x + a, y);
    p.close();
    p.finish()
}

/// Rounded rectangle with continuous ("squircle") corners.
pub fn squircle(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.min(w.min(h) / 2.0 / C0).max(0.0);
    if r < 0.05 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(x, y, w, h)?));
    }
    continuous_rect(x, y, w, h, [C0, C1, C2, C3, C4, C5, C6, 0.0].map(|v| v * r))
}

/// Interpolate matching Bézier controls, not just the radius: `surface`
/// changes from a semicircle to a squircle as soon as the height grows.
pub(crate) fn morphing_capsule(x: f32, y: f32, w: f32, h: f32, pill: f32, r: f32, t: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    // Three 30° arcs per quarter circle, matching the squircle's three cubics.
    let circle = [1.0, 0.824_463_37, 0.652_019_2, 0.5, 0.133_974_6, 0.347_980_8, 0.221_742_92, 0.046_206_27];
    let limit = w.min(h) * 0.5;
    let pill = pill.clamp(0.0, limit);
    let r = r.clamp(0.0, limit / C0);
    let c = [C0, C1, C2, C3, C4, C5, C6, 0.0];
    continuous_rect(x, y, w, h, std::array::from_fn(|i| circle[i] * pill * (1.0 - t) + c[i] * r * t))
}

fn continuous_rect(x: f32, y: f32, w: f32, h: f32, [a0, a1, a2, a3, a4, a5, a6, a7]: [f32; 8]) -> Option<Path> {
    // Each corner: vertex, direction of travel on the incoming edge, on the outgoing edge.
    let corners = [
        ((x + w, y), (1.0, 0.0), (0.0, 1.0)),
        ((x + w, y + h), (0.0, 1.0), (-1.0, 0.0)),
        ((x, y + h), (-1.0, 0.0), (0.0, -1.0)),
        ((x, y), (0.0, -1.0), (1.0, 0.0)),
    ];
    let pt = |c: usize, a: f32, b: f32| -> (f32, f32) {
        let ((vx, vy), (ix, iy), (ox, oy)) = corners[c];
        (vx - ix * a + ox * b, vy - iy * a + oy * b)
    };
    let mut pb = PathBuilder::new();
    let (sx, sy) = pt(3, 0.0, a0);
    pb.move_to(sx, sy);
    for c in 0..4 {
        let p = pt(c, a0, 0.0);
        pb.line_to(p.0, p.1);
        for [a, b, d] in [
            [(a1, 0.0), (a2, a7), (a3, a4)],
            [(a5, a6), (a6, a5), (a4, a3)],
            [(a7, a2), (0.0, a1), (0.0, a0)],
        ] {
            let (p1, p2, p3) = (pt(c, a.0, a.1), pt(c, b.0, b.1), pt(c, d.0, d.1));
            pb.cubic_to(p1.0, p1.1, p2.0, p2.1, p3.0, p3.1);
        }
    }
    pb.close();
    pb.finish()
}

pub fn circle(cx: f32, cy: f32, r: f32) -> Option<Path> {
    PathBuilder::from_circle(cx, cy, r)
}

pub fn paint(color: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color);
    p.anti_alias = true;
    p
}

/// A glass rim follows the exact body path, including continuous corners.
/// Directional highlight opposite a much fainter glint prevents a uniform
/// white outline. This inexpensive material does not sample other windows.
pub fn glass_edge(pm: &mut Pixmap, path: &Path, px: f32, dark: bool, strength: f32) {
    let r = path.bounds();
    let stops = if dark { [0.46, 0.15, 0.04, 0.19] } else { [0.92, 0.39, 0.12, 0.56] };
    let Some(shader) = LinearGradient::new(
        Point::from_xy(r.left(), r.top()),
        Point::from_xy(r.left() + r.width() * 0.72, r.bottom()),
        [0.0, 0.24, 0.68, 1.0].into_iter().zip(stops)
            .map(|(at, a)| GradientStop::new(at, rgba(255, 255, 255, a * strength))).collect(),
        SpreadMode::Pad, Transform::identity(),
    ) else { return };
    let paint = Paint { shader, anti_alias: true, ..Paint::default() };
    let stroke = Stroke { width: px, ..Stroke::default() };
    pm.stroke_path(path, &paint, &stroke, Transform::identity(), None);
}

pub fn fill(pm: &mut Pixmap, path: &Path, color: Color) {
    pm.fill_path(path, &paint(color), FillRule::Winding, Transform::identity(), None);
}

pub fn fill_shader(pm: &mut Pixmap, path: &Path, shader: Shader) {
    let p = Paint { shader, anti_alias: true, ..Paint::default() };
    pm.fill_path(path, &p, FillRule::Winding, Transform::identity(), None);
}

pub fn stroke(pm: &mut Pixmap, path: &Path, color: Color, width: f32) {
    let s = Stroke { width, ..Stroke::default() };
    pm.stroke_path(path, &paint(color), &s, Transform::identity(), None);
}

pub fn stroke_round(pm: &mut Pixmap, path: &Path, color: Color, width: f32) {
    let s = Stroke {
        width,
        line_cap: tiny_skia::LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        ..Stroke::default()
    };
    pm.stroke_path(path, &paint(color), &s, Transform::identity(), None);
}

/// Fills an axis-aligned rectangle without anti-aliasing (hit areas, separators).
pub fn fill_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Color) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        let mut p = paint(color);
        p.anti_alias = false;
        pm.fill_rect(r, &p, Transform::identity(), None);
    }
}

// ---------------------------------------------------------------------------
// Blur

/// Three box blurs of radius `r` approximate a Gaussian with sigma ~ sqrt(r(r+1)).
pub fn box_radius_for_sigma(sigma: f32) -> usize {
    ((sigma * sigma + 0.25).sqrt() - 0.5).round().max(1.0) as usize
}

/// In-place separable box blur of an interleaved u8 buffer with `ch` channels.
pub fn box_blur(buf: &mut [u8], w: usize, h: usize, ch: usize, r: usize, passes: usize) {
    if r == 0 || w == 0 || h == 0 {
        return;
    }
    if ch == 4 && r == 3 {
        blur_rgba7(buf, w, h, passes);
        return;
    }
    let n = w.max(h) * ch;
    let mut src = vec![0u8; n];
    for _ in 0..passes {
        for y in 0..h {
            let row = &mut buf[y * w * ch..(y + 1) * w * ch];
            src[..w * ch].copy_from_slice(row);
            blur_line(&src[..w * ch], row, w, ch, r);
        }
        blur_columns(buf, w, h, ch, r);
    }
}

/// The two vibrancy levels both use a 7-pixel kernel. Seven independent
/// byte streams let LLVM vectorise the entire row (including division by
/// the constant 7). The largest biased sum is 7 * 255 + 3, safe in u16.
fn blur_rgba7(buf: &mut [u8], w: usize, h: usize, passes: usize) {
    #[inline]
    fn filter(dst: &mut [u8], taps: [&[u8]; 7]) {
        let [a, b, c, d, e, f, g] = taps;
        let n = dst.len();
        assert!(taps.iter().all(|row| row.len() >= n));
        for i in 0..n {
            let sum = a[i] as u16 + b[i] as u16 + c[i] as u16 + d[i] as u16 + e[i] as u16 + f[i] as u16 + g[i] as u16;
            dst[i] = ((sum + 3) / 7) as u8;
        }
    }

    let stride = w * 4;
    let mut tmp = vec![0; stride * h];
    let mut padded = vec![0; stride + 24];
    for _ in 0..passes {
        for (src, dst) in buf.chunks_exact(stride).zip(tmp.chunks_exact_mut(stride)) {
            for i in [0, 4, 8] {
                padded[i..i + 4].copy_from_slice(&src[..4]);
                padded[stride + 12 + i..stride + 16 + i].copy_from_slice(&src[stride - 4..]);
            }
            padded[12..stride + 12].copy_from_slice(src);
            filter(dst, std::array::from_fn(|i| &padded[i * 4..][..stride]));
        }
        for (y, dst) in buf[..stride * h].chunks_exact_mut(stride).enumerate() {
            filter(dst, std::array::from_fn(|i| {
                let row = (y + i).saturating_sub(3).min(h - 1);
                &tmp[row * stride..][..stride]
            }));
        }
    }
}

/// The vertical pass, row by row: one running sum per column keeps memory
/// access sequential (a column-at-a-time walk was most of the blur's cost).
fn blur_columns(buf: &mut [u8], w: usize, h: usize, ch: usize, r: usize) {
    let stride = w * ch;
    let win = (2 * r + 1) as u32;
    let last = h as isize - 1;
    let orig = buf.to_vec();
    let row = |y: isize| &orig[(y.clamp(0, last) as usize) * stride..][..stride];
    let mut sum = vec![0u32; stride];
    for i in -(r as isize)..=(r as isize) {
        for (s, &v) in sum.iter_mut().zip(row(i)) {
            *s += v as u32;
        }
    }
    for y in 0..h {
        let out = &mut buf[y * stride..][..stride];
        for (o, &s) in out.iter_mut().zip(&sum) {
            *o = ((s + win / 2) / win) as u8;
        }
        let (add, sub) = (row(y as isize + r as isize + 1), row(y as isize - r as isize));
        for ((s, &a), &b) in sum.iter_mut().zip(add).zip(sub) {
            *s = *s + a as u32 - b as u32;
        }
    }
}

fn blur_line(src: &[u8], dst: &mut [u8], n: usize, ch: usize, r: usize) {
    let win = (2 * r + 1) as u32;
    let last = n as isize - 1;
    for c in 0..ch {
        // Edges are clamped, so a blurred edge does not fade toward transparent.
        let at = |i: isize| -> u32 { src[(i.clamp(0, last) as usize) * ch + c] as u32 };
        let mut sum: u32 = 0;
        for i in -(r as isize)..=(r as isize) {
            sum += at(i);
        }
        for i in 0..n {
            dst[i * ch + c] = ((sum + win / 2) / win) as u8;
            sum += at(i as isize + r as isize + 1);
            sum -= at(i as isize - r as isize);
        }
    }
}

// ---------------------------------------------------------------------------
// Shadows

/// A blurred alpha mask of one rounded rect, drawn nine-slice style so a shadow
/// of any size costs one pass over its pixels and no blur at draw time.
pub struct ShadowTex {
    alpha: Vec<u8>,
    n: usize,
    pad: usize,
    edge: usize,
}

impl ShadowTex {
    pub fn new(radius: f32, sigma: f32) -> Self {
        let edge = (radius * C0).ceil() as usize + 2;
        let br = box_radius_for_sigma(sigma);
        let pad = br * 3 + 1;
        let core = 2 * edge + 1;
        let n = core + 2 * pad;
        let mut pm = Pixmap::new(n as u32, n as u32).expect("shadow size");
        if let Some(p) = squircle(pad as f32, pad as f32, core as f32, core as f32, radius) {
            fill(&mut pm, &p, Color::BLACK);
        }
        let mut alpha: Vec<u8> = pm.data().chunks_exact(4).map(|p| p[3]).collect();
        box_blur(&mut alpha, n, n, 1, br, 3);
        Self { alpha, n, pad, edge }
    }

    /// Draws the shadow of the shape rect `x, y, w, h`. The middle of the
    /// nine-slice is skipped: callers draw an opaque body over it, and every
    /// caller's offset is smaller than the corner extent, so it stays covered.
    pub fn draw(&self, pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Color) {
        let pad = self.pad as i32;
        let tx0 = x.round() as i32 - pad;
        let ty0 = y.round() as i32 - pad;
        let tw = w.round().max(1.0) as i32 + 2 * pad;
        let th = h.round().max(1.0) as i32 + 2 * pad;
        let n = self.n as i32;
        let lead = pad + self.edge as i32;
        let mid = lead;
        let map = |t: i32, total: i32| -> usize {
            // Small capsule buttons have no room for two full corner
            // patches. Meet at the midpoint instead of clipping the far side.
            let limit = lead.min((total + 1) / 2);
            if t < limit {
                t.min(n - 1) as usize
            } else if t >= total - limit {
                (t - (total - n)).clamp(0, n - 1) as usize
            } else {
                mid as usize
            }
        };
        let (pw, ph) = (pm.width() as i32, pm.height() as i32);
        let (cr, cg, cb, ca) = (color.red(), color.green(), color.blue(), color.alpha());
        let data = pm.data_mut();
        for ty in 0..th {
            let py = ty0 + ty;
            if py < 0 || py >= ph {
                continue;
            }
            let srow = map(ty, th) * self.n;
            let x_start = (-tx0).max(0);
            let x_end = tw.min(pw - tx0);
            let inner_row = ty >= lead && ty < th - lead;
            for tx in x_start..x_end {
                if inner_row && tx >= lead && tx < tw - lead {
                    continue;
                }
                let a = self.alpha[srow + map(tx, tw)];
                if a == 0 {
                    continue;
                }
                let sa = a as f32 / 255.0 * ca;
                let i = ((py * pw + tx0 + tx) * 4) as usize;
                blend_premul(&mut data[i..i + 4], cr * sa, cg * sa, cb * sa, sa);
            }
        }
    }
}

/// Source-over of a premultiplied float color (0..1) onto a premultiplied RGBA8 pixel.
#[inline]
pub fn blend_premul(px: &mut [u8], r: f32, g: f32, b: f32, a: f32) {
    let inv = 1.0 - a;
    px[0] = (r * 255.0 + px[0] as f32 * inv + 0.5).min(255.0) as u8;
    px[1] = (g * 255.0 + px[1] as f32 * inv + 0.5).min(255.0) as u8;
    px[2] = (b * 255.0 + px[2] as f32 * inv + 0.5).min(255.0) as u8;
    px[3] = (a * 255.0 + px[3] as f32 * inv + 0.5).min(255.0) as u8;
}

// ---------------------------------------------------------------------------
// Images

/// A premultiplied RGBA image with a mip chain, so heavy downscaling (256 px
/// icons drawn at 48 px) stays sharp without aliasing.
pub struct Image {
    levels: Vec<Pixmap>,
    dark: OnceCell<Vec<Pixmap>>,
    /// Transparent border around the content (fraction of the content size)
    /// holding a baked drop shadow.
    inset: f32,
}

impl Image {
    pub fn new(base: Pixmap) -> Self {
        let mut levels = vec![base];
        loop {
            let last = levels.last().expect("at least one level");
            if last.width() <= 24 || last.height() <= 24 {
                break;
            }
            let next = halve(last);
            levels.push(next);
        }
        Self { levels, dark: OnceCell::new(), inset: 0.0 }
    }

    /// An icon with its soft contact shadow baked in, so a frame draws it in one pass.
    pub fn with_shadow(base: Pixmap) -> Self {
        let (w, h) = (base.width() as usize, base.height() as usize);
        let pad = (w.max(h) as f32 * 0.07).ceil() as usize;
        let (nw, nh) = (w + 2 * pad, h + 2 * pad);
        let dy = (h as f32 * 0.03).round() as usize;
        let mut a = vec![0u8; nw * nh];
        for y in 0..h {
            if y + pad + dy >= nh {
                break;
            }
            for x in 0..w {
                a[(y + pad + dy) * nw + x + pad] = (base.data()[(y * w + x) * 4 + 3] as u32 * 72 / 255) as u8;
            }
        }
        box_blur(&mut a, nw, nh, 1, box_radius_for_sigma(w as f32 * 0.022), 3);
        let Some(mut out) = Pixmap::new(nw as u32, nh as u32) else { return Self::new(base) };
        for (px, v) in out.data_mut().chunks_exact_mut(4).zip(&a) {
            px[3] = *v;
        }
        out.draw_pixmap(pad as i32, pad as i32, base.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        let mut img = Self::new(out);
        img.inset = pad as f32 / w.max(h) as f32;
        img
    }

    /// From premultiplied RGBA8 pixels.
    pub fn from_rgba(width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        let size = tiny_skia::IntSize::from_wh(width, height)?;
        Some(Self::new(Pixmap::from_vec(data, size)?))
    }

    /// The full-size picture.
    pub fn base(&self) -> &Pixmap {
        &self.levels[0]
    }

    pub fn width(&self) -> u32 {
        self.levels[0].width()
    }

    pub fn has_shadow(&self) -> bool {
        self.inset > 0.0
    }

    fn pick(levels: &[Pixmap], size: f32) -> &Pixmap {
        let mut best = &levels[0];
        for l in levels {
            if l.width() as f32 >= size * 0.98 {
                best = l;
            }
        }
        best
    }

    /// The smallest prepared copy that is still sharp `size` px wide.
    pub(crate) fn level(&self, size: f32, darken: bool) -> &Pixmap {
        let levels = if darken { self.dark.get_or_init(|| self.levels.iter().map(darkened).collect()) } else { &self.levels };
        Self::pick(levels, size)
    }

    /// Draws the image scaled to `size` px (its larger side) with the top-left at `x, y`.
    pub fn draw(&self, pm: &mut Pixmap, x: f32, y: f32, size: f32, opacity: f32, darken: bool) {
        if size < 1.0 || opacity <= 0.0 {
            return;
        }
        let full = size * (1.0 + 2.0 * self.inset);
        let (x, y, size) = (x - size * self.inset, y - size * self.inset, full);
        let lvl = self.level(size, darken);
        let s = size / lvl.width().max(lvl.height()) as f32;
        let paint = PixmapPaint { opacity, quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
        pm.draw_pixmap(0, 0, lvl.as_ref(), &paint, Transform::from_row(s, 0.0, 0.0, s, x, y), None);
    }
}

pub(crate) fn halve(src: &Pixmap) -> Pixmap {
    let (w, h) = (src.width() as usize, src.height() as usize);
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = Pixmap::new(nw as u32, nh as u32).expect("mip size");
    let s = src.data();
    let d = out.data_mut();
    for y in 0..nh {
        for x in 0..nw {
            for c in 0..4 {
                let at = |xx: usize, yy: usize| s[((yy.min(h - 1)) * w + xx.min(w - 1)) * 4 + c] as u32;
                let v = at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1);
                d[(y * nw + x) * 4 + c] = ((v + 2) / 4) as u8;
            }
        }
    }
    out
}

fn darkened(src: &Pixmap) -> Pixmap {
    let mut out = src.clone();
    for px in out.data_mut().chunks_exact_mut(4) {
        for c in &mut px[..3] {
            // A held dock icon is multiplied by about 0.5 (measured on macOS 26).
            *c = (*c as u32 * 128 / 255) as u8;
        }
    }
    out
}

/// Writes a constant premultiplied pixel into a rectangle without blending.
/// Used for the invisible alpha-1 hit areas, which are drawn on a cleared surface.
pub fn put_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, px: [u8; 4]) {
    let (pw, ph) = (pm.width() as i32, pm.height() as i32);
    let x0 = (x.floor() as i32).clamp(0, pw);
    let x1 = ((x + w).ceil() as i32).clamp(0, pw);
    let y0 = (y.floor() as i32).clamp(0, ph);
    let y1 = ((y + h).ceil() as i32).clamp(0, ph);
    if x0 >= x1 {
        return;
    }
    let data = pm.data_mut();
    for yy in y0..y1 {
        let row = &mut data[((yy * pw + x0) * 4) as usize..((yy * pw + x1) * 4) as usize];
        for p in row.chunks_exact_mut(4) {
            p.copy_from_slice(&px);
        }
    }
}

/// Fills `path` with pixels of `src`, which is aligned with the target.
pub fn fill_from(pm: &mut Pixmap, path: &Path, src: &Pixmap) {
    let shader = tiny_skia::Pattern::new(src.as_ref(), tiny_skia::SpreadMode::Pad, FilterQuality::Nearest, 1.0, Transform::identity());
    fill_shader(pm, path, shader);
}

// ---------------------------------------------------------------------------
// macOS 26 icon shape

/// Downscales by halving (a box filter, sharp and alias-free), then one
/// bicubic step, so the larger side is at most `max` px.
pub fn shrink(src: &Pixmap, max: u32) -> Pixmap {
    let mut cur = src.clone();
    while cur.width().max(cur.height()) >= max * 2 {
        cur = halve(&cur);
    }
    let side = cur.width().max(cur.height());
    if side <= max {
        return cur;
    }
    let k = max as f32 / side as f32;
    let (w, h) = (((cur.width() as f32 * k).round() as u32).max(1), ((cur.height() as f32 * k).round() as u32).max(1));
    let Some(mut out) = Pixmap::new(w, h) else { return cur };
    let paint = PixmapPaint { quality: FilterQuality::Bicubic, ..PixmapPaint::default() };
    out.draw_pixmap(0, 0, cur.as_ref(), &paint, Transform::from_scale(k, k), None);
    out
}

/// A program without a large icon: Windows puts its small one, unscaled, in
/// the middle of an empty canvas with a faint frame at the edge. The small
/// icon alone then, as a square of RGBA pixels.
pub fn unframe(w: u32, h: u32, rgba: &[u8]) -> Option<(u32, Vec<u8>)> {
    let side = w as usize;
    if w != h || side < 96 || rgba.len() != side * side * 4 {
        return None;
    }
    let edge = side / 12;
    let (mut l, mut t, mut r, mut b) = (side, side, 0, 0);
    for y in edge..side - edge {
        for x in edge..side - edge {
            if rgba[(y * side + x) * 4 + 3] > 8 {
                (l, t, r, b) = (l.min(x), t.min(y), r.max(x + 1), b.max(y + 1));
            }
        }
    }
    let size = r.saturating_sub(l).max(b.saturating_sub(t));
    // 64 of 256 px is the largest that Windows leaves unscaled.
    if size < 8 || size * 10 > side * 3 {
        return None;
    }
    let (cx, cy) = (l + r, t + b);
    if cx.abs_diff(side) > side / 5 || cy.abs_diff(side) > side / 5 {
        return None;
    }
    let (x0, y0) = ((cx - size) / 2, (cy - size) / 2);
    let out = (y0..y0 + size).flat_map(|y| &rgba[(y * side + x0) * 4..(y * side + x0 + size) * 4]).copied().collect();
    Some((size as u32, out))
}

pub struct MacIcon {
    pub pixmap: Pixmap,
    /// Cut from a full-bleed tile (draw with the dock's tile shadow); otherwise
    /// free-standing art with its own shadow baked in.
    pub tile: bool,
}

/// Fits an app icon into the macOS 26 icon grid, on a square canvas of
/// `src`'s larger side. Icons that already fill a square tile are cut to the
/// squircle; any other shape (round logos, glyphs with transparency) stands
/// free, without a plate: its visible bounds fill the grid's 824/1024 content
/// box, with a soft drop shadow under it.
pub fn mac_icon(src: &Pixmap) -> Option<MacIcon> {
    let (w, h) = (src.width() as usize, src.height() as usize);
    let n = w.max(h) as f32;
    let data = src.data();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
    for y in 0..h {
        for x in 0..w {
            if data[(y * w + x) * 4 + 3] > 24 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (bw, bh) = ((x1 - x0) as f32, (y1 - y0) as f32);
    let mut opaque = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            if data[(y * w + x) * 4 + 3] > 200 {
                opaque += 1;
            }
        }
    }
    let fill = opaque as f32 / (bw * bh);
    let square = (bw / bh - 1.0).abs() < 0.08;
    let tile = square && bw.min(bh) >= n * 0.6 && fill >= 0.86;

    // Apple's grid: the shape is 824/1024 of the canvas, corner radius 0.225 of it.
    let size = n * 0.805;
    let inset = (n - size) / 2.0;
    let mut out = Pixmap::new(n as u32, n as u32)?;
    let quality = PixmapPaint { quality: FilterQuality::Bicubic, ..PixmapPaint::default() };
    if !tile {
        let k = size / bw.max(bh);
        let t = Transform::from_row(k, 0.0, 0.0, k, n / 2.0 - (x0 as f32 + bw / 2.0) * k, n / 2.0 - (y0 as f32 + bh / 2.0) * k);
        out.draw_pixmap(0, 0, src.as_ref(), &quality, t, None);
        // The Dock's shadow under free-standing art, in points of a 52 pt icon:
        // 0.5 pt down, about 1.75 pt of blur, black at 25%.
        let pt = n / 52.0;
        return Some(MacIcon { pixmap: drop_shadow(&out, 0.5 * pt, 0.9 * pt, 0.25), tile: false });
    }
    let shape = squircle(inset, inset, size, size, size * 0.225)?;
    let mut mask = tiny_skia::Mask::new(n as u32, n as u32)?;
    mask.fill_path(&shape, FillRule::Winding, true, Transform::identity());
    // A hair larger than the shape, so the tile's own corners never show inside ours.
    let k = size * 1.02 / bw.min(bh);
    let o = inset - size * 0.01;
    let t = Transform::from_row(k, 0.0, 0.0, k, o - x0 as f32 * k, o - y0 as f32 * k);
    out.draw_pixmap(0, 0, src.as_ref(), &quality, t, Some(&mask));
    // The faint light edge of macOS 26 icons, kept inside the shape: about
    // one device pixel where the dock draws the canvas at 52-104 px.
    let ew = n / 100.0;
    if let Some(edge) = squircle(inset + ew / 2.0, inset + ew / 2.0, size - ew, size - ew, size * 0.225 - ew / 2.0) {
        stroke(&mut out, &edge, rgba(255, 255, 255, 0.22), ew);
    }
    Some(MacIcon { pixmap: out, tile: true })
}

/// `art` over a blurred black copy of its alpha, moved `dy` px down.
fn drop_shadow(art: &Pixmap, dy: f32, sigma: f32, opacity: f32) -> Pixmap {
    let (w, h) = (art.width() as usize, art.height() as usize);
    let dy = dy.round() as usize;
    let mut a = vec![0u8; w * h];
    for y in dy..h {
        for x in 0..w {
            a[y * w + x] = (art.data()[((y - dy) * w + x) * 4 + 3] as f32 * opacity) as u8;
        }
    }
    box_blur(&mut a, w, h, 1, box_radius_for_sigma(sigma), 3);
    let mut out = art.clone();
    for (px, &s) in out.data_mut().chunks_exact_mut(4).zip(&a) {
        // Shadow under the art: dst-over of black at alpha s.
        let inv = 255 - px[3] as u32;
        px[3] = (px[3] as u32 + (s as u32 * inv + 127) / 255) as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_icon_leaves_its_empty_canvas() {
        let canvas = |side: usize, from: usize, to: usize, frame: bool| {
            let mut px = vec![0u8; side * side * 4];
            for y in 0..side {
                for x in 0..side {
                    let ring = frame && (x == 1 || y == 1 || x == side - 2 || y == side - 2);
                    if ring || ((from..to).contains(&x) && (from..to).contains(&y)) {
                        px[(y * side + x) * 4..][..4].copy_from_slice(&[x as u8, y as u8, 7, 255]);
                    }
                }
            }
            px
        };
        for frame in [false, true] {
            let (side, px) = unframe(256, 256, &canvas(256, 104, 152, frame)).expect("48 px in 256");
            assert_eq!((side, px.len()), (48, 48 * 48 * 4));
            assert_eq!(px[..4], [104, 104, 7, 255]);
        }
        // A real large icon, an empty one and a small canvas stay as they are.
        assert!(unframe(256, 256, &canvas(256, 40, 216, true)).is_none());
        assert!(unframe(256, 256, &canvas(256, 0, 0, true)).is_none());
        assert!(unframe(48, 48, &canvas(48, 20, 28, false)).is_none());
    }

    fn red_disc() -> Pixmap {
        let mut src = Pixmap::new(256, 256).unwrap();
        if let Some(c) = circle(128.0, 128.0, 60.0) {
            fill(&mut src, &c, rgba(255, 0, 0, 1.0));
        }
        src
    }

    #[test]
    fn logo_icon_stands_free_filling_the_grid() {
        let out = mac_icon(&red_disc()).unwrap();
        assert!(!out.tile);
        let px = |x: u32, y: u32| out.pixmap.pixel(x, y).unwrap();
        // No plate: the canvas corners and the grid box corners stay empty.
        assert_eq!(px(2, 2).alpha(), 0);
        assert_eq!(px(30, 30).alpha(), 0);
        let red: Vec<u32> = (0..256).filter(|&x| px(x, 128).demultiply().red() > 200 && px(x, 128).alpha() > 128).collect();
        let span = (red.last().unwrap() - red[0] + 1) as f32 / 256.0;
        assert!((span - 0.805).abs() < 0.015, "art span {span}");
        let mid = (red.last().unwrap() + red[0]) as f32 / 2.0;
        assert!((mid - 127.5).abs() <= 1.0, "centre {mid}");
    }

    #[test]
    fn free_icon_has_a_soft_shadow_below() {
        let out = mac_icon(&red_disc()).unwrap().pixmap;
        // Just outside the disc: darker below than above, and faint.
        let (top, bottom) = (out.pixel(128, 23).unwrap(), out.pixel(128, 233).unwrap());
        assert!(bottom.alpha() > top.alpha(), "{top:?} {bottom:?}");
        assert!(bottom.alpha() < 80 && bottom.red() == 0, "{bottom:?}");
        assert_eq!(out.pixel(128, 250).unwrap().alpha(), 0);
    }

    #[test]
    fn fast_vibrancy_blur_is_bit_exact_even_for_tiny_inputs() {
        for (w, h) in [(1, 1), (2, 5), (9, 1), (1, 10), (151, 37)] {
            let mut reference: Vec<u8> = (0..w * h * 4).map(|i| (i * 227 + i / 3) as u8).collect();
            let mut optimized = reference.clone();
            for _ in 0..3 {
                for row in reference.chunks_exact_mut(w * 4) {
                    let original = row.to_vec();
                    blur_line(&original, row, w, 4, 3);
                }
                blur_columns(&mut reference, w, h, 4, 3);
                box_blur(&mut optimized, w, h, 4, 3, 1);
                assert_eq!(optimized, reference);
            }
        }
    }

    #[test]
    fn full_bleed_tile_is_cut_to_the_squircle() {
        let mut src = Pixmap::new(256, 256).unwrap();
        src.fill(rgba(0, 120, 255, 1.0));
        let out = mac_icon(&src).unwrap();
        assert!(out.tile);
        assert_eq!(out.pixmap.pixel(26, 26).unwrap().alpha(), 0);
        assert_eq!(out.pixmap.pixel(128, 128).unwrap().alpha(), 255);
        assert_eq!(out.pixmap.pixel(128, 12).unwrap().alpha(), 0);
    }

    #[test]
    fn shrink_limits_the_larger_side() {
        let src = Pixmap::new(1024, 1000).unwrap();
        let s = shrink(&src, 256);
        assert_eq!((s.width(), s.height()), (256, 250));
        assert_eq!(shrink(&Pixmap::new(100, 100).unwrap(), 256).width(), 100);
        assert_eq!(shrink(&Pixmap::new(300, 300).unwrap(), 256).width(), 256);
    }
}
