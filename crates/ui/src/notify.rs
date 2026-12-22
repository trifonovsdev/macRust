//! Notification Center (notifications above a calendar widget, in a column
//! under the clock, with no panel behind) and the banners that announce new
//! notifications.

use std::rc::Rc;

use tiny_skia::Pixmap;

use crate::anim::Spring;
use crate::gfx::{self, Image, rgba};
use crate::glass::{self, Backdrop, GlassStyle, Rim, Shape};
use crate::panel::{self, MARGIN, Reveal, inside};
use crate::text::Weight;
use crate::{Ctx, glyphs};

#[derive(Clone)]
pub struct NoteView {
    pub id: i64,
    pub app: String,
    pub title: String,
    pub body: String,
    /// Already formatted: "now", "5 min ago", "14:32".
    pub time: String,
    pub icon: Option<Rc<Image>>,
    /// Sender picture (Telegram puts the avatar here); shown instead of the icon.
    pub image: Option<Rc<Image>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Today {
    pub year: i32,
    /// 0..11
    pub month: usize,
    pub day: u32,
    /// 0 = Sunday.
    pub weekday: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NoteEvent {
    Open(i64),
    Dismiss(i64),
    ClearAll,
}

// Points. The column is a medium widget wide (TAHOE-SPEC.md section 5).
pub const WIDTH: f32 = 322.0;
const SMALL: f32 = 153.5;
const WIDGET_R: f32 = 19.5;
const WIDGET_GAP: f32 = 15.5;
const CARD_R: f32 = 18.0;
const CARD_PAD: f32 = 14.0;
const ICON: f32 = 34.0;
const GAP: f32 = 8.0;
const HEADER: f32 = 30.0;
/// A collapsed group: how far each card behind shows below the one in front,
/// and how much narrower it is per side. Inferred: no Tahoe capture of a
/// stack exists (TAHOE-SPEC.md section 5, NF), nor of the open group's header.
const PEEK: f32 = 7.0;
const PEEK_INSET: f32 = 9.0;
const DEPTH: usize = 2;
const CAL_H: f32 = SMALL;
/// Calendar widget, pt (BB 26.0 at 2 px/pt, widget x 705-1012, y 86-393):
/// month cap 7.5 pt, weekday and date caps 7-7.25 pt.
const CAL_LEFT: f32 = 17.5;
const CAL_MONTH: f32 = 29.5;
const CAL_MONTH_TEXT: f32 = 10.3;
const CAL_WEEKDAYS: f32 = 46.5;
const CAL_TEXT: f32 = 10.0;
const CAL_COL: f32 = 18.46;
const CAL_DISC: f32 = 17.0;
const TITLE: f32 = 13.0;
const BODY: f32 = 13.0;
const LINE: f32 = 17.0;

fn body_lines(ctx: &Ctx, n: &NoteView, s: f32) -> Vec<String> {
    let w = (WIDTH - 2.0 * CARD_PAD - ICON - 10.0) * s;
    ctx.text.wrap(&n.body, BODY * s, Weight::Regular, w, 3)
}

fn card_h(ctx: &Ctx, n: &NoteView, s: f32) -> f32 {
    let lines = body_lines(ctx, n, s).len() as f32;
    ((CARD_PAD * 2.0 + 16.0 + lines * LINE) * s).max((CARD_PAD * 2.0 + ICON) * s)
}

/// A card's or widget's material: the measured widget glass over the captured
/// backdrop (or a plain fill without one) and the lit 1 pt rim. No outer ring
/// or shadow: none shows around Tahoe's widgets.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plate(pm: &mut Pixmap, ctx: &Ctx, bd: Option<&Backdrop>, x: f32, y: f32, w: f32, h: f32, r: f32, s: f32) {
    let dark = ctx.theme.dark;
    let shape = Shape { x, y, w, h, r };
    match bd {
        Some(b) => b.draw(pm, shape, &GlassStyle::card(dark, s)),
        None => {
            let fill = if dark { rgba(17, 17, 18, 0.92) } else { rgba(250, 250, 252, 0.94) };
            glass::hairline(pm, shape, 0.0, 1e4, fill, fill);
        }
    }
    glass::lit_rim(pm, shape, Rim::widget(dark), s);
}

/// One notification card; `close` draws the dismiss button on its corner.
#[allow(clippy::too_many_arguments)]
fn draw_card(pm: &mut Pixmap, ctx: &Ctx, bd: Option<&Backdrop>, n: &NoteView, x: f32, y: f32, s: f32, close: bool, pressed: bool) -> f32 {
    let th = ctx.theme;
    let w = WIDTH * s;
    let h = card_h(ctx, n, s);
    plate(pm, ctx, bd, x, y, w, h, CARD_R * s, s);
    if pressed && let Some(p) = gfx::squircle(x, y, w, h, CARD_R * s) {
        gfx::fill(pm, &p, th.separator());
    }
    let (ix, iy, isz) = (x + CARD_PAD * s, y + CARD_PAD * s, ICON * s);
    match (&n.image, &n.icon) {
        (Some(img), icon) => {
            img.draw(pm, ix, iy, isz, 1.0, false);
            if let Some(icon) = icon {
                let b = 16.0 * s;
                icon.draw(pm, ix + isz - b * 0.75, iy + isz - b * 0.75, b, 1.0, false);
            }
        }
        (None, Some(icon)) => icon.draw(pm, ix, iy, isz, 1.0, false),
        (None, None) => glyphs::app_tile(pm, ix, iy, isz),
    }
    let tx = ix + isz + 10.0 * s;
    let right = x + w - CARD_PAD * s;
    let small = 11.5 * s;
    let tw = ctx.text.measure(&n.time, small, Weight::Regular);
    let base = y + CARD_PAD * s + 12.0 * s;
    ctx.text.draw(pm, &n.time, right - tw, base, small, Weight::Regular, th.secondary(), None);
    let title = if n.title.is_empty() { &n.app } else { &n.title };
    let title = ctx.text.ellipsize(title, TITLE * s, Weight::Bold, right - tx - tw - 8.0 * s);
    ctx.text.draw(pm, &title, tx, base, TITLE * s, Weight::Bold, th.label(), None);
    for (i, line) in body_lines(ctx, n, s).iter().enumerate() {
        ctx.text.draw(pm, line, tx, base + (i as f32 + 1.0) * LINE * s, BODY * s, Weight::Regular, th.label(), None);
    }
    if close {
        let (cx, cy, r) = (x + 4.0 * s, y + 4.0 * s, 10.0 * s);
        if let Some(p) = gfx::circle(cx, cy, r) {
            gfx::fill(pm, &p, th.panel());
            gfx::stroke(pm, &p, th.panel_border(), 1.0);
        }
        let g = 14.0 * s;
        glyphs::close_x(pm, cx - g / 2.0, cy - g / 2.0, g, th.secondary());
    }
    h
}

fn close_rect(x: f32, y: f32, s: f32) -> (f32, f32, f32, f32) {
    (x - 8.0 * s, y - 8.0 * s, 24.0 * s, 24.0 * s)
}

fn days_in(year: i32, month: usize) -> u32 {
    match month {
        1 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        1 => 28,
        3 | 5 | 8 | 10 => 30,
        _ => 31,
    }
}

/// The small month widget, measured on Tahoe 26.0 (BB, 2 px/pt; TAHOE-CC-MOTION.md
/// section 6): month name cap top 22 pt and baseline 29.5 pt, weekday letters
/// on a 46.5 pt baseline, dates from 64.5 pt on a 17.25 pt pitch, seven
/// columns 18.46 pt apart centred in the widget, today a 17 pt disc.
///
/// Rows are laid out in whole device pixels from one rounded pitch (rounding
/// each row on its own made 1x rows alternate 14/15 px). Each number starts
/// on a whole pixel: quarter-pixel glyphs rendered some digits bolder or
/// blurrier than their neighbours on the owner's 1x screen.
#[allow(clippy::too_many_arguments)]
fn draw_calendar(pm: &mut Pixmap, ctx: &Ctx, bd: Option<&Backdrop>, t: Today, x: f32, y: f32, s: f32) {
    let th = ctx.theme;
    let size = SMALL * s;
    plate(pm, ctx, bd, x, y, size, size, WIDGET_R * s, s);
    let red = rgba(227, 49, 65, 1.0);
    let st = ctx.strings;
    let fs = CAL_TEXT * s;
    let month = st.months_full[t.month % 12].to_uppercase();
    ctx.text.draw(pm, &month, (x + CAL_LEFT * s).round(), (y + CAL_MONTH * s).round(), CAL_MONTH_TEXT * s, Weight::Bold, red, None);
    let col_pitch = CAL_COL * s;
    let col0 = x + size / 2.0 - 3.0 * col_pitch;
    let col_x = |c: usize| col0 + col_pitch * c as f32;
    // Columns of Saturday and Sunday.
    let weekend = |c: usize| matches!((c + st.week_start) % 7, 0 | 6);
    let label = th.label();
    let dim = th.secondary();
    for (i, l) in st.week_letters.iter().enumerate() {
        let lw = ctx.text.measure(l, fs, Weight::Bold);
        ctx.text.draw(pm, l, (col_x(i) - lw / 2.0).round(), (y + CAL_WEEKDAYS * s).round(), fs, Weight::Bold, dim, None);
    }
    let first_wd = (t.weekday as i32 - (t.day as i32 - 1)).rem_euclid(7) as usize;
    let lead = (first_wd + 7 - st.week_start) % 7;
    let days = days_in(t.year, t.month);
    let rows = (lead + days as usize).div_ceil(7);
    let (first, pitch) = cal_rows(rows);
    let first = (y + first * s).round();
    let pitch = (pitch * s).round();
    let cap = ctx.text.cap_height(fs);
    for d in 1..=days {
        let cell = lead + d as usize - 1;
        let (col, row) = (cell % 7, cell / 7);
        let cx = col_x(col);
        let base = first + row as f32 * pitch;
        let text = d.to_string();
        let lw = ctx.text.measure(&text, fs, Weight::Bold);
        let today = d == t.day;
        if today && let Some(p) = gfx::circle(cx, base - cap / 2.0, CAL_DISC / 2.0 * s) {
            gfx::fill(pm, &p, red);
        }
        let c = if today {
            rgba(255, 255, 255, 1.0)
        } else if weekend(col) {
            dim
        } else {
            label
        };
        ctx.text.draw(pm, &text, (cx - lw / 2.0).round(), base, fs, Weight::Bold, c, None);
    }
}

/// First date baseline and row pitch, pt from the widget top. Five rows are
/// measured (64.5 + 17.25 n, the last on 133.5). Six rows were not captured
/// (NF): they keep the weekday-to-last-row span and share it evenly, so the
/// grid stays inside the same margins.
fn cal_rows(rows: usize) -> (f32, f32) {
    if rows > 5 {
        let pitch = (133.5 - CAL_WEEKDAYS) / 6.0;
        (CAL_WEEKDAYS + pitch, pitch)
    } else {
        (64.5, 17.25)
    }
}

/// One thing in the column. `i` is a note's index; a group is named by the
/// index of its newest note.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    /// `behind` cards peek out under it: it stands for a whole group.
    Card { i: usize, y: f32, h: f32, behind: usize },
    /// Heads an open group: the app's name, "Show less" and "Clear".
    Header { i: usize, y: f32 },
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Card(usize),
    Close(usize),
    /// A collapsed group, which a click opens.
    Stack(usize),
    CloseStack(usize),
    ShowLess(usize),
    ClearGroup(usize),
    Clear,
}

pub struct NotificationCenter {
    scale: f32,
    notes: Vec<NoteView>,
    today: Today,
    max_h: f32,
    reveal: Reveal,
    backdrop: Option<Backdrop>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    /// Apps whose group is open.
    open: Vec<String>,
    pub events: Vec<NoteEvent>,
}

impl NotificationCenter {
    /// `max_h`: tallest window allowed, px.
    pub fn new(notes: Vec<NoteView>, today: Today, scale: f32, max_h: f32) -> Self {
        Self { scale, notes, today, max_h, reveal: Reveal::new(), backdrop: None, hover: None, pressed: None, open: Vec::new(), events: Vec::new() }
    }

    /// What is behind the window, window-sized; the cards are glass over it.
    pub fn set_backdrop(&mut self, behind: &Pixmap) {
        self.backdrop = Some(Backdrop::new(behind));
    }

    pub fn set_notes(&mut self, notes: Vec<NoteView>, today: Today) {
        self.notes = notes;
        self.today = today;
    }

    /// Note indices per app, apps in the order of their newest note.
    fn groups(&self) -> Vec<Vec<usize>> {
        let mut out: Vec<Vec<usize>> = Vec::new();
        for (i, n) in self.notes.iter().enumerate() {
            match out.iter_mut().find(|g| self.notes[g[0]].app == n.app) {
                Some(g) => g.push(i),
                None => out.push(vec![i]),
            }
        }
        out
    }

    /// The column in window px, as far as it fits, plus the calendar's y.
    fn layout(&self, ctx: &Ctx) -> (Vec<Row>, f32) {
        let s = self.scale;
        let m = MARGIN * s;
        let limit = self.max_h - m - (CAL_H + WIDGET_GAP) * s;
        let mut y = m;
        let mut rows = Vec::new();
        if !self.notes.is_empty() {
            y += HEADER * s;
        }
        'column: for g in self.groups() {
            let first = g[0];
            let open = g.len() > 1 && self.open.contains(&self.notes[first].app);
            let behind = if open { 0 } else { (g.len() - 1).min(DEPTH) };
            if open {
                // A header with no card under it would say nothing.
                if y + HEADER * s + card_h(ctx, &self.notes[first], s) > limit {
                    break;
                }
                rows.push(Row::Header { i: first, y });
                y += HEADER * s;
            }
            for &i in if open { &g[..] } else { &g[..1] } {
                let h = card_h(ctx, &self.notes[i], s);
                let below = behind as f32 * PEEK * s;
                if y + h + below > limit {
                    break 'column;
                }
                rows.push(Row::Card { i, y, h, behind });
                y += h + below + GAP * s;
            }
        }
        if !rows.is_empty() {
            y += (WIDGET_GAP - GAP) * s;
        }
        (rows, y)
    }

    pub fn window_size(&self, ctx: &Ctx) -> (i32, i32) {
        let s = self.scale;
        let (_, cal_y) = self.layout(ctx);
        (((WIDTH + 2.0 * MARGIN) * s).ceil() as i32, (cal_y + (CAL_H + MARGIN) * s).ceil() as i32)
    }

    fn dx(&self) -> f32 {
        (1.0 - self.reveal.alpha()) * 28.0 * self.scale
    }

    fn clear_rect(&self, ctx: &Ctx) -> (f32, f32, f32, f32) {
        let s = self.scale;
        let fs = 12.0 * s;
        let w = ctx.text.measure(ctx.strings.clear_all, fs, Weight::Medium) + 20.0 * s;
        (MARGIN * s + WIDTH * s - w + self.dx(), MARGIN * s, w, 22.0 * s)
    }

    /// "Show less" and "Clear" of an open group whose header starts at `y`.
    fn header_buttons(&self, ctx: &Ctx, y: f32) -> [(f32, f32, f32, f32); 2] {
        let s = self.scale;
        let width = |t: &str| ctx.text.measure(t, 12.0 * s, Weight::Medium) + 20.0 * s;
        let (less, clear) = (width(ctx.strings.show_less), width(ctx.strings.clear_all));
        let right = (MARGIN + WIDTH) * s + self.dx();
        [(right - clear - 6.0 * s - less, y, less, 22.0 * s), (right - clear, y, clear, 22.0 * s)]
    }

    /// Whether the pointer is on card `i`, which then shows its close button.
    fn hovering(&self, i: usize) -> bool {
        matches!(self.hover, Some(Hit::Card(k) | Hit::Close(k) | Hit::Stack(k) | Hit::CloseStack(k)) if k == i)
    }

    fn hit(&self, ctx: &Ctx, x: f32, y: f32) -> Option<Hit> {
        if !self.notes.is_empty() && inside(self.clear_rect(ctx), x, y) {
            return Some(Hit::Clear);
        }
        let s = self.scale;
        let cx = MARGIN * s + self.dx();
        for row in self.layout(ctx).0 {
            match row {
                Row::Header { i, y: hy } => {
                    let [less, clear] = self.header_buttons(ctx, hy);
                    if inside(less, x, y) {
                        return Some(Hit::ShowLess(i));
                    }
                    if inside(clear, x, y) {
                        return Some(Hit::ClearGroup(i));
                    }
                }
                Row::Card { i, y: cy, h, behind } => {
                    let stack = behind > 0;
                    if self.hovering(i) && inside(close_rect(cx, cy, s), x, y) {
                        return Some(if stack { Hit::CloseStack(i) } else { Hit::Close(i) });
                    }
                    if inside((cx, cy, WIDTH * s, h + behind as f32 * PEEK * s), x, y) {
                        return Some(if stack { Hit::Stack(i) } else { Hit::Card(i) });
                    }
                }
            }
        }
        None
    }

    /// Removes every notification of note `i`'s app, telling the host of each.
    fn dismiss_group(&mut self, i: usize) {
        let Some(app) = self.notes.get(i).map(|n| n.app.clone()) else { return };
        for n in self.notes.iter().filter(|n| n.app == app) {
            self.events.push(NoteEvent::Dismiss(n.id));
        }
        self.notes.retain(|n| n.app != app);
        self.open.retain(|a| *a != app);
    }

    pub fn mouse_move(&mut self, ctx: &Ctx, x: f32, y: f32) {
        self.hover = self.hit(ctx, x, y);
    }
    pub fn mouse_leave(&mut self) {
        self.hover = None;
    }
    pub fn mouse_down(&mut self, ctx: &Ctx, x: f32, y: f32) {
        self.pressed = self.hit(ctx, x, y);
    }
    pub fn mouse_up(&mut self, ctx: &Ctx, x: f32, y: f32) {
        let Some(p) = self.pressed.take() else { return };
        if self.hit(ctx, x, y) != Some(p) {
            return;
        }
        match p {
            Hit::Card(i) => self.events.extend(self.notes.get(i).map(|n| NoteEvent::Open(n.id))),
            Hit::Close(i) => {
                if i < self.notes.len() {
                    let n = self.notes.remove(i);
                    self.events.push(NoteEvent::Dismiss(n.id));
                }
            }
            Hit::Stack(i) => self.open.extend(self.notes.get(i).map(|n| n.app.clone())),
            Hit::ShowLess(i) => {
                if let Some(n) = self.notes.get(i) {
                    self.open.retain(|a| *a != n.app);
                }
            }
            Hit::CloseStack(i) | Hit::ClearGroup(i) => self.dismiss_group(i),
            Hit::Clear => {
                self.notes.clear();
                self.events.push(NoteEvent::ClearAll);
            }
        }
        self.hover = None;
    }

    pub fn close(&mut self) {
        self.reveal.close();
    }
    pub fn closing(&self) -> bool {
        self.reveal.closing()
    }
    pub fn finished(&self) -> bool {
        self.reveal.finished()
    }
    pub fn animating(&self) -> bool {
        self.reveal.animating()
    }
    pub fn update(&mut self, dt: f32) {
        self.reveal.update(dt);
    }

    fn draw_pill(&self, pm: &mut Pixmap, ctx: &Ctx, r: (f32, f32, f32, f32), label: &str, pressed: bool) {
        let s = self.scale;
        let th = ctx.theme;
        plate(pm, ctx, self.backdrop.as_ref(), r.0, r.1, r.2, r.3, r.3 / 2.0, s);
        if pressed && let Some(p) = gfx::squircle(r.0, r.1, r.2, r.3, r.3 / 2.0) {
            gfx::fill(pm, &p, th.separator());
        }
        let fs = 12.0 * s;
        ctx.text.draw(pm, label, r.0 + 10.0 * s, r.1 + r.3 / 2.0 + ctx.text.cap_height(fs) / 2.0, fs, Weight::Medium, th.label(), None);
    }

    fn draw_header(&self, pm: &mut Pixmap, ctx: &Ctx, i: usize, y: f32) {
        let s = self.scale;
        let [less, clear] = self.header_buttons(ctx, y);
        let x = MARGIN * s + self.dx() + 6.0 * s;
        let fs = 15.0 * s;
        let name = ctx.text.ellipsize(&self.notes[i].app, fs, Weight::Bold, less.0 - x - 8.0 * s);
        let base = (y + 11.0 * s + ctx.text.cap_height(fs) / 2.0).round();
        // White over a shadow: the name sits straight on the wallpaper.
        ctx.text.draw(pm, &name, x, base + s.round(), fs, Weight::Bold, rgba(0, 0, 0, 0.45), None);
        ctx.text.draw(pm, &name, x, base, fs, Weight::Bold, rgba(255, 255, 255, 1.0), None);
        self.draw_pill(pm, ctx, less, ctx.strings.show_less, self.pressed == Some(Hit::ShowLess(i)));
        self.draw_pill(pm, ctx, clear, ctx.strings.clear_all, self.pressed == Some(Hit::ClearGroup(i)));
    }

    pub fn draw(&self, pm: &mut Pixmap, ctx: &Ctx) {
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let s = self.scale;
        let x = MARGIN * s + self.dx();
        let (rows, cal_y) = self.layout(ctx);
        // Keep the gaps between cards clickable so the panel does not flicker
        // between the pointer's targets.
        gfx::put_rect(pm, x, MARGIN * s, WIDTH * s, cal_y - MARGIN * s, [0, 0, 0, 1]);
        if !self.notes.is_empty() {
            self.draw_pill(pm, ctx, self.clear_rect(ctx), ctx.strings.clear_all, self.pressed == Some(Hit::Clear));
        }
        for row in rows {
            match row {
                Row::Header { i, y } => self.draw_header(pm, ctx, i, y),
                Row::Card { i, y, h, behind } => {
                    // Deepest first; the glass in front covers all but the edge.
                    for k in (1..=behind).rev() {
                        let (inset, drop) = (k as f32 * PEEK_INSET * s, k as f32 * PEEK * s);
                        let (bx, by, bw, r) = (x + inset, y + drop, WIDTH * s - 2.0 * inset, CARD_R * s);
                        plate(pm, ctx, self.backdrop.as_ref(), bx, by, bw, h, r, s);
                        if let Some(p) = gfx::squircle(bx, by, bw, h, r) {
                            gfx::fill(pm, &p, rgba(0, 0, 0, 0.06 * k as f32));
                        }
                    }
                    let pressed = matches!(self.pressed, Some(Hit::Card(k) | Hit::Stack(k)) if k == i);
                    draw_card(pm, ctx, self.backdrop.as_ref(), &self.notes[i], x, y, s, self.hovering(i), pressed);
                }
            }
        }
        // Under the date in the menu bar: the right end of the column. macOS
        // fills widget rows from the left, but a lone small widget there sat
        // half a column away from the clock that opened it (owner, 2026-11-21).
        draw_calendar(pm, ctx, self.backdrop.as_ref(), self.today, x + (WIDTH - SMALL) * s, cal_y, s);
        panel::fade_all(pm, self.reveal.alpha());
    }
}

/// A banner for one new notification, top-right, sliding in from the edge.
pub struct Banner {
    scale: f32,
    pub note: NoteView,
    slide: Spring,
    backdrop: Option<Backdrop>,
    hover: bool,
    close_hover: bool,
    pressed: bool,
    closing: bool,
    pub events: Vec<NoteEvent>,
}

impl Banner {
    pub fn new(note: NoteView, scale: f32) -> Self {
        let mut slide = Spring::new(0.0, 0.42, 0.82).epsilon(0.002);
        slide.to(1.0);
        Self { scale, note, slide, backdrop: None, hover: false, close_hover: false, pressed: false, closing: false, events: Vec::new() }
    }

    pub fn window_size(&self, ctx: &Ctx) -> (i32, i32) {
        let s = self.scale;
        (((WIDTH + 2.0 * MARGIN) * s).ceil() as i32, (card_h(ctx, &self.note, s) + 2.0 * MARGIN * s).ceil() as i32)
    }

    pub fn close(&mut self) {
        if !self.closing {
            self.closing = true;
            self.slide = Spring::new(self.slide.value, 0.3, 1.0).epsilon(0.002);
            self.slide.to(0.0);
        }
    }
    pub fn finished(&self) -> bool {
        self.closing && self.slide.settled()
    }
    pub fn set_backdrop(&mut self, behind: &Pixmap) {
        self.backdrop = Some(Backdrop::new(behind));
    }

    /// The host times the banner out; the pointer on it keeps it up.
    pub fn hovered(&self) -> bool {
        self.hover
    }
    pub fn animating(&self) -> bool {
        !self.slide.settled()
    }
    pub fn update(&mut self, dt: f32) {
        self.slide.step(dt);
    }

    fn origin(&self) -> (f32, f32) {
        let s = self.scale;
        let off = (1.0 - self.slide.value.clamp(0.0, 1.2)) * (WIDTH + MARGIN) * s;
        (MARGIN * s + off, MARGIN * s)
    }

    pub fn mouse_move(&mut self, ctx: &Ctx, x: f32, y: f32) {
        let (ox, oy) = self.origin();
        let s = self.scale;
        self.hover = inside((ox, oy, WIDTH * s, card_h(ctx, &self.note, s)), x, y) || inside(close_rect(ox, oy, s), x, y);
        self.close_hover = self.hover && inside(close_rect(ox, oy, s), x, y);
    }
    pub fn mouse_leave(&mut self) {
        self.hover = false;
        self.close_hover = false;
        self.pressed = false;
    }
    pub fn mouse_down(&mut self) {
        self.pressed = self.hover;
    }
    pub fn mouse_up(&mut self) {
        if std::mem::take(&mut self.pressed) && self.hover {
            self.events.push(if self.close_hover { NoteEvent::Dismiss(self.note.id) } else { NoteEvent::Open(self.note.id) });
            self.close();
        }
    }

    pub fn draw(&self, pm: &mut Pixmap, ctx: &Ctx) {
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let (ox, oy) = self.origin();
        draw_card(pm, ctx, self.backdrop.as_ref(), &self.note, ox, oy, self.scale, self.hover, self.pressed && !self.close_hover);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn center() -> (Ctx, NotificationCenter) {
        let ctx = Ctx::new(crate::text::Text::bundled(), crate::theme::Theme { dark: true }, &crate::strings::Strings::EN);
        let note = |id, app: &str| NoteView { id, app: app.into(), title: "t".into(), body: "b".into(), time: "now".into(), icon: None, image: None };
        let notes = vec![note(1, "Chat"), note(2, "Mail"), note(3, "Chat"), note(4, "Chat"), note(5, "Chat")];
        let nc = NotificationCenter::new(notes, Today { year: 2026, month: 10, day: 21, weekday: 6 }, 2.0, 4000.0);
        (ctx, nc)
    }

    fn click(nc: &mut NotificationCenter, ctx: &Ctx, x: f32, y: f32) {
        nc.mouse_move(ctx, x, y);
        nc.mouse_down(ctx, x, y);
        nc.mouse_up(ctx, x, y);
    }

    fn shown(nc: &NotificationCenter, ctx: &Ctx) -> Vec<(i64, usize)> {
        nc.layout(ctx).0.iter().filter_map(|r| if let Row::Card { i, behind, .. } = *r { Some((nc.notes[i].id, behind)) } else { None }).collect()
    }

    /// Settled, so the column is not sliding.
    fn settled() -> (Ctx, NotificationCenter) {
        let (ctx, mut nc) = center();
        for _ in 0..240 {
            nc.update(1.0 / 60.0);
        }
        (ctx, nc)
    }

    fn top_card(nc: &NotificationCenter, ctx: &Ctx) -> (f32, f32) {
        let y = nc.layout(ctx).0.iter().find_map(|r| if let Row::Card { y, .. } = *r { Some(y) } else { None }).unwrap();
        ((MARGIN + 100.0) * 2.0, y + 40.0)
    }

    #[test]
    fn an_app_stacks_and_a_click_opens_it() {
        let (ctx, mut nc) = settled();
        assert_eq!(shown(&nc, &ctx), [(1, 2), (2, 0)]);
        let closed = nc.window_size(&ctx).1;
        let (x, y) = top_card(&nc, &ctx);
        click(&mut nc, &ctx, x, y);
        assert!(nc.events.is_empty());
        assert_eq!(shown(&nc, &ctx), [(1, 0), (3, 0), (4, 0), (5, 0), (2, 0)]);
        assert!(nc.window_size(&ctx).1 > closed);
        let Row::Header { y: hy, .. } = nc.layout(&ctx).0[0] else { panic!("no header") };
        let [less, _] = nc.header_buttons(&ctx, hy);
        click(&mut nc, &ctx, less.0 + 4.0, less.1 + 4.0);
        assert_eq!(shown(&nc, &ctx), [(1, 2), (2, 0)]);
    }

    #[test]
    fn clearing_a_group_dismisses_each_of_its_notes() {
        let (ctx, mut nc) = settled();
        let (x, y) = top_card(&nc, &ctx);
        click(&mut nc, &ctx, x, y);
        let Row::Header { y: hy, .. } = nc.layout(&ctx).0[0] else { panic!("no header") };
        let [_, clear] = nc.header_buttons(&ctx, hy);
        click(&mut nc, &ctx, clear.0 + 4.0, clear.1 + 4.0);
        assert_eq!(nc.events, [1, 3, 4, 5].map(NoteEvent::Dismiss));
        assert_eq!(shown(&nc, &ctx), [(2, 0)]);
    }

    #[test]
    fn month_lengths() {
        assert_eq!(days_in(2024, 1), 29);
        assert_eq!(days_in(2026, 1), 28);
        assert_eq!(days_in(2026, 10), 30);
        assert_eq!(days_in(2026, 11), 31);
    }
}
