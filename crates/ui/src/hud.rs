//! The volume indicator of macOS 26: a glass capsule under the Control Center
//! item. Sizes measured on nl_ru_menubar_volume_hud.png (3.23 px/pt) and
//! checked against sixcolors-heads-up-volume-6c.png (4.06 px/pt).

use tiny_skia::Pixmap;

use crate::gfx::{self, rgba};
use crate::glass::Backdrop;
use crate::panel::{self, MARGIN, Reveal};
use crate::text::Weight;
use crate::{Ctx, WinRect, glyphs, notify};

const W: f32 = 282.0;
const H: f32 = 61.0;
const RADIUS: f32 = 23.0;
const PAD: f32 = 15.0;
const TITLE_Y: f32 = 18.0;
const TRACK_X: f32 = 29.0;
const TRACK_W: f32 = 217.0;
const TRACK_Y: f32 = 39.5;
const TRACK_H: f32 = 4.0;
const DOTS_Y: f32 = 45.5;
/// The volume keys move in sixteenths.
pub const STEPS: u32 = 16;
/// Between the menu bar and the capsule.
const GAP: f32 = 10.0;
/// Seconds on screen after the last key press. Not measured.
const HOLD: f32 = 1.5;

/// One key press: the next sixteenth up or down, a quarter of it when `fine`.
pub fn step(v: f32, up: bool, fine: bool) -> f32 {
    let n = (STEPS * if fine { 4 } else { 1 }) as f32;
    let k = v.clamp(0.0, 1.0) * n;
    let k = if up { (k + 0.01).floor() + 1.0 } else { (k - 0.01).ceil() - 1.0 };
    (k / n).clamp(0.0, 1.0)
}

pub struct VolumeHud {
    scale: f32,
    pub device: String,
    value: f32,
    muted: bool,
    held: f32,
    reveal: Reveal,
    backdrop: Option<Backdrop>,
}

impl VolumeHud {
    pub fn new(device: String, value: f32, muted: bool, scale: f32) -> Self {
        Self { scale, device, value, muted, held: 0.0, reveal: Reveal::new(), backdrop: None }
    }

    /// Another key press. A HUD that was fading out comes back.
    pub fn set(&mut self, value: f32, muted: bool) {
        self.value = value;
        self.muted = muted;
        self.held = 0.0;
        if self.reveal.closing() {
            let at = self.reveal.value.value;
            self.reveal = Reveal::new();
            self.reveal.value.value = at;
        }
    }

    /// What the last key press asked for; the system may still be catching up.
    pub fn state(&self) -> (f32, bool) {
        (self.value, self.muted)
    }

    pub fn set_backdrop(&mut self, behind: &Pixmap) {
        self.backdrop = Some(Backdrop::new(behind));
    }

    /// Centred on `center` (the Control Center glyph), kept on the screen.
    pub fn window_rect(&self, center: f32, screen_w: i32, bar_h: i32) -> WinRect {
        let s = self.scale;
        let m = MARGIN * s;
        let x = (center - W * s / 2.0).min(screen_w as f32 - (W + 8.0) * s).max(8.0 * s);
        WinRect {
            x: (x - m).round() as i32,
            y: bar_h + (GAP * s - m).round() as i32,
            w: ((W + 2.0 * MARGIN) * s).ceil() as i32,
            h: ((H + 2.0 * MARGIN) * s).ceil() as i32,
        }
    }

    /// Runs its own clock, so it counts as animating while it is up.
    pub fn update(&mut self, dt: f32) -> bool {
        self.held += dt;
        if self.held >= HOLD {
            self.reveal.close();
        }
        let moving = self.reveal.animating();
        self.reveal.update(dt);
        moving
    }

    /// Time left before the fade starts; the host sleeps until then.
    pub fn idle_for(&self) -> Option<f32> {
        (!self.reveal.animating() && !self.reveal.closing()).then_some((HOLD - self.held).max(0.0))
    }

    /// The host's timer fired: the hold time is over.
    pub fn expire(&mut self) {
        self.held = HOLD;
        self.reveal.close();
    }

    pub fn animating(&self) -> bool {
        self.reveal.animating()
    }

    pub fn finished(&self) -> bool {
        self.reveal.finished()
    }

    pub fn draw(&self, pm: &mut Pixmap, ctx: &Ctx) {
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let s = self.scale;
        let th = ctx.theme;
        let (x, y) = (MARGIN * s, MARGIN * s);
        notify::plate(pm, ctx, self.backdrop.as_ref(), x, y, W * s, H * s, RADIUS * s, s);
        let fg = th.label();
        let fs = 13.0 * s;
        let name = ctx.text.ellipsize(&self.device, fs, Weight::Medium, (W - 2.0 * PAD) * s);
        let base = (y + TITLE_Y * s + ctx.text.cap_height(fs) / 2.0).round();
        ctx.text.draw(pm, &name, (x + PAD * s).round(), base, fs, Weight::Medium, fg, None);

        // 1x: whole pixels, or the 4 pt track blurs.
        let (tx, ty) = ((x + TRACK_X * s).round(), (y + (TRACK_Y - TRACK_H / 2.0) * s).round());
        let (tw, thh) = ((TRACK_W * s).round(), (TRACK_H * s).round());
        let track = if th.dark { rgba(255, 255, 255, 0.16) } else { rgba(0, 0, 0, 0.14) };
        if let Some(p) = gfx::surface(tx, ty, tw, thh, thh / 2.0) {
            gfx::fill(pm, &p, track);
        }
        let v = if self.muted { 0.0 } else { self.value.clamp(0.0, 1.0) };
        if v > 0.0
            && let Some(p) = gfx::surface(tx, ty, (tw * v).max(thh), thh, thh / 2.0)
        {
            gfx::fill(pm, &p, fg);
        }
        let dot = if th.dark { rgba(255, 255, 255, 0.28) } else { rgba(0, 0, 0, 0.25) };
        for i in 0..=STEPS {
            let dx = tx + 5.0 * s + (tw - 10.0 * s) * i as f32 / STEPS as f32;
            if let Some(p) = gfx::circle(dx, y + DOTS_Y * s, (0.9 * s).max(0.75)) {
                gfx::fill(pm, &p, dot);
            }
        }
        let g = 17.0 * s;
        let gy = y + TRACK_Y * s - g / 2.0;
        glyphs::speaker(pm, x + 13.0 * s, gy, g, fg, 0);
        glyphs::speaker(pm, x + 251.0 * s, gy, g, fg, 2);
        if self.muted {
            // A slash over the quiet speaker, as in the muted symbol.
            let mut pb = tiny_skia::PathBuilder::new();
            pb.move_to(x + 15.0 * s, y + (TRACK_Y - 6.0) * s);
            pb.line_to(x + 24.0 * s, y + (TRACK_Y + 6.0) * s);
            if let Some(p) = pb.finish() {
                gfx::stroke_round(pm, &p, fg, 1.4 * s);
            }
        }
        panel::fade_all(pm, self.reveal.alpha());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_walk_the_sixteen_marks() {
        let mut v = 0.0;
        for i in 1..=STEPS {
            v = step(v, true, false);
            assert!((v - i as f32 / 16.0).abs() < 1e-4);
        }
        assert_eq!(step(v, true, false), 1.0);
        for _ in 0..STEPS {
            v = step(v, false, false);
        }
        assert_eq!(v, 0.0);
        assert_eq!(step(0.0, false, false), 0.0);
    }

    #[test]
    fn a_value_between_marks_goes_to_the_nearest_one_in_that_direction() {
        assert!((step(0.5 + 0.02, true, false) - 9.0 / 16.0).abs() < 1e-4);
        assert!((step(0.5 + 0.02, false, false) - 0.5).abs() < 1e-4);
        assert!((step(0.5, true, true) - 33.0 / 64.0).abs() < 1e-4);
    }

    #[test]
    fn stays_after_the_last_press_then_fades() {
        let mut h = VolumeHud::new("Speakers".into(), 0.5, false, 1.0);
        for _ in 0..60 {
            h.update(1.0 / 60.0);
        }
        assert!(h.idle_for().is_some_and(|t| t > 0.4));
        h.set(0.6, false);
        assert!(h.idle_for().is_some_and(|t| t > 1.4));
        h.expire();
        h.update(0.05);
        assert!(h.animating() && !h.finished());
        // A press during the fade brings it back.
        h.set(0.7, false);
        for _ in 0..60 {
            h.update(1.0 / 60.0);
        }
        assert!(!h.finished());
        h.expire();
        for _ in 0..120 {
            h.update(1.0 / 60.0);
        }
        assert!(h.finished());
    }
}
