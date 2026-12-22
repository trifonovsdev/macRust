//! The menu bar along the top edge of the screen.

use std::rc::Rc;

use tiny_skia::Pixmap;

use crate::gfx::{self, Image, rgba};
use crate::text::Weight;
use crate::wallpaper::Vibrancy;
use crate::{Ctx, WinRect, glyphs};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarItem {
    Logo,
    App,
    /// A menu of the active app (File, Edit...), by its place in `Status::menus`.
    Title(u8),
    Window,
    Lang,
    Battery,
    Wifi,
    Search,
    /// Control Center.
    Control,
    /// Orange/green dot while an app records the microphone or camera.
    Privacy,
    /// The moon shown while Do Not Disturb is on.
    Focus,
    /// A notification-area icon of another app, by tray id.
    Tray(u64),
    /// Opens the Notification Center.
    Clock,
    /// The strip at the very edge of the screen that shows the desktop, as
    /// at the end of the Windows taskbar. macOS has no such button.
    Desktop,
}

impl BarItem {
    pub fn is_menu(self) -> bool {
        matches!(self, BarItem::Logo | BarItem::App | BarItem::Title(_) | BarItem::Window)
    }
}

#[derive(Debug, PartialEq)]
pub enum BarEvent {
    /// Open the menu of `item`; `x` is its left edge and `bottom` the bar's bottom, window px.
    Open { item: BarItem, x: f32, bottom: f32 },
    CloseMenus,
    Click(BarItem),
    /// Right click on a tray icon; `x` is the icon's center, window px.
    Context { item: BarItem, x: f32 },
}

#[derive(Clone)]
pub struct TrayItem {
    pub id: u64,
    /// Extras (`extras::templates`) in a 16 pt box: dark glyph for light
    /// wallpapers, light glyph for dark ones.
    pub icon_dark: Option<Rc<Image>>,
    pub icon_light: Option<Rc<Image>>,
    /// Changes whenever the icon picture (or what it is drawn as) changes.
    pub stamp: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub app: String,
    /// Titles of the active app's own menus.
    pub menus: Vec<String>,
    /// The app brings a Window menu itself.
    pub own_window_menu: bool,
    pub lang: String,
    /// Charge percent and whether it is charging; `None` without a battery.
    pub battery: Option<(u8, bool)>,
    /// Connected to a network; `None` when unknown.
    pub wifi: Option<bool>,
    pub clock: String,
    pub mic: bool,
    pub camera: bool,
    /// Do Not Disturb is on.
    pub focus: bool,
}

// Points, measured on Tahoe 26.0 (TAHOE-SPEC.md section 2).
pub const HEIGHT: f32 = 24.0;
const FONT: f32 = 13.0;
const LOGO_X: f32 = 20.0;
const LOGO: f32 = 14.0;
/// Half the text-edge to text-edge gap between menu titles (21.5 pt).
const TITLE_PAD: f32 = 10.75;
/// Menus may take this much of the bar's width.
const MENUS_SHARE: f32 = 0.62;
/// The open-item capsule: content plus this per side, this tall.
const CAPSULE_PAD: f32 = 10.0;
const CAPSULE_H: f32 = 19.5;
/// Glyph-to-glyph gap of the status items and tray icons.
const STATUS_GAP: f32 = 20.0;
const CLOCK_RIGHT: f32 = 18.5;
const DATE_TIME_GAP: f32 = 8.5;
/// The Show Desktop strip: a hairline and the space up to the screen's edge,
/// clear of the clock's text.
const DESKTOP_W: f32 = 10.0;
const LINE_H: f32 = 12.0;
/// Strength of everything on the bar of an inactive display. Not measured.
const DIMMED: f32 = 0.45;
/// The recording dot sits right of the Control Center glyph.
const DOT: f32 = 4.5;
const DOT_GAP: f32 = 5.0;
const DOT_CLOCK_GAP: f32 = 17.5;
/// The box of a tray extra; its ink sets the slot width.
const TRAY: f32 = 16.0;
/// Status glyphs and the input badge sit this far below the text's cap
/// centre (BB +1, MM +0.5-1, NL +0.4-0.6 pt).
const GLYPH_DROP: f32 = 0.75;
const BADGE_H: f32 = 15.5;
const BADGE_PAD: f32 = 3.5;
const BADGE_FONT: f32 = 11.0;
// Search: glyph box and the share of it the ink covers (left offset, width),
// 12 pt wide as in Tahoe. Wi-Fi and Control Center draw their ink exactly:
// 16 and 12.5 pt wide (NL, BB).
const SEARCH: (f32, f32, f32) = (14.0, 0.12, 0.78);
const WIFI_W: f32 = 16.0;
const SWITCHES_W: f32 = 12.5;
/// The moon, as `SEARCH`: 12 pt of ink (inferred; no capture of it).
const FOCUS: (f32, f32, f32) = (15.0, 0.1, 0.8);

/// One laid-out item: hit area `a..b` and the drawn content `c0..c1`, window px.
#[derive(Clone, Copy, Debug)]
struct Slot {
    item: BarItem,
    a: f32,
    b: f32,
    c0: f32,
    c1: f32,
}

/// The input-source badge text: Tahoe shows «РУ» for Russian.
fn badge_text(code: &str) -> &str {
    if code == "RU" { "РУ" } else { code }
}

pub struct MenuBar {
    scale: f32,
    width: f32,
    status: Status,
    items: Vec<Slot>,
    hover: Option<BarItem>,
    /// Where the pointer was last reported.
    last_x: Option<f32>,
    pressed: Option<BarItem>,
    open: Option<BarItem>,
    /// Highlighted without a menu: the volume indicator hangs under it.
    lit: Option<BarItem>,
    dark_text: bool,
    tray: Vec<TrayItem>,
    desktop_button: bool,
    /// The bar of a display that is not the active one.
    dimmed: bool,
    pub events: Vec<BarEvent>,
}

impl MenuBar {
    pub fn new() -> Self {
        Self {
            scale: 1.0,
            width: 1920.0,
            status: Status::default(),
            items: Vec::new(),
            hover: None,
            last_x: None,
            pressed: None,
            open: None,
            lit: None,
            dark_text: true,
            tray: Vec::new(),
            desktop_button: false,
            dimmed: false,
            events: Vec::new(),
        }
    }

    pub fn set_screen(&mut self, w: f32, scale: f32, ctx: &Ctx) {
        self.width = w;
        self.scale = scale;
        self.relayout(ctx);
    }

    pub fn set_desktop_button(&mut self, on: bool, ctx: &Ctx) {
        self.desktop_button = on;
        self.relayout(ctx);
    }

    /// Shows what `other` shows, laid out for this bar's own display.
    pub fn mirror(&mut self, other: &MenuBar, ctx: &Ctx) {
        self.status = other.status.clone();
        self.tray = other.tray.clone();
        self.desktop_button = other.desktop_button;
        self.relayout(ctx);
    }

    /// Returns true when it changed.
    pub fn set_dimmed(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.dimmed, on) != on
    }

    pub fn height_px(&self) -> i32 {
        (HEIGHT * self.scale).round() as i32
    }

    pub fn window_rect(&self) -> WinRect {
        WinRect { x: 0, y: 0, w: self.width as i32, h: self.height_px() }
    }

    /// Returns true when something visible changed.
    pub fn set_status(&mut self, st: Status, ctx: &Ctx) -> bool {
        if st == self.status {
            return false;
        }
        self.status = st;
        self.relayout(ctx);
        true
    }

    /// Returns true when the icons changed.
    pub fn set_tray(&mut self, tray: Vec<TrayItem>, ctx: &Ctx) -> bool {
        let same = tray.len() == self.tray.len()
            && tray.iter().zip(&self.tray).all(|(a, b)| a.id == b.id && a.stamp == b.stamp);
        if same {
            return false;
        }
        self.tray = tray;
        self.relayout(ctx);
        true
    }

    /// Screen-independent rect (window px) of a tray icon, for the tray host.
    pub fn item_rect(&self, item: BarItem) -> Option<(f32, f32)> {
        self.items.iter().find(|sl| sl.item == item).map(|sl| (sl.a, sl.b))
    }

    /// Left end of an item's open-item capsule, window px: Tahoe hangs the
    /// item's menu from there.
    pub fn capsule_left(&self, item: BarItem) -> Option<f32> {
        self.items.iter().find(|sl| sl.item == item).map(|sl| sl.c0 - CAPSULE_PAD * self.scale)
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// Picks dark or light text from the wallpaper behind the bar.
    pub fn update_contrast(&mut self, ctx: &Ctx) {
        match &ctx.vibrancy {
            Some(v) => self.contrast_with(v),
            None => self.dark_text = !ctx.theme.dark,
        }
    }

    /// The same for a display whose wallpaper is not the one in `Ctx`.
    pub fn contrast_with(&mut self, wall: &Vibrancy) {
        self.dark_text = wall.luma(0.0, 0.0, self.width, HEIGHT * self.scale) > 0.52;
    }

    /// Left and Right move between open menus and wrap around.
    pub fn step_menu(&mut self, dir: i32) {
        let menus: Vec<BarItem> = self.items.iter().map(|sl| sl.item).filter(|i| i.is_menu()).collect();
        let Some(at) = self.open.and_then(|o| menus.iter().position(|m| *m == o)) else { return };
        let item = menus[(at as i32 + dir).rem_euclid(menus.len() as i32) as usize];
        let x = self.capsule_left(item).unwrap_or(0.0);
        self.open = Some(item);
        self.events.push(BarEvent::Open { item, x, bottom: self.bottom() });
    }

    pub fn set_open(&mut self, item: Option<BarItem>) {
        self.open = item;
    }

    pub fn set_lit(&mut self, item: Option<BarItem>) {
        self.lit = item;
    }

    pub fn open_item(&self) -> Option<BarItem> {
        self.open
    }

    fn relayout(&mut self, ctx: &Ctx) {
        let s = self.scale;
        let fs = FONT * s;
        let t = &ctx.text;
        let mut items: Vec<Slot> = Vec::new();
        // Left: logo and menu titles, text edge to text edge 21.5 pt.
        let lx = (LOGO_X * s).round();
        let lw = (LOGO * s).round();
        items.push(Slot { item: BarItem::Logo, a: 0.0, b: lx + lw + TITLE_PAD * s, c0: lx, c1: lx + lw });
        let mut x = lx + lw + 2.0 * TITLE_PAD * s;
        let mut title = |item: BarItem, w: f32, items: &mut Vec<Slot>| {
            items.push(Slot { item, a: x - TITLE_PAD * s, b: x + w + TITLE_PAD * s, c0: x, c1: x + w });
            x += w + 2.0 * TITLE_PAD * s;
        };
        if !self.status.app.is_empty() {
            title(BarItem::App, t.measure(&self.status.app, fs, Weight::Bold), &mut items);
        }
        // An app with many menus gives way to the status items on the right.
        let window_w = t.measure(ctx.strings.window, fs, Weight::Regular) + 2.0 * TITLE_PAD * s;
        let limit = self.width * MENUS_SHARE - if self.status.own_window_menu { 0.0 } else { window_w };
        for (i, name) in self.status.menus.iter().enumerate().take(u8::MAX as usize) {
            let w = t.measure(name, fs, Weight::Regular);
            if items.last().map_or(0.0, |l| l.b) + w + 2.0 * TITLE_PAD * s > limit {
                break;
            }
            title(BarItem::Title(i as u8), w, &mut items);
        }
        if !self.status.own_window_menu {
            title(BarItem::Window, window_w - 2.0 * TITLE_PAD * s, &mut items);
        }

        // Right: the clock's text ends 18.5 pt from the edge; every other
        // item is its ink width with 20 pt between neighbours.
        let (date, time) = split_clock(&self.status.clock);
        let mut cw = t.measure(date, fs, Weight::Regular);
        if let Some(time) = time {
            cw += DATE_TIME_GAP * s + t.measure(time, fs, Weight::Regular);
        }
        let right = self.width - CLOCK_RIGHT * s;
        let half = STATUS_GAP * s / 2.0;
        let mut edge = self.width;
        if self.desktop_button {
            edge -= (DESKTOP_W * s).round();
            items.push(Slot { item: BarItem::Desktop, a: edge, b: f32::INFINITY, c0: edge, c1: self.width });
        }
        items.push(Slot { item: BarItem::Clock, a: right - cw - half, b: edge, c0: right - cw, c1: right });
        let mut r = right - cw - if self.status.mic || self.status.camera { DOT_CLOCK_GAP * s + DOT * s + DOT_GAP * s } else { STATUS_GAP * s };
        let push = |item: BarItem, w: f32, items: &mut Vec<Slot>, r: &mut f32| {
            // Whole-pixel left edges keep 1x glyphs and tray icons crisp.
            let c0 = (*r - w).round();
            let b = items.last().map_or(*r + half, |l| l.a);
            items.push(Slot { item, a: c0 - half, b, c0, c1: c0 + w });
            *r = c0 - STATUS_GAP * s;
        };
        push(BarItem::Control, SWITCHES_W * s, &mut items, &mut r);
        if self.status.mic || self.status.camera {
            // Control Center was pushed right after the clock; the dot widens it.
            let n = items.len();
            let (head, cc) = items.split_at_mut(n - 1);
            cc[0].c1 += (DOT_GAP + DOT) * s;
            cc[0].b = cc[0].c1 + DOT_CLOCK_GAP * s / 2.0;
            head[n - 2].a = cc[0].b;
        }
        push(BarItem::Search, SEARCH.0 * SEARCH.2 * s, &mut items, &mut r);
        if self.status.wifi.is_some() {
            push(BarItem::Wifi, WIFI_W * s, &mut items, &mut r);
        }
        if self.status.focus {
            push(BarItem::Focus, FOCUS.0 * FOCUS.2 * s, &mut items, &mut r);
        }
        if !self.status.lang.is_empty() {
            let w = t.measure(badge_text(&self.status.lang), BADGE_FONT * s, Weight::Medium) + 2.0 * BADGE_PAD * s;
            push(BarItem::Lang, w.round(), &mut items, &mut r);
        }
        if let Some((pct, _)) = self.status.battery {
            let tw = t.measure(&format!("{pct}%"), fs, Weight::Regular);
            push(BarItem::Battery, tw + 32.0 * s, &mut items, &mut r);
        }
        // Tray icons fill leftwards but never run into the app menus.
        let menus_end = items.iter().filter(|sl| sl.item.is_menu()).map(|sl| sl.b).fold(0.0, f32::max);
        for ti in &self.tray {
            let (i0, i1) = ti.icon_light.as_deref().map_or((0.0, 1.0), ink_span);
            let w = ((i1 - i0) * TRAY * s).round().max(1.0);
            if r - w < menus_end + 40.0 * s {
                break;
            }
            push(BarItem::Tray(ti.id), w, &mut items, &mut r);
        }
        self.items = items;
    }

    fn item_at(&self, x: f32) -> Option<(BarItem, f32)> {
        // Menus drop from the left end of their capsule.
        self.items.iter().find(|sl| x >= sl.a && x < sl.b).map(|sl| (sl.item, sl.c0 - CAPSULE_PAD * self.scale))
    }

    fn bottom(&self) -> f32 {
        self.height_px() as f32
    }

    pub fn mouse_move(&mut self, x: f32, _y: f32) {
        let hit = self.item_at(x);
        self.hover = hit.map(|h| h.0);
        // Windows repeats the last move when a window opens near the pointer: a
        // pointer at rest must not take back the menu the arrow keys left.
        let moved = self.last_x.replace(x) != Some(x);
        // While a menu is open, sliding across titles switches menus.
        if moved
            && let (Some(open), Some((item, ix))) = (self.open, hit)
            && item.is_menu()
            && item != open
        {
            self.open = Some(item);
            self.events.push(BarEvent::Open { item, x: ix, bottom: self.bottom() });
        }
    }

    /// The tray icon under the pointer, if any.
    pub fn hovered_tray(&self) -> Option<u64> {
        match self.hover {
            Some(BarItem::Tray(id)) => Some(id),
            _ => None,
        }
    }

    pub fn mouse_leave(&mut self) {
        self.hover = None;
        self.pressed = None;
    }

    pub fn mouse_down(&mut self, x: f32, _y: f32) {
        let Some((item, ix)) = self.item_at(x) else {
            if self.open.is_some() {
                self.open = None;
                self.events.push(BarEvent::CloseMenus);
            }
            return;
        };
        if item.is_menu() {
            if self.open == Some(item) {
                self.open = None;
                self.events.push(BarEvent::CloseMenus);
            } else {
                self.open = Some(item);
                self.events.push(BarEvent::Open { item, x: ix, bottom: self.bottom() });
            }
        } else {
            self.pressed = Some(item);
        }
    }

    pub fn right_click(&mut self, x: f32) {
        if let Some((item @ BarItem::Tray(_), a)) = self.item_at(x) {
            let b = self.item_rect(item).map(|r| r.1).unwrap_or(a);
            self.events.push(BarEvent::Context { item, x: (a + b) / 2.0 });
        }
    }

    pub fn mouse_up(&mut self, x: f32, _y: f32) {
        if let Some(p) = self.pressed.take()
            && self.item_at(x).map(|h| h.0) == Some(p)
        {
            if self.open.is_some() {
                self.open = None;
                self.events.push(BarEvent::CloseMenus);
            }
            self.events.push(BarEvent::Click(p));
        }
    }

    pub fn draw(&self, pm: &mut Pixmap, ctx: &Ctx) {
        let s = self.scale;
        let (w, h) = (pm.width() as f32, pm.height() as f32);
        // As in macOS 26 the bar has no material at all; alpha 1 only keeps
        // the whole strip clickable.
        gfx::put_rect(pm, 0.0, 0.0, w, h, [0, 0, 0, 1]);
        let fg = if self.dark_text { rgba(0, 0, 0, 0.86) } else { rgba(255, 255, 255, 0.96) };
        // A white wash over the wallpaper, as the measured capsule (25,125,175) -> (117,200,243).
        let lit_bg = if self.dark_text { rgba(0, 0, 0, 0.11) } else { rgba(255, 255, 255, 0.4) };
        let fs = FONT * s;
        let base = (h / 2.0 + ctx.text.cap_height(fs) / 2.0).round();
        let mid = base - ctx.text.cap_height(fs) / 2.0 + GLYPH_DROP * s;
        let mut dot = None;
        for sl in &self.items {
            let (item, x0, x1) = (sl.item, sl.c0, sl.c1);
            if item == BarItem::Desktop {
                let over = self.hover == Some(item);
                if over {
                    let wash = if self.pressed == Some(item) { lit_bg } else { faded(lit_bg, 0.6) };
                    gfx::fill_rect(pm, x0, 0.0, x1 - x0, h, wash);
                }
                let line = s.round().max(1.0);
                let lh = (LINE_H * s).round();
                if !over {
                    gfx::fill_rect(pm, x0, ((h - lh) / 2.0).round(), line, lh, faded(fg, 0.35));
                }
                continue;
            }
            let lit = self.open == Some(item) || self.lit == Some(item) || (self.pressed == Some(item) && self.hover == Some(item));
            let ch = (CAPSULE_H * s).round();
            let cy = ((h - ch) / 2.0).round();
            let pad = CAPSULE_PAD * s;
            if lit && let Some(p) = gfx::squircle(x0 - pad, cy, x1 - x0 + 2.0 * pad, ch, ch / 2.0) {
                gfx::fill(pm, &p, lit_bg);
            }
            // Top-left of a glyph box whose ink starts at x0, centred vertically.
            let gl = |g: (f32, f32, f32)| ((x0 - g.0 * g.1 * s).round(), (mid - g.0 * s / 2.0).round(), g.0 * s);
            match item {
                BarItem::Logo => glyphs::logo(pm, x0, (mid - (x1 - x0) / 2.0).round(), x1 - x0, fg, false),
                BarItem::App => {
                    ctx.text.draw(pm, &self.status.app, x0, base, fs, Weight::Bold, fg, None);
                }
                BarItem::Title(i) => {
                    let name = self.status.menus.get(i as usize).map_or("", String::as_str);
                    ctx.text.draw(pm, name, x0, base, fs, Weight::Regular, fg, None);
                }
                BarItem::Window => {
                    ctx.text.draw(pm, ctx.strings.window, x0, base, fs, Weight::Regular, fg, None);
                }
                BarItem::Lang => self.draw_badge(pm, ctx, x0, x1, mid, fg),
                BarItem::Battery => {
                    if let Some((pct, charging)) = self.status.battery {
                        let tw = ctx.text.draw(pm, &format!("{pct}%"), x0, base, fs, Weight::Regular, fg, None);
                        let (bw, bh) = (26.0 * s, 12.0 * s);
                        glyphs::battery(pm, (x0 + tw + 6.0 * s).round(), (mid - bh / 2.0).round(), bw, bh, fg, pct, charging);
                    }
                }
                BarItem::Wifi => {
                    let w = WIFI_W * s;
                    glyphs::wifi(pm, x0, (mid - w * 0.37).round(), w, fg, self.status.wifi.unwrap_or(false));
                }
                BarItem::Search => {
                    let (gx, gy, gs) = gl(SEARCH);
                    glyphs::magnifier(pm, gx, gy, gs, fg);
                }
                BarItem::Control => {
                    let w = SWITCHES_W * s;
                    glyphs::switches(pm, x0, (mid - w * 0.48).round(), w, fg);
                    if self.status.mic || self.status.camera {
                        // Orange: microphone; green: camera (it implies the microphone too).
                        let c = if self.status.camera { rgba(52, 199, 89, 1.0) } else { rgba(255, 149, 0, 1.0) };
                        dot = gfx::circle(x1 - DOT * s / 2.0, mid, DOT * s / 2.0).map(|p| (p, c));
                    }
                }
                BarItem::Focus => {
                    let (gx, gy, gs) = gl(FOCUS);
                    glyphs::moon(pm, gx, gy, gs, fg);
                }
                BarItem::Privacy | BarItem::Desktop => {}
                BarItem::Tray(id) => {
                    let item = self.tray.iter().find(|t| t.id == id);
                    let img = item.and_then(|t| if self.dark_text { t.icon_dark.as_ref() } else { t.icon_light.as_ref() });
                    if let Some(img) = img {
                        let size = TRAY * s;
                        let x = (x0 - ink_span(img).0 * size).round();
                        img.draw(pm, x, (mid - size / 2.0).round(), size, fg.alpha(), false);
                    }
                }
                BarItem::Clock => {
                    let (date, time) = split_clock(&self.status.clock);
                    let dw = ctx.text.draw(pm, date, x0, base, fs, Weight::Regular, fg, None);
                    if let Some(time) = time {
                        ctx.text.draw(pm, time, x0 + dw + DATE_TIME_GAP * s, base, fs, Weight::Regular, fg, None);
                    }
                }
            }
        }
        if self.dimmed {
            // The finished strip, so that overlapping strokes do not show; 1 keeps it clickable.
            for px in pm.data_mut().chunks_exact_mut(4) {
                for v in px.iter_mut() {
                    *v = (*v as f32 * DIMMED).round() as u8;
                }
                px[3] = px[3].max(1);
            }
        }
        // The recording dot is never dimmed.
        if let Some((p, c)) = dot {
            gfx::fill(pm, &p, c);
        }
    }

    /// The input source as Tahoe draws it: a rounded badge in the text
    /// colour with the letters cut out of it.
    fn draw_badge(&self, pm: &mut Pixmap, ctx: &Ctx, x0: f32, x1: f32, mid: f32, fg: tiny_skia::Color) {
        let s = self.scale;
        let (bw, bh) = ((x1 - x0).round() as u32, (BADGE_H * s).round() as u32);
        let (Some(mut badge), Some(mut letters)) = (Pixmap::new(bw, bh), Pixmap::new(bw, bh)) else { return };
        if let Some(p) = gfx::squircle(0.0, 0.0, bw as f32, bh as f32, 4.5 * s) {
            gfx::fill(&mut badge, &p, fg);
        }
        let text = badge_text(&self.status.lang);
        let fs = BADGE_FONT * s;
        let tw = ctx.text.measure(text, fs, Weight::Medium);
        let base = (bh as f32 / 2.0 + ctx.text.cap_height(fs) / 2.0).round();
        ctx.text.draw(&mut letters, text, ((bw as f32 - tw) / 2.0).round(), base, fs, Weight::Medium, rgba(0, 0, 0, 1.0), None);
        for (b, l) in badge.data_mut().chunks_exact_mut(4).zip(letters.data().chunks_exact(4)) {
            let keep = 255 - l[3] as u32;
            for v in b.iter_mut() {
                *v = (*v as u32 * keep / 255) as u8;
            }
        }
        let y = (mid - bh as f32 / 2.0).round() as i32;
        pm.draw_pixmap(x0.round() as i32, y, badge.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
    }
}

fn faded(mut c: tiny_skia::Color, by: f32) -> tiny_skia::Color {
    c.apply_opacity(by);
    c
}

/// Left and right ends of an image's ink, as fractions of its width.
fn ink_span(img: &Image) -> (f32, f32) {
    let pm = img.base();
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let d = pm.data();
    let inked = |x: usize| (0..h).any(|y| d[(y * w + x) * 4 + 3] > 12);
    match ((0..w).find(|&x| inked(x)), (0..w).rev().find(|&x| inked(x))) {
        (Some(a), Some(b)) => (a as f32 / w as f32, (b + 1) as f32 / w as f32),
        _ => (0.0, 1.0),
    }
}

/// The clock string carries date and time separated by two spaces; Tahoe
/// puts a fixed gap there: 10 pt of clear space from «.» to «1» (NL).
fn split_clock(clock: &str) -> (&str, Option<&str>) {
    match clock.split_once("  ") {
        Some((d, t)) => (d, Some(t)),
        None => (clock, None),
    }
}

impl Default for MenuBar {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::Strings;
    use crate::text::Text;
    use crate::theme::Theme;

    fn bar(scale: f32) -> (MenuBar, Ctx) {
        let ctx = Ctx::new(Text::bundled(), Theme { dark: true }, &Strings::RU);
        let mut bar = MenuBar::new();
        bar.set_screen(1920.0 * scale, scale, &ctx);
        bar.set_status(
            Status { app: "Проводник".into(), lang: "RU".into(), wifi: Some(true), clock: Strings::RU.clock(6, 21, 10, 14, 36), ..Status::default() },
            &ctx,
        );
        (bar, ctx)
    }

    fn slot(bar: &MenuBar, item: BarItem) -> Slot {
        *bar.items.iter().find(|s| s.item == item).unwrap()
    }

    #[test]
    fn a_resting_pointer_does_not_undo_the_arrow_keys() {
        let (mut bar, _) = bar(1.0);
        let logo = slot(&bar, BarItem::Logo);
        let x = (logo.a + logo.b) / 2.0;
        bar.mouse_move(x, 12.0);
        bar.mouse_down(x, 12.0);
        bar.step_menu(1);
        let next = bar.open_item();
        assert!(next.is_some() && next != Some(BarItem::Logo));
        bar.events.clear();
        bar.mouse_move(x, 12.0);
        assert!(bar.events.is_empty() && bar.open_item() == next);
        bar.mouse_move(x + 1.0, 12.0);
        assert_eq!(bar.open_item(), Some(BarItem::Logo));
    }

    #[test]
    fn layout_follows_tahoe_spacing() {
        for scale in [1.0, 2.0] {
            let (bar, _) = bar(scale);
            let logo = slot(&bar, BarItem::Logo);
            assert_eq!(logo.c0, 20.0 * scale);
            let app = slot(&bar, BarItem::App);
            let win = slot(&bar, BarItem::Window);
            assert!((app.c0 - logo.c1 - 21.5 * scale).abs() < 0.01);
            assert!((win.c0 - app.c1 - 21.5 * scale).abs() < 0.01);
            let clock = slot(&bar, BarItem::Clock);
            assert!((1920.0 * scale - clock.c1 - 18.5 * scale).abs() < 0.01);
            let (cc, search, wifi, lang) =
                (slot(&bar, BarItem::Control), slot(&bar, BarItem::Search), slot(&bar, BarItem::Wifi), slot(&bar, BarItem::Lang));
            for (l, r) in [(search, cc), (wifi, search), (lang, wifi)] {
                assert!(((r.c0 - l.c1) - STATUS_GAP * scale).abs() <= 1.0, "{:?} -> {:?}", l.item, r.item);
                // Hit areas tile the bar without holes.
                assert_eq!(l.b, r.a);
            }
            assert_eq!(badge_text("RU"), "РУ");
            assert_eq!(badge_text("EN"), "EN");
        }
    }

    #[test]
    fn the_desktop_strip_ends_at_the_screen_edge_and_leaves_the_clock_alone() {
        for scale in [1.0, 1.25, 2.0] {
            let (mut bar, ctx) = bar(scale);
            let before = slot(&bar, BarItem::Clock);
            bar.set_desktop_button(true, &ctx);
            let (clock, strip) = (slot(&bar, BarItem::Clock), slot(&bar, BarItem::Desktop));
            assert_eq!((clock.c0, clock.c1), (before.c0, before.c1));
            assert_eq!(clock.b, strip.a);
            assert!(strip.a > clock.c1 + 6.0 * scale);
            // The last pixel of the bar's top right corner hits it.
            let x = 1920.0 * scale - 1.0;
            bar.mouse_down(x, 0.0);
            bar.mouse_move(x, 0.0);
            bar.mouse_up(x, 0.0);
            assert_eq!(bar.events, vec![BarEvent::Click(BarItem::Desktop)]);
        }
    }

    #[test]
    fn a_mirrored_bar_fits_its_own_display_and_dims() {
        let (mut main, ctx) = bar(1.0);
        main.set_desktop_button(true, &ctx);
        let mut other = MenuBar::new();
        other.set_screen(2560.0 * 1.5, 1.5, &ctx);
        other.mirror(&main, &ctx);
        assert_eq!(other.status(), main.status());
        assert_eq!(other.height_px(), 36);
        assert_eq!(slot(&other, BarItem::Desktop).c1, 3840.0);
        let ink = |b: &MenuBar| {
            let mut pm = Pixmap::new(3840, 36).unwrap();
            b.draw(&mut pm, &ctx);
            pm.data().chunks_exact(4).map(|p| p[3] as u32).max().unwrap()
        };
        let full = ink(&other);
        assert!(other.set_dimmed(true) && !other.set_dimmed(true));
        let dim = ink(&other);
        assert!(dim < full * 6 / 10 && dim > full / 4, "{dim} of {full}");
    }

    #[test]
    fn menus_drop_from_the_capsule_edge() {
        let (mut bar, _) = bar(1.0);
        let app = slot(&bar, BarItem::App);
        bar.mouse_down(app.c0 + 2.0, 10.0);
        assert_eq!(bar.events, vec![BarEvent::Open { item: BarItem::App, x: app.c0 - CAPSULE_PAD, bottom: 24.0 }]);
    }

    #[test]
    fn tray_slots_hug_the_ink_and_sit_on_the_glyph_line() {
        let (mut bar, ctx) = bar(1.0);
        // A 64 px template whose ink covers columns 16..40: 6 pt of a 16 pt box.
        let mut pm = Pixmap::new(64, 64).unwrap();
        gfx::fill_rect(&mut pm, 16.0, 8.0, 24.0, 48.0, rgba(255, 255, 255, 1.0));
        let img = Rc::new(Image::new(pm));
        bar.set_tray(vec![TrayItem { id: 7, icon_dark: Some(img.clone()), icon_light: Some(img), stamp: 1 }], &ctx);
        let t = slot(&bar, BarItem::Tray(7));
        assert_eq!(t.c1 - t.c0, 6.0);
        let lang = slot(&bar, BarItem::Lang);
        assert!(((lang.c0 - t.c1) - STATUS_GAP).abs() <= 1.0);
        let mut pm = Pixmap::new(1920, 24).unwrap();
        bar.draw(&mut pm, &ctx);
        let inked = |x: u32, y: u32| pm.pixel(x, y).unwrap().alpha() > 128;
        let x = (t.c0 + 3.0) as u32;
        let rows: Vec<u32> = (0..24).filter(|&y| inked(x, y)).collect();
        // 12 pt of ink centred 0.75 pt under the cap centre (12.3 at 1x).
        let mid = (rows[0] + rows[rows.len() - 1] + 1) as f32 / 2.0;
        assert!((mid - 13.0).abs() <= 0.5, "{rows:?}");
        assert!(inked(t.c0 as u32, 12) && !inked(t.c0 as u32 - 1, 12));
    }
}
