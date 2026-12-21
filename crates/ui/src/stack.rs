//! The Downloads stack: a grid of the newest items in a glass popover whose
//! pointer aims at the Dock icon.
//!
//! No Tahoe stack was measured: the material and the fade out are the menu's,
//! the metrics are chosen by eye.

use std::rc::Rc;

use tiny_skia::{PathBuilder, Pixmap};

use crate::gfx::{self, Image, rgba};
use crate::glass::{Backdrop, Shape};
use crate::menu::{MARGIN_BOTTOM, MARGIN_TOP, MARGIN_X, sheet, text_color};
use crate::text::{Text, Weight};
use crate::{Ctx, Key, WinRect, glyphs};

/// Newest items shown.
pub const LIMIT: usize = 12;

const CELL_W: f32 = 100.0;
const CELL_H: f32 = 108.0;
const PAD: f32 = 10.0;
const ICON: f32 = 56.0;
const ICON_TOP: f32 = 8.0;
const FONT: f32 = 11.0;
const LINE: f32 = 13.5;
const RADIUS: f32 = 18.0;
const CELL_RADIUS: f32 = 10.0;
const TAIL_W: f32 = 22.0;
const TAIL_H: f32 = 10.0;
/// The same fade as menus.
const FADE_OUT: f32 = 0.2;

/// A directory entry, as read by the host.
#[derive(Clone, Debug)]
pub struct Listed {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub hidden: bool,
    /// When it arrived, any unit that grows with time.
    pub date: u64,
}

/// The newest visible items first, at most [`LIMIT`].
pub fn recent(mut all: Vec<Listed>) -> Vec<Listed> {
    all.retain(|e| !e.hidden && !e.name.starts_with('.') && !e.name.eq_ignore_ascii_case("desktop.ini"));
    all.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| a.name.cmp(&b.name)));
    all.truncate(LIMIT);
    all
}

pub struct StackItem {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub icon: Option<Rc<Image>>,
}

#[derive(Debug, PartialEq)]
pub enum StackEvent {
    Open(String),
    /// The "Open in Finder" cell.
    OpenFolder,
}

pub struct Stack {
    items: Vec<StackItem>,
    scale: f32,
    cols: usize,
    /// The cell under the pointer or the arrow keys; `items.len()` is the
    /// "Open in Finder" cell.
    hover: Option<usize>,
    closing: Option<f32>,
    backdrop: Option<Backdrop>,
    /// Pointer tip from the body's left edge, px.
    tip: f32,
    pub events: Vec<StackEvent>,
}

impl Stack {
    pub fn new(items: Vec<StackItem>, scale: f32) -> Self {
        let cells = items.len() + 1;
        let cols = match cells {
            0..=3 => 3,
            4..=6 => 3,
            7..=12 => 4,
            _ => 5,
        };
        Self { items, scale, cols, hover: None, closing: None, backdrop: None, tip: 0.0, events: Vec::new() }
    }

    pub fn items(&self) -> &[StackItem] {
        &self.items
    }

    pub fn set_icon(&mut self, path: &str, icon: Rc<Image>) {
        for i in self.items.iter_mut().filter(|i| i.path == path) {
            i.icon = Some(icon.clone());
        }
    }

    pub fn set_backdrop(&mut self, behind: &Pixmap) {
        self.backdrop = Some(Backdrop::new(behind));
    }

    fn body(&self) -> (f32, f32) {
        let s = self.scale;
        let rows = (self.items.len() + 1).div_ceil(self.cols);
        (((self.cols as f32 * CELL_W + 2.0 * PAD) * s).round(), ((rows as f32 * CELL_H + 2.0 * PAD) * s).round())
    }

    fn origin(&self) -> (f32, f32) {
        ((MARGIN_X * self.scale).round(), (MARGIN_TOP * self.scale).round())
    }

    /// The window that puts the pointer's tip at screen point `(x, y)`, the
    /// body kept on a screen `screen_w` wide.
    pub fn place(&mut self, x: f32, y: f32, screen_w: f32) -> WinRect {
        let s = self.scale;
        let (bw, bh) = self.body();
        let edge = 8.0 * s;
        let left = (x - bw / 2.0).clamp(edge, (screen_w - bw - edge).max(edge)).round();
        let reach = (RADIUS + TAIL_W / 2.0) * s;
        self.tip = (x - left).clamp(reach, bw - reach);
        let (ox, oy) = self.origin();
        WinRect {
            x: (left - ox) as i32,
            y: (y - TAIL_H * s - bh - oy).round() as i32,
            w: (bw + 2.0 * ox) as i32,
            h: (oy + bh + (TAIL_H + MARGIN_BOTTOM) * s).ceil() as i32,
        }
    }

    /// The popover itself inside its window: clicks elsewhere close it.
    pub fn body_rect(&self) -> WinRect {
        let ((ox, oy), (bw, bh)) = (self.origin(), self.body());
        WinRect { x: ox as i32, y: oy as i32, w: bw as i32, h: bh as i32 }
    }

    pub fn close(&mut self) {
        if self.closing.is_none() {
            self.closing = Some(0.0);
        }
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

    fn cell_rect(&self, i: usize) -> (f32, f32, f32, f32) {
        let s = self.scale;
        let (ox, oy) = self.origin();
        let (c, r) = ((i % self.cols) as f32, (i / self.cols) as f32);
        (ox + (PAD + c * CELL_W) * s, oy + (PAD + r * CELL_H) * s, CELL_W * s, CELL_H * s)
    }

    fn cell_at(&self, x: f32, y: f32) -> Option<usize> {
        (0..=self.items.len()).find(|&i| {
            let (cx, cy, w, h) = self.cell_rect(i);
            x >= cx && x < cx + w && y >= cy && y < cy + h
        })
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) {
        if self.closing.is_none() {
            self.hover = self.cell_at(x, y);
        }
    }

    pub fn mouse_leave(&mut self) {
        if self.closing.is_none() {
            self.hover = None;
        }
    }

    pub fn mouse_up(&mut self, x: f32, y: f32) {
        self.mouse_move(x, y);
        self.pick();
    }

    fn pick(&mut self) {
        if self.closing.is_some() {
            return;
        }
        let Some(i) = self.hover else { return };
        self.events.push(match self.items.get(i) {
            Some(item) => StackEvent::Open(item.path.clone()),
            None => StackEvent::OpenFolder,
        });
        self.close();
    }

    /// Arrows move through the grid, Enter opens, Esc closes.
    pub fn key(&mut self, key: Key) {
        if self.closing.is_some() {
            return;
        }
        let last = self.items.len();
        let cols = self.cols;
        let next = |h: usize| match key {
            Key::Left => h.saturating_sub(1),
            Key::Right => (h + 1).min(last),
            Key::Up if h >= cols => h - cols,
            // Down from above a short last row lands on its end.
            Key::Down if h / cols < last / cols => (h + cols).min(last),
            _ => h,
        };
        match key {
            Key::Left | Key::Right | Key::Up | Key::Down => self.hover = Some(self.hover.map_or(0, next)),
            Key::Enter => self.pick(),
            Key::Escape => self.close(),
            _ => {}
        }
    }

    pub fn draw(&self, pm: &mut Pixmap, ctx: &Ctx) {
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let s = self.scale;
        let dark = ctx.theme.dark;
        let a = self.closing.map_or(1.0, |t| 1.0 - (t / FADE_OUT).clamp(0.0, 1.0));
        if a <= 0.0 {
            return;
        }
        let ((ox, oy), (bw, bh)) = (self.origin(), self.body());
        sheet(pm, ctx, self.backdrop.as_ref(), Shape { x: ox, y: oy, w: bw, h: bh, r: RADIUS * s }, s);
        self.draw_tail(pm, dark, ox + self.tip, oy + bh);

        for i in 0..=self.items.len() {
            let (x, y, w, h) = self.cell_rect(i);
            if self.hover == Some(i)
                && let Some(p) = gfx::squircle(x + 2.0 * s, y, w - 4.0 * s, h, CELL_RADIUS * s)
            {
                let fill = if dark { rgba(255, 255, 255, 0.14) } else { rgba(0, 0, 0, 0.09) };
                gfx::fill(pm, &p, fill);
            }
            let size = ICON * s;
            let (ix, iy) = ((x + (w - size) / 2.0).round(), (y + ICON_TOP * s).round());
            let name = match self.items.get(i) {
                Some(item) => {
                    match &item.icon {
                        Some(img) => {
                            // Thumbnails keep their shape, centred in the square.
                            let (iw, ih) = (img.width() as f32, img.base().height() as f32);
                            let long = iw.max(ih).max(1.0);
                            img.draw(pm, ix + size * (1.0 - iw / long) / 2.0, iy + size * (1.0 - ih / long) / 2.0, size, 1.0, false);
                        }
                        None if item.dir => glyphs::folder(pm, ix, iy, size),
                        None => glyphs::document(pm, ix, iy, size),
                    }
                    item.name.as_str()
                }
                None => {
                    glyphs::stack_folder(pm, ix + size * 0.1, iy + size * 0.1, size * 0.8);
                    ctx.strings.open_in_finder
                }
            };
            let fs = FONT * s;
            let mut base = (iy + size + 6.0 * s + ctx.text.cap_height(fs)).round();
            for line in two_lines(&ctx.text, name, fs, w - 10.0 * s) {
                let tw = ctx.text.measure(&line, fs, Weight::Regular);
                ctx.text.draw(pm, &line, (x + (w - tw) / 2.0).round(), base, fs, Weight::Regular, text_color(dark), None);
                base += (LINE * s).round();
            }
        }
        crate::panel::fade_all(pm, a);
    }

    /// The pointer under the body, in the colour the glass has there.
    fn draw_tail(&self, pm: &mut Pixmap, dark: bool, cx: f32, bottom: f32) {
        let s = self.scale;
        let (hw, h) = (TAIL_W * s / 2.0, TAIL_H * s);
        let Some(c) = pm.pixel(cx as u32, (bottom - 4.0 * s) as u32).map(|p| p.demultiply()) else { return };
        // It starts inside the body to cover the rim across its base.
        let top = bottom - 1.5 * s.max(1.0);
        let path = |closed: bool| {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - hw - 1.5 * s, top);
            pb.line_to(cx - hw, bottom);
            pb.quad_to(cx - hw * 0.45, bottom + h * 0.15, cx - 2.0 * s, bottom + h - 1.0 * s);
            pb.quad_to(cx, bottom + h + 1.0 * s, cx + 2.0 * s, bottom + h - 1.0 * s);
            pb.quad_to(cx + hw * 0.45, bottom + h * 0.15, cx + hw, bottom);
            pb.line_to(cx + hw + 1.5 * s, top);
            if closed {
                pb.close();
            }
            pb.finish()
        };
        if let Some(p) = path(true) {
            gfx::fill(pm, &p, tiny_skia::Color::from_rgba8(c.red(), c.green(), c.blue(), c.alpha()));
        }
        let rim = if dark { rgba(255, 255, 255, 0.25) } else { rgba(0, 0, 0, 0.12) };
        let mut pb = PathBuilder::new();
        pb.move_to(cx - hw, bottom);
        pb.quad_to(cx - hw * 0.45, bottom + h * 0.15, cx - 2.0 * s, bottom + h - 1.0 * s);
        pb.quad_to(cx, bottom + h + 1.0 * s, cx + 2.0 * s, bottom + h - 1.0 * s);
        pb.quad_to(cx + hw * 0.45, bottom + h * 0.15, cx + hw, bottom);
        if let Some(p) = pb.finish() {
            gfx::stroke(pm, &p, rim, s.max(1.0));
        }
    }
}

/// A file name on at most two centred lines: broken where it reads best, the
/// second line cut in the middle so the extension stays.
fn two_lines(text: &Text, name: &str, size: f32, max_w: f32) -> Vec<String> {
    let fits = |s: &str| text.measure(s, size, Weight::Regular) <= max_w;
    if fits(name) {
        return vec![name.to_string()];
    }
    let chars: Vec<char> = name.chars().collect();
    let part = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    let most = (1..chars.len()).take_while(|&n| fits(&part(0, n))).last().unwrap_or(1);
    // A space or separator in the second half of the line, else mid-word.
    let cut = (most / 2..=most).rev().find(|&n| n > 0 && matches!(chars[n - 1], ' ' | '_' | '-' | '.')).unwrap_or(most);
    let first = part(0, cut).trim_end().to_string();
    let mut start = cut;
    while start < chars.len() && chars[start] == ' ' {
        start += 1;
    }
    let rest = part(start, chars.len());
    if fits(&rest) {
        return vec![first, rest];
    }
    let n = chars.len();
    let tail = (n - start).min(7);
    let end = part(n - tail, n);
    let head = (0..=n - start - tail).take_while(|&k| fits(&format!("{}…{end}", part(start, start + k)))).last().unwrap_or(0);
    vec![first, format!("{}…{end}", part(start, start + head))]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(name: &str, date: u64) -> Listed {
        Listed { name: name.into(), path: name.into(), dir: false, hidden: false, date }
    }

    fn stack(n: usize) -> Stack {
        let items = (0..n).map(|i| StackItem { name: format!("{i}"), path: format!("p{i}"), dir: false, icon: None }).collect();
        Stack::new(items, 1.0)
    }

    #[test]
    fn newest_visible_first_at_most_twelve() {
        let mut all: Vec<Listed> = (0..20).map(|i| listed(&format!("f{i}"), i)).collect();
        all.push(Listed { hidden: true, ..listed("secret", 99) });
        all.push(listed("Desktop.ini", 98));
        let got = recent(all);
        assert_eq!(got.len(), LIMIT);
        assert_eq!((got[0].name.as_str(), got[11].name.as_str()), ("f19", "f8"));
    }

    #[test]
    fn arrows_walk_the_grid_and_enter_opens() {
        // 7 items and the Finder cell: two rows of four.
        let mut s = stack(7);
        s.key(Key::Down);
        assert_eq!(s.hover, Some(0));
        s.key(Key::Right);
        s.key(Key::Down);
        assert_eq!(s.hover, Some(5));
        s.key(Key::Down);
        assert_eq!(s.hover, Some(5));
        s.key(Key::Up);
        s.key(Key::Enter);
        assert_eq!(s.events, vec![StackEvent::Open("p1".into())]);
        assert!(s.closing() && s.animating());
        s.update(0.21);
        assert!(s.finished());
    }

    #[test]
    fn down_into_a_short_row_and_the_finder_cell() {
        let mut s = stack(5);
        s.hover = Some(2);
        s.key(Key::Down);
        assert_eq!(s.hover, Some(5));
        s.key(Key::Enter);
        assert_eq!(s.events, vec![StackEvent::OpenFolder]);
    }

    #[test]
    fn a_click_picks_and_the_window_stays_on_screen() {
        let mut s = stack(12);
        let r = s.place(1900.0, 1000.0, 1920.0);
        let body = s.body_rect();
        assert!(r.x + body.x + body.w <= 1912);
        // The pointer still aims near the icon.
        assert!(r.x as f32 + body.x as f32 + s.tip > 1800.0);
        assert_eq!(r.y + body.y + body.h + 10, 1000);
        let (x, y, w, h) = s.cell_rect(3);
        s.mouse_up(x + w / 2.0, y + h / 2.0);
        assert_eq!(s.events, vec![StackEvent::Open("p3".into())]);
    }

    #[test]
    fn long_names_take_two_lines_and_keep_the_extension() {
        let text = Text::bundled();
        assert_eq!(two_lines(&text, "a.txt", 11.0, 90.0), ["a.txt"]);
        let lines = two_lines(&text, "quarterly_report_final_version_really_final_2026.pdf", 11.0, 90.0);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with("026.pdf") && lines[1].contains('…'), "{lines:?}");
        assert!(lines.iter().all(|l| text.measure(l, 11.0, Weight::Regular) <= 90.0));
    }
}
