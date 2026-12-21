//! The app switcher: a glass panel in the middle of the screen with one large
//! icon per app, a rounded plate behind the selected one and its name below.

use std::rc::Rc;

use tiny_skia::{Color, Pixmap};

use crate::gfx::{self, Image, rgba};
use crate::glass::{self, Backdrop, GlassStyle, Rim, Shape};
use crate::text::Weight;
use crate::{Ctx, glyphs};

// Points. Pitch, icon and height are estimated from the macstories Tahoe
// frame (its scale taken as 1.4 from the sidebar rows), not measured on video.
const CELL: f32 = 120.0;
/// Icon canvas; the squircle inside it is 0.805 of this, about 90 pt.
const ICON: f32 = 112.0;
const PAD: f32 = 16.0;
/// The name keeps its size when the icons shrink to fit.
const LABEL_H: f32 = 26.0;
/// The name stays this far from the sides, clear of the round corners.
const LABEL_EDGE: f32 = 24.0;
const FONT: f32 = 13.0;
// Not measured: concentric corners (panel = plate + padding).
const PLATE_RADIUS: f32 = 28.0;
const RADIUS: f32 = PLATE_RADIUS + PAD;
/// Room for the shadow around the body.
const MARGIN: f32 = 40.0;
/// Panel to screen edge.
const SCREEN_EDGE: f32 = 24.0;
/// The same short fade-out as menus; the panel appears at once.
const FADE_OUT: f32 = 0.2;

pub struct SwitcherItem {
    pub name: String,
    pub icon: Option<Rc<Image>>,
}

pub struct Switcher {
    items: Vec<SwitcherItem>,
    selected: usize,
    /// Pixels per point, smaller than the screen's when the row would not fit.
    s: f32,
    screen_scale: f32,
    screen_w: f32,
    closing: Option<f32>,
    backdrop: Option<Backdrop>,
}

impl Switcher {
    pub fn new(items: Vec<SwitcherItem>, selected: usize, screen_scale: f32, screen_w: f32) -> Self {
        let mut sw = Self { items: Vec::new(), selected: 0, s: screen_scale, screen_scale, screen_w, closing: None, backdrop: None };
        sw.set_items(items, selected);
        sw
    }

    /// Replaces the row (an app quit). The window size changes, so the host
    /// has to take the backdrop again.
    pub fn set_items(&mut self, items: Vec<SwitcherItem>, selected: usize) {
        let want = (items.len() as f32 * CELL + 2.0 * PAD) * self.screen_scale;
        let room = (self.screen_w - 2.0 * SCREEN_EDGE * self.screen_scale).max(1.0);
        self.s = self.screen_scale * (room / want.max(1.0)).min(1.0);
        self.items = items;
        self.selected = selected.min(self.items.len().saturating_sub(1));
        self.backdrop = None;
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn select(&mut self, i: usize) -> bool {
        let changed = i < self.items.len() && i != self.selected;
        if changed {
            self.selected = i;
        }
        changed
    }

    pub fn body_size(&self) -> (f32, f32) {
        ((self.items.len() as f32 * CELL + 2.0 * PAD) * self.s, (PAD + CELL) * self.s + LABEL_H * self.screen_scale)
    }

    /// Window size including the shadow margins.
    pub fn window_size(&self) -> (i32, i32) {
        let (w, h) = self.body_size();
        let m = 2.0 * MARGIN * self.s;
        ((w + m).ceil() as i32, (h + m).ceil() as i32)
    }

    fn origin(&self) -> f32 {
        (MARGIN * self.s).round()
    }

    /// The app under a window-local point.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        let (o, s) = (self.origin(), self.s);
        let (cx, cy) = (x - o - PAD * s, y - o - PAD * s);
        if cx < 0.0 || cy < 0.0 || cy >= CELL * s {
            return None;
        }
        let i = (cx / (CELL * s)) as usize;
        (i < self.items.len()).then_some(i)
    }

    pub fn set_backdrop(&mut self, behind: &Pixmap) {
        self.backdrop = Some(Backdrop::new(behind));
    }

    pub fn close(&mut self) {
        self.closing.get_or_insert(0.0);
    }

    pub fn closing(&self) -> bool {
        self.closing.is_some()
    }

    pub fn finished(&self) -> bool {
        self.closing.is_some_and(|t| t >= FADE_OUT)
    }

    pub fn animating(&self) -> bool {
        self.closing.is_some_and(|t| t < FADE_OUT)
    }

    pub fn update(&mut self, dt: f32) {
        if let Some(t) = &mut self.closing {
            *t += dt;
        }
    }

    pub fn draw(&self, pm: &mut Pixmap, ctx: &Ctx) {
        pm.fill(Color::TRANSPARENT);
        let alpha = self.closing.map_or(1.0, |t| 1.0 - (t / FADE_OUT).clamp(0.0, 1.0));
        if alpha <= 0.0 || self.items.is_empty() {
            return;
        }
        let (s, dark) = (self.s, ctx.theme.dark);
        let (o, (w, h)) = (self.origin(), self.body_size());
        let shape = Shape { x: o, y: o, w, h, r: RADIUS * s };
        ctx.shadow(shape.r, 16.0 * s).draw(pm, o, o + 10.0 * s, w, h, gfx::fade(ctx.theme.shadow(), 0.8));
        match &self.backdrop {
            Some(b) => {
                // More tint than a Control Center module: the name must read over any window.
                let tint = if dark { rgba(28, 28, 32, 0.62) } else { rgba(246, 246, 248, 0.58) };
                b.draw(pm, shape, &GlassStyle { tint, ..GlassStyle::panel(dark, s) });
            }
            None => {
                if let Some(p) = gfx::squircle(o, o, w, h, shape.r) {
                    gfx::fill(pm, &p, ctx.theme.panel());
                }
            }
        }
        glass::lit_rim(pm, shape, Rim::module(dark), s);
        let ring = if dark { rgba(0, 0, 0, 0.45) } else { rgba(0, 0, 0, 0.12) };
        glass::hairline(pm, shape, -1.0, 0.0, ring, ring);

        for (i, item) in self.items.iter().enumerate() {
            let x = o + (PAD + i as f32 * CELL) * s;
            let y = o + PAD * s;
            if i == self.selected {
                let plate = if dark { rgba(255, 255, 255, 0.16) } else { rgba(0, 0, 0, 0.11) };
                if let Some(p) = gfx::squircle(x + 2.0 * s, y + 2.0 * s, (CELL - 4.0) * s, (CELL - 4.0) * s, PLATE_RADIUS * s) {
                    gfx::fill(pm, &p, plate);
                }
            }
            let pad = (CELL - ICON) / 2.0 * s;
            match &item.icon {
                Some(img) => img.draw(pm, x + pad, y + pad, ICON * s, 1.0, false),
                None => {
                    // The fallback tile has no grid margin of its own.
                    let k = ICON * 0.805;
                    glyphs::app_tile(pm, x + (CELL - k) / 2.0 * s, y + (CELL - k) / 2.0 * s, k * s);
                }
            }
        }

        let ls = self.screen_scale;
        let fs = FONT * ls;
        let edge = LABEL_EDGE * ls;
        let room = (w - 2.0 * edge).min(2.5 * CELL * ls).max(1.0);
        let name = ctx.text.ellipsize(&self.items[self.selected].name, fs, Weight::Medium, room);
        let tw = ctx.text.measure(&name, fs, Weight::Medium);
        let centre = o + (PAD + (self.selected as f32 + 0.5) * CELL) * s;
        // Kept inside the panel under the first and last icons.
        let tx = (centre - tw / 2.0).min(o + w - edge - tw).max(o + edge);
        let base = o + (PAD + CELL) * s + LABEL_H * ls / 2.0 + ctx.text.cap_height(fs) / 2.0 - ls;
        ctx.text.draw(pm, &name, tx.round(), base.round(), fs, Weight::Medium, ctx.theme.label(), None);
        crate::panel::fade_all(pm, alpha);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(n: usize) -> Vec<SwitcherItem> {
        (0..n).map(|i| SwitcherItem { name: format!("App {i}"), icon: None }).collect()
    }

    #[test]
    fn a_long_row_shrinks_to_the_screen() {
        for n in [1, 8, 15, 40] {
            let s = Switcher::new(items(n), 0, 2.0, 2560.0);
            let (w, h) = s.body_size();
            assert!(w <= 2560.0 - 2.0 * SCREEN_EDGE * 2.0 + 0.5, "{n}: {w}");
            assert!(h > 0.0);
        }
        assert_eq!(Switcher::new(items(3), 0, 1.5, 2560.0).body_size().1, (PAD + CELL + LABEL_H) * 1.5);
    }

    #[test]
    fn pointer_hits_the_cell_under_it() {
        let s = Switcher::new(items(4), 0, 1.0, 1920.0);
        let y = MARGIN + PAD + CELL / 2.0;
        for i in 0..4 {
            assert_eq!(s.hit(MARGIN + PAD + (i as f32 + 0.5) * CELL, y), Some(i));
        }
        assert_eq!(s.hit(MARGIN + PAD / 2.0, y), None);
        assert_eq!(s.hit(MARGIN + PAD + 4.5 * CELL, y), None);
        assert_eq!(s.hit(MARGIN + PAD + 10.0, MARGIN + PAD + CELL + 5.0), None);
    }

    #[test]
    fn selection_is_clamped_and_fade_finishes() {
        let mut s = Switcher::new(items(3), 9, 1.0, 1920.0);
        assert_eq!(s.selected(), 2);
        assert!(!s.select(3) && !s.select(2) && s.select(0));
        assert!(!s.animating());
        s.close();
        s.update(FADE_OUT);
        assert!(s.finished() && !s.animating());
    }
}
