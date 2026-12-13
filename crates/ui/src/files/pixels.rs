//! Pixel-aligned compositing for Finder's already-rasterized preview sheets.
//! The client is opaque RGBA and the source cache is premultiplied RGBA.
//! There's no sampling or color conversion needed for a translation.

use tiny_skia::Pixmap;

#[inline]
fn product(value: u8, weight: u8) -> u8 {
    let v = u16::from(value) * u16::from(weight) + 128;
    ((v + (v >> 8)) >> 8) as u8
}

fn scalar_over(dst: &mut [u8], src: &[u8], opacity: u8) {
    for (out, pixel) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let a = product(pixel[3], opacity);
        if a == 0 { continue; }
        let keep = 255 - a;
        for i in 0..3 {
            out[i] = product(pixel[i], opacity) + product(out[i], keep);
        }
    }
}

/// Apply a retained, pixel-aligned premultiplied layer over the opaque
/// Finder content. The blend is clipped on all four sides.
pub(super) fn over(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32, opacity: f32) {
    let opacity = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    if opacity == 0 { return; }
    let (dw, dh, sw, sh) = (dst.width() as i32, dst.height() as i32, src.width() as i32, src.height() as i32);
    let (x0, x1) = (0.max(x), dw.min(x.saturating_add(sw)));
    let (y0, y1) = (0.max(y), dh.min(y.saturating_add(sh)));
    if x0 >= x1 || y0 >= y1 { return; }
    let width = (x1 - x0) as usize * 4;
    let (dst, src) = (dst.data_mut(), src.data());
    for row in y0..y1 {
        let d = (row as usize * dw as usize + x0 as usize) * 4;
        let s = ((row - y) as usize * sw as usize + (x0 - x) as usize) * 4;
        over_row(&mut dst[d..d + width], &src[s..s + width], opacity);
    }
}

pub(super) fn dim(dst: &mut Pixmap, opacity: f32) {
    let keep = 255 - (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    if keep == 255 { return; }
    let dst = dst.data_mut();
    let used = simd_dim(dst, keep);
    for p in dst[used..].chunks_exact_mut(4) {
        for c in &mut p[..3] { *c = product(*c, keep); }
    }
}

fn over_row(dst: &mut [u8], src: &[u8], opacity: u8) {
    let i = simd_over(dst, src, opacity);
    scalar_over(&mut dst[i..], &src[i..], opacity);
}

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn scale_u16(v: __m128i, w: __m128i) -> __m128i {
    unsafe {
        let n = _mm_add_epi16(_mm_mullo_epi16(v, w), _mm_set1_epi16(128));
        _mm_srli_epi16::<8>(_mm_add_epi16(n, _mm_srli_epi16::<8>(n)))
    }
}

#[cfg(target_arch = "x86_64")]
fn simd_over(dst: &mut [u8], src: &[u8], opacity: u8) -> usize {
    let len = dst.len().min(src.len()) & !15;
    // SAFETY: SSE2 is a baseline x86_64 feature. The complete 16-byte
    // chunks are inside both slices and load/store allow unaligned data.
    unsafe {
        let zero = _mm_setzero_si128();
        let ones = _mm_set1_epi16(255);
        let opacity = _mm_set1_epi16(i16::from(opacity));
        let blend = |s, d| {
            let s = scale_u16(s, opacity);
            let alpha = _mm_shufflehi_epi16::<255>(_mm_shufflelo_epi16::<255>(s));
            _mm_add_epi16(s, scale_u16(d, _mm_sub_epi16(ones, alpha)))
        };
        for i in (0..len).step_by(16) {
            let sp = _mm_loadu_si128(src.as_ptr().add(i).cast());
            let dp = _mm_loadu_si128(dst.as_ptr().add(i).cast());
            let lo = blend(_mm_unpacklo_epi8(sp, zero), _mm_unpacklo_epi8(dp, zero));
            let hi = blend(_mm_unpackhi_epi8(sp, zero), _mm_unpackhi_epi8(dp, zero));
            _mm_storeu_si128(dst.as_mut_ptr().add(i).cast(), _mm_packus_epi16(lo, hi));
        }
    }
    len
}

#[cfg(target_arch = "x86_64")]
fn simd_dim(dst: &mut [u8], keep: u8) -> usize {
    let len = dst.len() & !15;
    // SAFETY: the same x86_64 and slice bounds as simd_over.
    unsafe {
        let zero = _mm_setzero_si128();
        let keep = _mm_setr_epi16(i16::from(keep), i16::from(keep), i16::from(keep), 255,
                                 i16::from(keep), i16::from(keep), i16::from(keep), 255);
        for i in (0..len).step_by(16) {
            let p = _mm_loadu_si128(dst.as_ptr().add(i).cast());
            let lo = scale_u16(_mm_unpacklo_epi8(p, zero), keep);
            let hi = scale_u16(_mm_unpackhi_epi8(p, zero), keep);
            _mm_storeu_si128(dst.as_mut_ptr().add(i).cast(), _mm_packus_epi16(lo, hi));
        }
    }
    len
}

#[cfg(not(target_arch = "x86_64"))]
fn simd_over(_dst: &mut [u8], _src: &[u8], _opacity: u8) -> usize { 0 }

#[cfg(not(target_arch = "x86_64"))]
fn simd_dim(_dst: &mut [u8], _keep: u8) -> usize { 0 }

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::Color;

    #[test]
    fn fast_layer_matches_a_scalar_source_over_at_every_opacity() {
        let mut src = vec![0u8; 113 * 4];
        let mut dst = vec![0u8; src.len()];
        for (i, (s, d)) in src.chunks_exact_mut(4).zip(dst.chunks_exact_mut(4)).enumerate() {
            s[3] = (i * 13) as u8;
            s[0] = product((i * 35) as u8, s[3]);
            s[1] = product((i * 21) as u8, s[3]);
            s[2] = s[3] / 3;
            d.copy_from_slice(&[(i * 11) as u8, (i * 89) as u8, (i * 243) as u8, 255]);
        }
        for opacity in 0..=255 {
            let (mut reference, mut actual) = (dst.clone(), dst.clone());
            scalar_over(&mut reference, &src, opacity);
            over_row(&mut actual, &src, opacity);
            assert_eq!(reference, actual);
        }
    }

    #[test]
    fn clipping_keeps_exact_bounds_and_opaque_alpha() {
        let mut dst = Pixmap::new(9, 8).unwrap();
        dst.fill(Color::WHITE);
        let mut src = Pixmap::new(4, 5).unwrap();
        src.fill(Color::BLACK);
        over(&mut dst, &src, -2, 6, 1.0);
        dim(&mut dst, 0.25);
        for (y, row) in dst.data().chunks_exact(9 * 4).enumerate() {
            for (x, p) in row.chunks_exact(4).enumerate() {
                let v = if y >= 6 && x < 2 { 0 } else { 191 };
                assert_eq!(p, [v,v,v,255]);
            }
        }
    }
}
