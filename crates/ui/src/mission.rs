//! Mission Control and App Exposé: where the windows go, how they get there
//! and what is drawn over the hovered one. The host shows the windows
//! themselves as DWM thumbnails.
//!
//! No Tahoe measurement of Mission Control exists in the reference specs: the
//! gaps, the 0.3 s ease-out, the outline and the title pill are our choices.

use tiny_skia::{Color, Pixmap};

use crate::anim::{self, Tween};
use crate::gfx::{self, rgba};
use crate::scale::Rect;
use crate::text::Weight;
use crate::{Ctx, WinRect};

pub const DURATION_S: f32 = 0.3;
/// The row of minimized windows in App Exposé, as a part of the height.
const STRIP: f32 = 0.2;

/// Rows of windows at scale `k`, top to bottom, with the lowest total height;
/// `None` if they do not fit. `order` is top to bottom, a row is a run of it.
fn rows(w: &[Rect], order: &[usize], area: Rect, gap: f32, k: f32) -> Option<Vec<std::ops::Range<usize>>> {
    let n = order.len();
    // best[i]: (height of the first i windows, width of the widest row, start of the last row).
    let mut best = vec![(f32::INFINITY, 0.0f32, 0usize); n + 1];
    best[0] = (-gap, 0.0, 0);
    for i in 1..=n {
        let (mut width, mut height) = (-gap, 0.0f32);
        for j in (0..i).rev() {
            let r = w[order[j]];
            width += r.w * k + gap;
            height = height.max(r.h * k);
            if width > area.w {
                break;
            }
            let total = best[j].0 + gap + height;
            let widest = best[j].1.max(width);
            // Of equally low arrangements, the most even rows.
            if total < best[i].0 - 0.01 || (total < best[i].0 + 0.01 && widest < best[i].1) {
                best[i] = (total, widest, j);
            }
        }
    }
    if best[n].0 > area.h {
        return None;
    }
    let mut out = Vec::new();
    let mut i = n;
    while i > 0 {
        out.push(best[i].2..i);
        i = best[i].2;
    }
    out.reverse();
    Some(out)
}

/// Non-overlapping places inside `area` for `windows`, in the same order: one
/// common scale (never above 1), so sizes stay in proportion, and windows that
/// were above or left of others stay so.
pub fn arrange(windows: &[Rect], area: Rect, gap: f32) -> Vec<Rect> {
    let n = windows.len();
    if n == 0 {
        return Vec::new();
    }
    // Small areas or many windows: the gaps alone must still fit in one row.
    let gap = gap.min(area.w.min(area.h) / n as f32);
    let cx = |i: usize| windows[i].x + windows[i].w / 2.0;
    let cy = |i: usize| windows[i].y + windows[i].h / 2.0;
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| cy(a).total_cmp(&cy(b)).then(cx(a).total_cmp(&cx(b))).then(a.cmp(&b)));

    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    let mut fit = rows(windows, &order, area, gap, 1.0).map(|r| (1.0, r));
    if fit.is_none() {
        for _ in 0..24 {
            let k = (lo + hi) / 2.0;
            match rows(windows, &order, area, gap, k) {
                Some(r) => {
                    lo = k;
                    fit = Some((k, r));
                }
                None => hi = k,
            }
        }
    }
    let Some((k, rows)) = fit else { return vec![Rect { x: area.x, y: area.y, w: 0.0, h: 0.0 }; n] };

    let height = |r: &std::ops::Range<usize>| order[r.clone()].iter().map(|&i| windows[i].h * k).fold(0.0, f32::max);
    let total: f32 = rows.iter().map(height).sum::<f32>() + gap * (rows.len() - 1) as f32;
    let mut y = area.y + (area.h - total) / 2.0;
    let mut out = vec![Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }; n];
    for r in &rows {
        let h = height(r);
        let mut row: Vec<usize> = order[r.clone()].to_vec();
        row.sort_by(|&a, &b| cx(a).total_cmp(&cx(b)).then(a.cmp(&b)));
        let width: f32 = row.iter().map(|&i| windows[i].w * k).sum::<f32>() + gap * (row.len() - 1) as f32;
        let mut x = area.x + (area.w - width) / 2.0;
        for i in row {
            let (w, wh) = (windows[i].w * k, windows[i].h * k);
            out[i] = Rect { x, y: y + (h - wh) / 2.0, w, h: wh };
            x += w + gap;
        }
        y += h + gap;
    }
    out
}

/// App Exposé: the shown windows, and the minimized ones in a smaller row below.
pub fn arrange_expose(shown: &[Rect], minimized: &[Rect], area: Rect, gap: f32) -> (Vec<Rect>, Vec<Rect>) {
    if minimized.is_empty() {
        return (arrange(shown, area, gap), Vec::new());
    }
    if shown.is_empty() {
        return (Vec::new(), arrange(minimized, area, gap));
    }
    let strip = area.h * STRIP;
    let main = Rect { h: area.h - strip - gap, ..area };
    let below = Rect { y: main.y + main.h + gap, h: strip, ..area };
    let placed = arrange(shown, main, gap);
    // Never drawn at a larger scale than the windows above.
    let k = if shown[0].w > 0.0 { placed[0].w / shown[0].w } else { 1.0 };
    let small: Vec<Rect> = minimized.iter().map(|r| Rect { w: r.w * k, h: r.h * k, ..*r }).collect();
    (placed, arrange(&small, below, gap))
}

/// Opening and closing, reversible at any moment, without overshoot.
pub struct Motion {
    p: Tween,
    open: bool,
    /// Reduce motion: the windows are in place and only fade.
    pub reduced: bool,
}

impl Motion {
    pub fn new(reduced: bool) -> Self {
        let mut m = Self { p: Tween::new(0.0), open: false, reduced };
        m.set_open(true);
        m
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        self.p.to(if open { 1.0 } else { 0.0 }, DURATION_S, anim::ease_out);
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn step(&mut self, dt: f32) {
        self.p.step(dt);
    }

    pub fn animating(&self) -> bool {
        !self.p.settled()
    }

    pub fn closed(&self) -> bool {
        !self.open && self.p.settled()
    }

    /// Opacity of the backdrop (1 unless motion is reduced).
    pub fn fade(&self) -> f32 {
        if self.reduced { self.p.value } else { 1.0 }
    }

    /// How far along the windows are between their real places and the layout.
    pub fn progress(&self) -> f32 {
        self.p.value
    }

    pub fn place(&self, real: Rect, slot: Rect) -> Rect {
        let p = if self.reduced { 1.0 } else { self.p.value };
        let at = |a: f32, b: f32| a + (b - a) * p;
        Rect { x: at(real.x, slot.x), y: at(real.y, slot.y), w: at(real.w, slot.w), h: at(real.h, slot.h) }
    }
}

// Points.
const RING: f32 = 4.0;
const RING_RADIUS: f32 = 10.0;
const PILL_H: f32 = 24.0;
const PILL_PAD: f32 = 10.0;
const PILL_INSET: f32 = 8.0;
const FONT: f32 = 13.0;
/// A title may be wider than a tiny window, up to this.
const PILL_MIN_ROOM: f32 = 180.0;

/// The outline and title of the hovered window: where the overlay goes (screen
/// px) and its picture.
pub fn hover(ctx: &Ctx, slot: Rect, title: &str, s: f32) -> (WinRect, Option<Pixmap>) {
    let fs = FONT * s;
    let room = (slot.w - 2.0 * PILL_INSET * s).max(PILL_MIN_ROOM * s) - 2.0 * PILL_PAD * s;
    let title = ctx.text.ellipsize(title, fs, Weight::Medium, room);
    let tw = ctx.text.measure(&title, fs, Weight::Medium);
    let pill_w = if title.is_empty() { 0.0 } else { (tw + 2.0 * PILL_PAD * s).ceil() };
    let out = (RING * s).ceil() + 1.0;
    let half = (slot.w / 2.0 + out).max(pill_w / 2.0 + 1.0).ceil();
    let cx = slot.x + slot.w / 2.0;
    let r = WinRect {
        x: (cx - half).floor() as i32,
        y: (slot.y - out).floor() as i32,
        w: (2.0 * half) as i32 + 1,
        h: (slot.h + 2.0 * out).ceil() as i32 + 1,
    };
    let Some(mut pm) = Pixmap::new(r.w.max(1) as u32, r.h.max(1) as u32) else { return (r, None) };
    let (x, y) = (slot.x - r.x as f32, slot.y - r.y as f32);
    let ring = RING * s;
    if let Some(p) = gfx::squircle(x - ring / 2.0, y - ring / 2.0, slot.w + ring, slot.h + ring, RING_RADIUS * s) {
        gfx::stroke(&mut pm, &p, ctx.theme.accent(), ring);
    }
    if pill_w > 0.0 {
        let h = PILL_H * s;
        let px = cx - r.x as f32 - pill_w / 2.0;
        // Near the bottom edge of the window; centred on one too low for that.
        let py = y + (slot.h - h - PILL_INSET * s).max((slot.h - h) / 2.0).max(0.0);
        if let Some(p) = gfx::squircle(px, py, pill_w, h, 8.0 * s) {
            gfx::fill(&mut pm, &p, ctx.theme.tooltip());
            let edge = if ctx.theme.dark { rgba(255, 255, 255, 0.16) } else { rgba(0, 0, 0, 0.14) };
            gfx::stroke(&mut pm, &p, edge, 1.0);
        }
        let base = (py + h / 2.0 + ctx.text.cap_height(fs) / 2.0).round();
        let color: Color = ctx.theme.label();
        ctx.text.draw(&mut pm, &title, (px + PILL_PAD * s).round(), base, fs, Weight::Medium, color, None);
    }
    (r, Some(pm))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 32.0, y: 56.0, w: 1856.0, h: 900.0 };

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    fn check(input: &[Rect], out: &[Rect], area: Rect) {
        assert_eq!(input.len(), out.len());
        for (i, (a, b)) in input.iter().zip(out).enumerate() {
            assert!(b.w > 0.0 && b.h > 0.0, "{i} vanished");
            assert!(b.w <= a.w + 0.01 && b.h <= a.h + 0.01, "{i} enlarged: {a:?} -> {b:?}");
            assert!((b.w / b.h - a.w / a.h).abs() < 0.001 * (a.w / a.h), "{i} distorted");
            assert!(
                b.x >= area.x - 0.5 && b.y >= area.y - 0.5 && b.x + b.w <= area.x + area.w + 0.5 && b.y + b.h <= area.y + area.h + 0.5,
                "{i} outside: {b:?}"
            );
            for (j, c) in out.iter().enumerate().skip(i + 1) {
                let apart = b.x + b.w <= c.x + 0.01 || c.x + c.w <= b.x + 0.01 || b.y + b.h <= c.y + 0.01 || c.y + c.h <= b.y + 0.01;
                assert!(apart, "{i} overlaps {j}: {b:?} {c:?}");
            }
        }
    }

    #[test]
    fn any_number_of_any_shapes_fits_without_overlap() {
        let mut seed = 7u32;
        let mut rnd = move |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        for n in 1..=40 {
            for _ in 0..8 {
                let input: Vec<Rect> = (0..n)
                    .map(|_| match rnd(8) {
                        0 => r(rnd(1900) as f32, 0.0, 3000.0, 40.0),
                        1 => r(rnd(1900) as f32, 0.0, 60.0, 1400.0),
                        2 => r(0.0, rnd(900) as f32, 1920.0, 1056.0),
                        _ => r(rnd(1500) as f32, rnd(800) as f32, 120.0 + rnd(1600) as f32, 90.0 + rnd(900) as f32),
                    })
                    .collect();
                let out = arrange(&input, AREA, 24.0);
                check(&input, &out, AREA);
                assert_eq!(out, arrange(&input, AREA, 24.0));
            }
        }
    }

    #[test]
    fn one_window_is_never_enlarged_and_keeps_to_the_middle() {
        let out = arrange(&[r(10.0, 10.0, 400.0, 300.0)], AREA, 24.0);
        assert_eq!(out[0], r(AREA.x + (AREA.w - 400.0) / 2.0, AREA.y + (AREA.h - 300.0) / 2.0, 400.0, 300.0));
    }

    #[test]
    fn relative_positions_survive() {
        // Four quarters, listed out of order.
        let input = [r(960.0, 540.0, 900.0, 500.0), r(0.0, 0.0, 900.0, 500.0), r(960.0, 0.0, 900.0, 500.0), r(0.0, 540.0, 900.0, 500.0)];
        let out = arrange(&input, AREA, 24.0);
        check(&input, &out, AREA);
        assert!(out[1].x < out[2].x && out[3].x < out[0].x);
        assert!(out[1].y < out[3].y && out[2].y < out[0].y);
        assert!(out[1].w > 700.0, "two rows of two: {out:?}");
    }

    #[test]
    fn maximized_stack_stays_usable() {
        let input = vec![r(0.0, 24.0, 1920.0, 1000.0); 6];
        let out = arrange(&input, AREA, 24.0);
        check(&input, &out, AREA);
        assert!(out[0].w > 550.0, "three by two: {out:?}");
    }

    #[test]
    fn minimized_windows_get_a_smaller_row_below() {
        let shown = [r(0.0, 0.0, 800.0, 600.0), r(900.0, 0.0, 800.0, 600.0)];
        let min = [r(100.0, 100.0, 800.0, 600.0), r(200.0, 100.0, 800.0, 600.0), r(300.0, 100.0, 1600.0, 900.0)];
        let (a, b) = arrange_expose(&shown, &min, AREA, 24.0);
        check(&shown, &a, AREA);
        check(&min, &b, AREA);
        let low = a.iter().map(|r| r.y + r.h).fold(0.0, f32::max);
        assert!(b.iter().all(|r| r.y >= low + 1.0 && r.w / 800.0 < a[0].w / 800.0 + 0.001));
        assert_eq!(arrange_expose(&[], &min, AREA, 24.0).1, arrange(&min, AREA, 24.0));
        assert_eq!(arrange_expose(&shown, &[], AREA, 24.0).0, arrange(&shown, AREA, 24.0));
    }

    #[test]
    fn motion_reverses_from_where_it_is_and_never_overshoots() {
        let (real, slot) = (r(0.0, 0.0, 800.0, 600.0), r(400.0, 300.0, 200.0, 150.0));
        let mut m = Motion::new(false);
        let mut last = m.place(real, slot);
        assert_eq!(last, real);
        for _ in 0..6 {
            m.step(1.0 / 60.0);
            let now = m.place(real, slot);
            assert!(now.x >= last.x && now.x <= slot.x);
            last = now;
        }
        m.set_open(false);
        assert_eq!(m.place(real, slot), last);
        while !m.closed() {
            m.step(1.0 / 60.0);
            let now = m.place(real, slot);
            assert!(now.x <= last.x && now.x >= real.x);
            last = now;
        }
        assert_eq!(last, real);
        let m = Motion::new(true);
        assert_eq!((m.place(real, slot), m.fade()), (slot, 0.0));
    }

    #[test]
    fn hover_covers_the_window_and_a_long_title() {
        let ctx = Ctx::new(crate::text::Text::bundled(), crate::theme::Theme { dark: false }, &crate::strings::Strings::EN);
        for slot in [r(100.0, 100.0, 600.0, 400.0), r(100.0, 100.0, 40.0, 20.0)] {
            let (win, pm) = hover(&ctx, slot, "A rather long window title that will not fit in a narrow window", 2.0);
            assert!(pm.is_some());
            assert!(win.x as f32 <= slot.x && (win.x + win.w) as f32 >= slot.x + slot.w);
            assert!(win.w as f32 <= slot.w.max(2.0 * PILL_MIN_ROOM) + 30.0);
        }
    }
}
