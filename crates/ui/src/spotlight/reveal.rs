//! Search is composited over transparency, not over the old frame. A single
//! top-centred transform serves both the layer and pointer coordinates.

use tiny_skia::Pixmap;

pub(super) struct Pose {
    zoom: f32,
    dx: f32,
    dy: f32,
    alpha: f32,
}

impl Pose {
    pub fn new(cx: f32, top: f32, scale: f32, alpha: f32) -> Self {
        let shrink = 0.04 * (1.0 - alpha);
        Self { zoom: 1.0 - shrink, dx: cx * shrink, dy: top * shrink + 7.0 * scale * (1.0 - alpha), alpha }
    }

    pub fn inverse(&self, x: f32, y: f32) -> (f32, f32) {
        ((x - self.dx) / self.zoom, (y - self.dy) / self.zoom)
    }

    /// Bilinear sampling at pixel centres. No separate shader transform,
    /// path rasterization or source-over blend. The outer texels are clear.
    pub fn draw(&self, layer: &Pixmap, height: u32, dst: &mut Pixmap) {
        let (w, h) = (layer.width() as usize, height as usize);
        let stride = w * 4;
        if w < 2 || h < 2 {
            dst.data_mut().fill(0);
            return;
        }
        let tap = |v: f32, size: usize| {
            let x = (v - 0.5).clamp(0.0, (size - 1) as f32);
            let i = (x as usize).min(size - 2);
            (i, x - i as f32)
        };
        let cols: Vec<_> = (0..w).map(|x| {
            let (i, f) = tap(self.inverse(x as f32 + 0.5, 0.0).0, w);
            (4 * i, (f * 256.0).round() as u64)
        }).collect();
        let end = ((h as f32 * self.zoom + self.dy).ceil() as usize).min(dst.height() as usize);
        let (body, rest) = dst.data_mut().split_at_mut(stride * end);
        rest.fill(0);
        let opacity = (self.alpha * 256.0).round() as u64;
        for (y, row) in body.chunks_exact_mut(stride).enumerate() {
            let (j, f) = tap(self.inverse(0.0, y as f32 + 0.5).1, h);
            let (top, bottom) = layer.data()[j * stride..(j + 2) * stride].split_at(stride);
            let below = (f * opacity as f32).round() as u64;
            for (dst, &(i, right)) in row.chunks_exact_mut(4).zip(&cols) {
                let a = horizontal(&top[i..i + 8], right);
                let b = horizontal(&bottom[i..i + 8], right);
                let pixel = normalized(a * (opacity - below) + b * below);
                dst.copy_from_slice(&((pixel | pixel >> 24) as u32).to_le_bytes());
            }
        }
    }
}

// Four 16-bit lanes: R, B, G, A. The weights sum to <=256, so even
// 255 * 256 + 128 fits. Apply identical weights to premultiplied RGBA.
const LANES: u64 = 0x00ff_00ff_00ff_00ff;

#[inline]
fn normalized(v: u64) -> u64 {
    ((v + 0x0080_0080_0080_0080) >> 8) & LANES
}

#[inline]
fn horizontal(pair: &[u8], right: u64) -> u64 {
    let channels = |p: u64| (p | (p << 24)) & LANES;
    let both = u64::from_le_bytes(pair.try_into().unwrap());
    let left = channels(both & 0xffff_ffff);
    let next = channels(both >> 32);
    normalized(left * (256 - right) + next * right)
}

/// Fade the last few pixels of the soft black shadow to transparent
/// before resampling, so the layer never reveals a rectangular cutoff.
pub(super) fn feather_shadow(pm: &mut Pixmap, scale: f32) {
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let n = ((9.0 * scale).ceil() as usize).min(w / 2).min(h / 2);
    for (y, row) in pm.data_mut().chunks_exact_mut(4 * w).enumerate() {
        let d = y.min(h - y - 1);
        if d < n {
            for a in row[3..].iter_mut().step_by(4) {
                *a = (*a as usize * d / n) as u8;
            }
        }
        for x in 0..n {
            for i in [x, w - x - 1] {
                let a = &mut row[4 * i + 3];
                *a = (*a as usize * x / n) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_sampler_matches_premultiplied_reference() {
        let mut src = Pixmap::new(73, 39).unwrap();
        let mut dst = src.clone();
        for (i, p) in src.data_mut().chunks_exact_mut(4).enumerate() {
            let a = (i * 43) as u8;
            p.copy_from_slice(&[a, a / 3, a / 2, a]);
        }
        for alpha in [0.0, 0.125, 0.321, 0.8, 0.999, 1.0] {
            let pose = Pose::new(36.5, 6.0, 1.25, alpha);
            pose.draw(&src, src.height(), &mut dst);
            for y in 12..38 {
                for x in 3..70 {
                    let (u, v) = pose.inverse(x as f32 + 0.5, y as f32 + 0.5);
                    let (u, v) = (u - 0.5, v - 0.5);
                    let p = (y * 73 + x) * 4;
                    let rgba = &dst.data()[p..p + 4];
                    for (ch, &actual) in rgba.iter().enumerate() {
                        assert!(actual <= rgba[3]);
                        let at = |i, j| src.data()[((v as usize + j) * 73 + u as usize + i) * 4 + ch] as f32;
                        let row = |j| at(0, j) * (1.0 - u.fract()) + at(1, j) * u.fract();
                        let expected = alpha * (row(0) * (1.0 - v.fract()) + row(1) * v.fract());
                        assert!((actual as f32 - expected).abs() <= 2.0);
                    }
                }
            }
            if alpha == 1.0 {
                assert_eq!(src.data(), dst.data());
            }
        }
    }
}
