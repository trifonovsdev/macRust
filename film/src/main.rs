//! Renders the macRust film: the real UI components over cut-paper walls.
//!
//! film still <seconds> <out.png> | film run <first frame> <last frame>  (RGBA on stdout)
mod paper;

use std::io::Write;
use std::rc::Rc;

use ab_glyph::FontArc;
use macrust_ui::control::{ControlCenter, ControlState, NowPlayingView};
use macrust_ui::dock::{Dock, DockConfig, DockEntry, Fallback, Section as DockSection};
use macrust_ui::files::art::{Art, PlaceIcon};
use macrust_ui::files::format::Civil;
use macrust_ui::files::layout::View;
use macrust_ui::files::model::Entry;
use macrust_ui::files::strings::FileStrings;
use macrust_ui::files::view::vk;
use macrust_ui::files::{Browser, Place, Section};
use macrust_ui::gfx::{self, Image, rgba};
use macrust_ui::menu::{MenuEntry, PopupMenu, SUB_OVERLAP};
use macrust_ui::menubar::{BarItem, MenuBar, Status};
use macrust_ui::mission::{self, Motion};
use macrust_ui::notify::{Banner, NoteView};
use macrust_ui::scale::Rect;
use macrust_ui::spotlight::{Glyph, Row, Spotlight};
use macrust_ui::strings::Strings;
use macrust_ui::switcher::{Switcher, SwitcherItem};
use macrust_ui::text::{Text, Weight};
use macrust_ui::theme::Theme;
use macrust_ui::tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
use macrust_ui::wallpaper::Vibrancy;
use macrust_ui::{Ctx, Key, Mods, WinRect, search};
use paper::*;

const FPS: f32 = 60.0;
const SLIDE: f32 = 0.85;
/// When each scene's sheet starts to slide in; the music's phrases begin
/// about 0.4 s later.
const STARTS: [f32; 9] = [0.0, 3.55, 7.5, 11.6, 15.05, 18.15, 23.15, 26.95, 30.45];
const END: f32 = 36.0;

/// The one curve of the film: cubic-bezier(0.4, 0, 0.2, 1).
fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let b = |t: f32, a: f32, c: f32| {
        3.0 * (1.0 - t) * (1.0 - t) * t * a + 3.0 * (1.0 - t) * t * t * c + t * t * t
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..24 {
        let m = (lo + hi) / 2.0;
        if b(m, 0.4, 0.2) < x { lo = m } else { hi = m }
    }
    b(lo, 0.0, 1.0)
}

fn span(t: f32, a: f32, d: f32) -> f32 {
    ease((t - a) / d)
}

trait Scene {
    fn step(&mut self, t: f32, dt: f32);
    fn draw(&self, pm: &mut Pixmap, t: f32);
}

struct Kit {
    ctx: Ctx,
    serif: Text,
    wall: Pixmap,
    s: f32,
}

fn serif() -> Text {
    let reg = FontArc::try_from_slice(include_bytes!("../fonts/Newsreader-Display.ttf")).unwrap();
    let med =
        FontArc::try_from_slice(include_bytes!("../fonts/Newsreader-DisplayMedium.ttf")).unwrap();
    Text::new(reg, med.clone(), med)
}

impl Kit {
    fn new(n: usize, s: f32) -> Self {
        let wall = wall(n);
        let mut ctx = Ctx::new(Text::bundled(), Theme { dark: false }, &Strings::EN);
        ctx.vibrancy = Some(Vibrancy::new(&wall));
        Self {
            ctx,
            serif: serif(),
            wall,
            s,
        }
    }

    fn base(&self, pm: &mut Pixmap) {
        pm.data_mut().copy_from_slice(self.wall.data());
    }

    /// Serif lines that rise into place one after another.
    fn caption(
        &self,
        pm: &mut Pixmap,
        lines: &[&str],
        x: f32,
        y: f32,
        size: f32,
        center: bool,
        t: f32,
        at: f32,
        ink: u32,
    ) {
        for (i, l) in lines.iter().enumerate() {
            let a = span(t, at + 0.12 * i as f32, 0.6);
            if a <= 0.04 {
                continue;
            }
            let w = self.serif.measure(l, size, Weight::Regular);
            let x = if center { x - w / 2.0 } else { x };
            let y = y + size * 1.12 * i as f32 + (1.0 - a) * 18.0;
            self.serif.draw(
                pm,
                l,
                x,
                y,
                size,
                Weight::Regular,
                gfx::fade(hex(ink), a),
                None,
            );
        }
    }
}

fn blit(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32) {
    dst.draw_pixmap(
        x,
        y,
        src.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
}

fn surface(dst: &mut Pixmap, r: WinRect, f: impl FnOnce(&mut Pixmap)) {
    let mut pm = Pixmap::new(r.w as u32, r.h as u32).unwrap();
    f(&mut pm);
    blit(dst, &pm, r.x, r.y);
}

fn crop(pm: &Pixmap, r: WinRect) -> Pixmap {
    let mut out = Pixmap::new(r.w as u32, r.h as u32).unwrap();
    blit(&mut out, pm, -r.x, -r.y);
    out
}

fn place_window(dst: &mut Pixmap, ctx: &Ctx, win: &Pixmap, r: Rect, shadow: f32) {
    ctx.shadow(8.0, 26.0)
        .draw(dst, r.x, r.y + 14.0, r.w, r.h, rgba(0, 0, 0, 0.26 * shadow));
    let t = Transform::from_row(
        r.w / win.width() as f32,
        0.0,
        0.0,
        r.h / win.height() as f32,
        r.x,
        r.y,
    );
    let p = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    dst.draw_pixmap(0, 0, win.as_ref(), &p, t, None);
}

/// Pointer path through timed points, eased between them.
fn along(path: &[(f32, f32, f32)], t: f32) -> (f32, f32) {
    let i = path.iter().rposition(|p| p.0 <= t).unwrap_or(0);
    let a = path[i];
    let Some(b) = path.get(i + 1) else {
        return (a.1, a.2);
    };
    let u = span(t, a.0, b.0 - a.0);
    (a.1 + (b.1 - a.1) * u, a.2 + (b.2 - a.2) * u)
}

fn dock_entries() -> Vec<DockEntry> {
    let app = |key: &str, bg, fg, m, running| DockEntry {
        key: key.into(),
        label: key.into(),
        icon: Some(icon(bg, fg, m)),
        picture: None,
        running,
        section: DockSection::Apps,
        fallback: Fallback::App,
        pinned: true,
    };
    let stack = |key: &str, fallback| DockEntry {
        key: key.into(),
        label: key.into(),
        icon: None,
        picture: None,
        running: false,
        section: DockSection::Stacks,
        fallback,
        pinned: true,
    };
    vec![
        app("Finder", SKY, IVORY, Mark::Face, true),
        app("Browser", IVORY, SLATE, Mark::Globe, true),
        app("Mail", CLAY, IVORY, Mark::Mail, false),
        app("Photos", CACTUS, SLATE, Mark::Photo, true),
        app("Music", FIG, IVORY, Mark::Note, false),
        app("Notes", OAT, SLATE, Mark::Lines, true),
        app("Terminal", SLATE, IVORY, Mark::Prompt, false),
        app("Settings", OLIVE, IVORY, Mark::Gear, false),
        stack("Downloads", Fallback::Folder),
        stack("Trash", Fallback::Trash),
    ]
}

fn dock(k: &Kit) -> Dock {
    let mut d = Dock::new(DockConfig {
        magnify: true,
        ..DockConfig::default()
    });
    d.set_screen(W as f32, H as f32, k.s);
    d.set_entries(dock_entries());
    for _ in 0..240 {
        d.update(1.0 / 120.0);
    }
    d.set_backdrop(&crop(&k.wall, d.window_rect()));
    d
}

fn draw_dock(pm: &mut Pixmap, k: &Kit, d: &Dock) {
    surface(pm, d.window_rect(), |p| d.draw(p, &k.ctx));
    if let Some(r) = d.ghost_rect() {
        surface(pm, r, |p| d.draw_ghost(p, &k.ctx));
    }
}

fn bar(k: &Kit, app: &str, menus: &[&str]) -> MenuBar {
    let mut b = MenuBar::new();
    b.set_screen(W as f32, k.s, &k.ctx);
    b.set_status(
        Status {
            app: app.into(),
            menus: menus.iter().map(|m| m.to_string()).collect(),
            own_window_menu: false,
            lang: "EN".into(),
            battery: Some((82, false)),
            wifi: Some(true),
            clock: Strings::EN.clock(1, 21, 11, 9, 41),
            mic: false,
            camera: false,
            focus: false,
        },
        &k.ctx,
    );
    b.update_contrast(&k.ctx);
    b
}

fn draw_bar(pm: &mut Pixmap, k: &Kit, b: &MenuBar) {
    surface(pm, b.window_rect(), |p| b.draw(p, &k.ctx));
}

// ---------------------------------------------------------------- title

struct Title(Kit, Dock);

impl Title {
    fn new() -> Self {
        let k = Kit::new(0, 2.0);
        let mut d = dock(&k);
        d.set_shown(false, false);
        Self(k, d)
    }
}

impl Scene for Title {
    fn step(&mut self, t: f32, dt: f32) {
        if t >= 1.5 {
            self.1.set_shown(true, true);
        }
        self.1.update(dt);
    }
    fn draw(&self, pm: &mut Pixmap, t: f32) {
        self.0.base(pm);
        self.0
            .caption(pm, &["macRust"], 960.0, 430.0, 210.0, true, t, 0.35, SLATE);
        self.0.caption(
            pm,
            &["A macOS Tahoe desktop for Windows"],
            960.0,
            540.0,
            62.0,
            true,
            t,
            0.75,
            SLATE,
        );
        draw_dock(pm, &self.0, &self.1);
    }
}

// ---------------------------------------------------------------- menus

struct Menus {
    k: Kit,
    bar: MenuBar,
    win: Pixmap,
    menu: Option<(PopupMenu, WinRect)>,
    sub: Option<(PopupMenu, WinRect)>,
    stage: u8,
    at: (f32, f32),
}

impl Menus {
    fn new() -> Self {
        let k = Kit::new(1, 2.5);
        let bar = bar(&k, "Notes", &["File", "Edit", "Format", "View"]);
        let win = window(
            &k.ctx.text,
            &k.serif,
            App::Letter,
            "Notes on paper",
            1000,
            860,
            2.0,
        );
        Self {
            k,
            bar,
            win,
            menu: None,
            sub: None,
            stage: 0,
            at: (900.0, 640.0),
        }
    }

    fn behind(&self) -> Pixmap {
        let mut pm = self.k.wall.clone();
        place_window(&mut pm, &self.k.ctx, &self.win, Self::rect(), 1.0);
        pm
    }

    fn rect() -> Rect {
        Rect {
            x: 130.0,
            y: 170.0,
            w: 1000.0,
            h: 860.0,
        }
    }

    fn open(&mut self, item: BarItem, entries: Vec<MenuEntry>) {
        let mut m = PopupMenu::new(entries, 1, self.k.s, &self.k.ctx);
        let (w, h) = m.window_size();
        let (ox, oy) = m.body_offset();
        let x = self.bar.capsule_left(item).unwrap_or(0.0);
        let r = WinRect {
            x: x.round() as i32 - ox,
            y: self.bar.height_px() - oy,
            w,
            h,
        };
        m.set_backdrop(&crop(&self.behind(), r));
        self.bar.set_open(Some(item));
        self.menu = Some((m, r));
        self.sub = None;
    }

    /// Window y of the middle of `row`, counting separators.
    fn row_y(&self, rows: f32, seps: f32) -> f32 {
        let (m, r) = self.menu.as_ref().unwrap();
        (r.y + m.body_offset().1) as f32 + (5.0 + 22.0 * (rows + 0.5) + 10.0 * seps) * self.k.s
    }
}

fn file_menu() -> Vec<MenuEntry> {
    vec![
        MenuEntry::item("New Note", 1).shortcut("Ctrl+N"),
        MenuEntry::item("Open…", 2).shortcut("Ctrl+O"),
        MenuEntry::sep(),
        MenuEntry::item("Save", 3).shortcut("Ctrl+S"),
        MenuEntry::item("Save As…", 4).shortcut("Ctrl+Shift+S"),
        MenuEntry::sep(),
        MenuEntry::item("Print…", 5).shortcut("Ctrl+P"),
        MenuEntry::item("Exit", 6),
    ]
}

fn view_menu() -> Vec<MenuEntry> {
    vec![
        MenuEntry::item("Status Bar", 1).checked(true),
        MenuEntry::item("Word Wrap", 2).checked(true),
        MenuEntry::sep(),
        MenuEntry::item("Zoom", 3).submenu(vec![
            MenuEntry::item("Zoom In", 4).shortcut("Ctrl++"),
            MenuEntry::item("Zoom Out", 5).shortcut("Ctrl+-"),
            MenuEntry::item("Actual Size", 6).shortcut("Ctrl+0"),
        ]),
        MenuEntry::item("Full Screen", 7).shortcut("F11"),
    ]
}

impl Scene for Menus {
    fn step(&mut self, t: f32, dt: f32) {
        let mid = |b: &MenuBar, i| b.item_rect(i).map(|(l, r)| (l + r) / 2.0).unwrap_or(0.0);
        let (file, view) = (
            mid(&self.bar, BarItem::Title(0)),
            mid(&self.bar, BarItem::Title(3)),
        );
        if t >= 1.15 && self.stage == 0 {
            self.open(BarItem::Title(0), file_menu());
            self.stage = 1;
        }
        if t >= 1.95 && self.stage == 1 {
            self.open(BarItem::Title(3), view_menu());
            self.stage = 2;
        }
        if t >= 2.55 && self.stage == 2 {
            let y = self.row_y(2.0, 1.0);
            let (m, r) = self.menu.as_ref().unwrap();
            let children = view_menu()[3].children.clone();
            let mut sub = PopupMenu::new(children, 0, self.k.s, &self.k.ctx);
            let (w, h) = sub.window_size();
            let (ox, oy) = sub.body_offset();
            let lap = SUB_OVERLAP * self.k.s;
            let x = (r.x + m.body_offset().0) as f32 + m.body_size().0 - lap;
            let sr = WinRect {
                x: x as i32 - ox,
                y: (y - 11.0 * self.k.s - lap) as i32 - oy,
                w,
                h,
            };
            let mut behind = self.behind();
            surface(&mut behind, *r, |p| m.draw(p, &self.k.ctx));
            sub.set_backdrop(&crop(&behind, sr));
            self.sub = Some((sub, sr));
            self.stage = 3;
        }
        let (mut zoom, mut into) = ((view + 30.0, 300.0), (view + 200.0, 300.0));
        if self.stage >= 2 {
            zoom = (view + 60.0, self.row_y(2.0, 1.0));
            into = (view + 60.0, zoom.1);
        }
        if let Some((s, r)) = &self.sub {
            into = (
                (r.x + s.body_offset().0) as f32 + 110.0,
                zoom.1 + 22.0 * self.k.s,
            );
        }
        let f = (file, 34.0);
        let p = [
            (0.0, 900.0, 640.0),
            (0.45, 900.0, 640.0),
            (1.12, f.0, f.1),
            (1.35, f.0, f.1),
            (1.62, f.0 + 40.0, 190.0),
            (1.95, view, 34.0),
            (2.05, view, 34.0),
            (2.5, zoom.0, zoom.1),
            (2.85, zoom.0, zoom.1),
            (3.3, into.0, into.1),
        ];
        self.at = along(&p, t);
        if let Some((m, r)) = &mut self.menu {
            let (x, y) = (self.at.0 - r.x as f32, self.at.1 - r.y as f32);
            if self.at.1 > 60.0 && self.sub.is_none() {
                m.mouse_move(x, y);
            }
            m.update(dt);
        }
        if let Some((m, r)) = &mut self.sub {
            m.mouse_move(self.at.0 - r.x as f32, self.at.1 - r.y as f32);
            m.update(dt);
        }
    }
    fn draw(&self, pm: &mut Pixmap, t: f32) {
        self.k.base(pm);
        place_window(pm, &self.k.ctx, &self.win, Self::rect(), 1.0);
        self.k.caption(
            pm,
            &["The front app’s menus,", "in the menu bar"],
            1205.0,
            470.0,
            60.0,
            false,
            t,
            0.55,
            SLATE,
        );
        draw_bar(pm, &self.k, &self.bar);
        for (m, r) in [&self.menu, &self.sub].into_iter().flatten() {
            surface(pm, *r, |p| m.draw(p, &self.k.ctx));
        }
        pointer(pm, self.at.0, self.at.1, 2.2);
    }
}

// ---------------------------------------------------------------- dock

struct DockScene {
    k: Kit,
    d: Dock,
    held: bool,
    at: (f32, f32),
}

impl DockScene {
    fn new() -> Self {
        let k = Kit::new(2, 2.6);
        let d = dock(&k);
        Self {
            k,
            d,
            held: false,
            at: (0.0, 0.0),
        }
    }
}

impl Scene for DockScene {
    fn step(&mut self, t: f32, dt: f32) {
        let r = self.d.window_rect();
        let y = H as f32 - 95.0;
        let mail = 960.0 - 440.0;
        let p = [
            (0.0, 200.0, 700.0),
            (0.4, 200.0, 700.0),
            (0.85, 330.0, y),
            (2.15, 1500.0, y),
            (2.65, mail, y),
            (2.85, mail, y),
            (3.45, mail + 480.0, y - 70.0),
            (3.62, mail + 480.0, y - 70.0),
            (4.4, mail + 560.0, 620.0),
        ];
        self.at = along(&p, t);
        let (x, y) = (self.at.0 - r.x as f32, self.at.1 - r.y as f32);
        if t >= 2.72 && t < 3.6 && !self.held {
            self.d.mouse_down(x, y);
            self.held = true;
        }
        if self.held && t >= 3.6 {
            self.d.mouse_up(x, y);
            self.held = false;
        }
        if y > 0.0 || self.held {
            self.d.mouse_move(x, y)
        } else {
            self.d.mouse_leave()
        }
        self.d.update(dt);
    }
    fn draw(&self, pm: &mut Pixmap, t: f32) {
        self.k.base(pm);
        self.k.caption(
            pm,
            &["A Dock with magnification.", "Drag to rearrange."],
            960.0,
            330.0,
            92.0,
            true,
            t,
            0.5,
            SLATE,
        );
        draw_dock(pm, &self.k, &self.d);
        pointer(pm, self.at.0, self.at.1, 2.4);
    }
}

// ---------------------------------------------------------------- windows

struct Desk {
    k: Kit,
    bar: MenuBar,
    wins: Vec<(Pixmap, Rect, &'static str)>,
}

fn desk(n: usize) -> Desk {
    let k = Kit::new(n, 2.0);
    let bar = bar(&k, "Notes", &["File", "Edit", "Format", "View"]);
    let list = [
        (App::Letter, "Notes on paper", 620.0, 150.0, 780.0, 800.0),
        (App::Chart, "Rainfall", 1060.0, 420.0, 780.0, 560.0),
        (App::Photo, "Evening.jpg", 110.0, 120.0, 860.0, 600.0),
        (App::Code, "main.rs", 160.0, 480.0, 820.0, 540.0),
        (App::Chat, "Messages", 1290.0, 90.0, 520.0, 620.0),
    ];
    let wins = list
        .iter()
        .map(|&(a, title, x, y, w, h)| {
            (
                window(&k.ctx.text, &k.serif, a, title, w as u32, h as u32, 1.6),
                Rect { x, y, w, h },
                title,
            )
        })
        .collect();
    Desk { k, bar, wins }
}

struct Mission {
    d: Desk,
    slots: Vec<Rect>,
    m: Option<Motion>,
    at: (f32, f32),
}

impl Mission {
    fn new() -> Self {
        let d = desk(3);
        let real: Vec<Rect> = d.wins.iter().map(|w| w.1).collect();
        let area = Rect {
            x: 90.0,
            y: 100.0,
            w: W as f32 - 180.0,
            h: 770.0,
        };
        let slots = mission::arrange(&real, area, 46.0);
        Self {
            d,
            slots,
            m: None,
            at: (0.0, 0.0),
        }
    }
}

impl Scene for Mission {
    fn step(&mut self, t: f32, dt: f32) {
        if t >= 1.1 && self.m.is_none() {
            self.m = Some(Motion::new(false));
        }
        // Half speed, so the film shows what the shell does in a blink.
        if let Some(m) = &mut self.m {
            m.step(dt * 0.5);
        }
        let c = |r: Rect| (r.x + r.w * 0.55, r.y + r.h * 0.55);
        let (a, b) = (c(self.slots[2]), c(self.slots[1]));
        self.at = along(
            &[
                (0.0, 1000.0, 980.0),
                (1.7, 1000.0, 980.0),
                (2.15, a.0, a.1),
                (2.5, a.0, a.1),
                (3.0, b.0, b.1),
            ],
            t,
        );
    }
    fn draw(&self, pm: &mut Pixmap, t: f32) {
        let k = &self.d.k;
        k.base(pm);
        for (i, (p, r, _)) in self.d.wins.iter().enumerate().rev() {
            let r = self.m.as_ref().map_or(*r, |m| m.place(*r, self.slots[i]));
            place_window(pm, &k.ctx, p, r, 1.0);
        }
        if self.m.as_ref().is_some_and(|m| !m.animating()) {
            let hit = self.slots.iter().position(|r| {
                self.at.0 >= r.x
                    && self.at.0 < r.x + r.w
                    && self.at.1 >= r.y
                    && self.at.1 < r.y + r.h
            });
            if let Some(i) = hit {
                let (r, p) = mission::hover(&k.ctx, self.slots[i], self.d.wins[i].2, k.s);
                if let Some(p) = p {
                    blit(pm, &p, r.x, r.y);
                }
            }
        }
        draw_bar(pm, k, &self.d.bar);
        k.caption(
            pm,
            &["Mission Control on Ctrl + Up"],
            960.0,
            1010.0,
            76.0,
            true,
            t,
            1.35,
            IVORY,
        );
        pointer(pm, self.at.0, self.at.1, 2.0);
    }
}

struct Tab {
    d: Desk,
    back: Pixmap,
    sw: Option<(Switcher, WinRect)>,
}

impl Tab {
    fn new() -> Self {
        let d = desk(4);
        let mut back = d.k.wall.clone();
        for (p, r, _) in d.wins.iter().rev() {
            place_window(&mut back, &d.k.ctx, p, *r, 1.0);
        }
        draw_bar(&mut back, &d.k, &d.bar);
        Self { d, back, sw: None }
    }
}

impl Scene for Tab {
    fn step(&mut self, t: f32, dt: f32) {
        if t >= 0.75 && self.sw.is_none() {
            let items = dock_entries()
                .into_iter()
                .take(6)
                .map(|e| SwitcherItem {
                    name: e.label,
                    icon: e.icon,
                })
                .collect();
            let mut s = Switcher::new(items, 1, self.d.k.s, W as f32);
            let (w, h) = s.window_size();
            let r = WinRect {
                x: (W as i32 - w) / 2,
                y: (H as i32 - h) / 2 - 60,
                w,
                h,
            };
            s.set_backdrop(&crop(&self.back, r));
            self.sw = Some((s, r));
        }
        if let Some((s, _)) = &mut self.sw {
            for (i, at) in [1.3, 1.72, 2.14, 2.56].iter().enumerate() {
                if t >= *at && s.selected() == i + 1 {
                    s.select(i + 2);
                }
            }
            s.update(dt);
        }
    }
    fn draw(&self, pm: &mut Pixmap, t: f32) {
        pm.data_mut().copy_from_slice(self.back.data());
        if let Some((s, r)) = &self.sw {
            surface(pm, *r, |p| s.draw(p, &self.d.k.ctx));
        }
        // A strip of paper under the words: windows are busy.
        let a = span(t, 0.85, 0.6);
        if a > 0.0 {
            let y = 900.0 + (1.0 - a) * 200.0;
            sheet(
                pm,
                &hill(&[
                    y + 10.0,
                    y - 12.0,
                    y + 6.0,
                    y + 16.0,
                    y - 8.0,
                    y - 4.0,
                    y + 12.0,
                ]),
                hex(IVORY),
            );
        }
        self.d.k.caption(
            pm,
            &["App switcher on Alt + Tab"],
            960.0,
            1010.0,
            76.0,
            true,
            t,
            1.05,
            SLATE,
        );
    }
}

// ---------------------------------------------------------------- finder

struct Finder {
    k: Kit,
    b: Browser,
    stage: u8,
}

const HOME: &str = "C:\\Users\\Ada";

fn ft(days: f64) -> u64 {
    ((1_797_840_000i64 - (days * 86_400.0) as i64) * 10_000_000 + 116_444_736_000_000_000) as u64
}

fn listing(path: &str) -> Vec<Entry> {
    let d = |n: &str| Entry::new(n, true, 0, ft(1.0), 0);
    let f = |n: &str, kb: u64, days: f64| Entry::new(n, false, kb * 1024, ft(days), 0);
    match path.rsplit('\\').next().unwrap_or("") {
        "Pictures" => vec![
            d("Paper"),
            d("Garden"),
            d("Screenshots"),
            f("Contact sheet.pdf", 840, 3.0),
        ],
        "Paper" => vec![
            f("Dunes.jpg", 2210, 2.0),
            f("Evening.jpg", 1890, 2.1),
            f("Hills.jpg", 2044, 2.2),
            f("Lake.jpg", 1730, 2.3),
            f("Morning.jpg", 1985, 2.4),
            f("Orchard.jpg", 2301, 2.5),
        ],
        "Ada" => [
            "Desktop",
            "Documents",
            "Downloads",
            "Music",
            "Pictures",
            "Videos",
        ]
        .iter()
        .map(|n| d(n))
        .collect(),
        "Users" => vec![d("Ada")],
        _ => vec![d("Program Files"), d("Users"), d("Windows")],
    }
}

fn kinds() -> Vec<(String, String)> {
    [("jpg", "JPG File"), ("pdf", "PDF Document")]
        .iter()
        .map(|k| (k.0.to_string(), k.1.to_string()))
        .collect()
}

impl Finder {
    const R: WinRect = WinRect {
        x: 190,
        y: 74,
        w: 1540,
        h: 800,
    };

    fn new() -> Self {
        let k = Kit::new(5, 1.58);
        let fs = &FileStrings::EN;
        let mut b = Browser::new(
            fs,
            Rc::new(Art::new()),
            Self::R.w as f32,
            Self::R.h as f32,
            k.s,
        );
        let p = |n: &str, icon| Place {
            name: n.into(),
            path: format!("{HOME}\\{n}"),
            icon,
            eject: false,
        };
        b.sections = vec![
            Section {
                title: fs.favourites,
                places: vec![
                    p("Desktop", PlaceIcon::Desktop),
                    p("Documents", PlaceIcon::Documents),
                    p("Downloads", PlaceIcon::Downloads),
                    p("Pictures", PlaceIcon::Pictures),
                    p("Music", PlaceIcon::Music),
                    p("Videos", PlaceIcon::Videos),
                ],
            },
            Section {
                title: fs.locations,
                places: vec![Place {
                    name: "Local Disk (C:)".into(),
                    path: "C:\\".into(),
                    icon: PlaceIcon::Drive,
                    eject: false,
                }],
            },
        ];
        b.root_names = vec![("C:\\".into(), "Local Disk (C:)".into())];
        b.now = Civil {
            year: 2026,
            month: 12,
            day: 21,
            hour: 9,
            minute: 41,
        };
        let _ = b.navigate(&format!("{HOME}\\Pictures"));
        b.loaded(listing("Pictures"), kinds(), true, Some(120_600_000_000));
        let _ = b.set_view(View::Columns);
        let mut f = Self { k, b, stage: 0 };
        for _ in 0..200 {
            f.feed();
            f.b.tick(1.0 / 120.0);
        }
        f
    }

    fn feed(&mut self) {
        for path in self.b.column_requests() {
            self.b.column_loaded(&path, listing(&path), kinds(), false);
        }
        for r in self.b.icon_requests() {
            let img = r.path.ends_with(".jpg").then(|| {
                let seed = r.path.bytes().map(u32::from).sum::<u32>();
                let w = r.size.max(128);
                Rc::new(Image::new(picture(w, w * 2 / 3, seed)))
            });
            self.b.icon_loaded(r.key, img);
        }
    }

    fn select(&mut self, name: &str) {
        if let Some(i) = self.b.list.position_of(name) {
            self.b.list.select_only(i);
        }
    }
}

impl Scene for Finder {
    fn step(&mut self, t: f32, dt: f32) {
        let steps = [1.0, 1.6, 2.05, 2.35, 2.65, 3.2];
        while (self.stage as usize) < steps.len() && t >= steps[self.stage as usize] {
            match self.stage {
                0 => self.select("Paper"),
                1 => {
                    let _ = self.b.key(vk::RIGHT, Mods::default());
                    let _ = self.b.navigate(&format!("{HOME}\\Pictures\\Paper"));
                    self.b
                        .loaded(listing("Paper"), kinds(), true, Some(120_600_000_000));
                    self.select("Dunes.jpg");
                }
                2 => self.select("Evening.jpg"),
                3 => self.select("Hills.jpg"),
                4 => self.select("Lake.jpg"),
                _ => {
                    let _ = self.b.key(vk::SPACE, Mods::default());
                }
            }
            self.stage += 1;
        }
        self.feed();
        self.b.tick(dt);
    }
    fn draw(&self, pm: &mut Pixmap, t: f32) {
        self.k.base(pm);
        let r = Self::R;
        self.k.ctx.shadow(18.0, 34.0).draw(
            pm,
            r.x as f32,
            r.y as f32 + 18.0,
            r.w as f32,
            r.h as f32,
            rgba(0, 0, 0, 0.3),
        );
        surface(pm, r, |p| {
            let mut win = Pixmap::new(r.w as u32, r.h as u32).unwrap();
            self.b.draw(&mut win, &self.k.ctx);
            // On Windows 11 the system rounds the window.
            gfx::fill_from(
                p,
                &gfx::squircle(0.0, 0.0, r.w as f32, r.h as f32, 18.0).unwrap(),
                &win,
            );
        });
        self.k.caption(
            pm,
            &["A Finder with columns and Quick Look"],
            960.0,
            1000.0,
            76.0,
            true,
            t,
            0.6,
            SLATE,
        );
    }
}

// ---------------------------------------------------------------- search

struct Search {
    k: Kit,
    s: Spotlight,
    icons: Vec<Rc<Image>>,
    typed: usize,
}

/// Seconds and characters; `\u{8}` clears the field.
const TYPED: [(f32, &str); 3] = [(0.95, "note"), (2.15, "\u{8}"), (2.25, "1280*0.75")];

impl Search {
    fn new() -> Self {
        let k = Kit::new(6, 2.4);
        let mut s = Spotlight::new();
        s.set_screen(W as f32, H as f32, k.s);
        Self {
            k,
            s,
            icons: vec![icon(OAT, SLATE, Mark::Lines), icon(SKY, IVORY, Mark::Chat)],
            typed: 0,
        }
    }

    fn rows(&self) -> Vec<Row> {
        let q = self.s.query();
        let row = |t: &str, sub: &str, icon: Option<Rc<Image>>, glyph| Row {
            title: t.into(),
            subtitle: sub.into(),
            icon,
            glyph,
        };
        if q.is_empty() {
            return vec![];
        }
        if let Some(v) = search::calc(&q) {
            return vec![row(
                &search::format_number(v),
                Strings::EN.calc_hint,
                None,
                Glyph::Calculator,
            )];
        }
        if q.starts_with(|c: char| c.is_ascii_digit()) {
            return vec![];
        }
        vec![
            row(
                "Notes",
                "Application",
                Some(self.icons[0].clone()),
                Glyph::App,
            ),
            row(
                "Notes on paper.docx",
                "C:\\Users\\Ada\\Documents",
                None,
                Glyph::Document,
            ),
            row("Notebook", "C:\\Users\\Ada\\Pictures", None, Glyph::Folder),
            row(&format!("Search the web for “{q}”"), "", None, Glyph::Web),
        ]
    }
}

impl Scene for Search {
    fn step(&mut self, t: f32, dt: f32) {
        if t >= 0.55 && !self.s.shown() {
            self.s.show();
        }
        let mut n = 0;
        for (at, text) in TYPED {
            for (i, c) in text.chars().enumerate() {
                n += 1;
                // A hand does not type like a metronome.
                let gap = 0.095 * i as f32 + 0.018 * ((i * 7 % 5) as f32 - 2.0);
                if self.typed < n && t >= at + gap {
                    if c == '\u{8}' {
                        self.s.key(Key::SelectAll, Mods::default());
                        self.s.key(Key::Backspace, Mods::default());
                    } else {
                        self.s.char_input(c);
                    }
                    self.typed = n;
                    let rows = self.rows();
                    self.s.set_rows(rows);
                }
            }
        }
        self.s.update(dt);
    }
    fn draw(&self, pm: &mut Pixmap, t: f32) {
        self.k.base(pm);
        if self.s.is_visible() {
            surface(pm, self.s.window_rect(), |p| self.s.draw(p, &self.k.ctx));
        }
        self.k.caption(
            pm,
            &["Search for apps and files, or do a sum"],
            960.0,
            1000.0,
            76.0,
            true,
            t,
            0.5,
            SLATE,
        );
    }
}

// ---------------------------------------------------------------- control

struct Control {
    k: Kit,
    bar: MenuBar,
    cc: Option<(ControlCenter, WinRect)>,
    banner: Option<(Banner, WinRect)>,
    knob: f32,
}

impl Control {
    fn new() -> Self {
        let k = Kit::new(7, 2.3);
        let bar = bar(&k, "Finder", &["File", "Edit", "View", "Go"]);
        Self {
            k,
            bar,
            cc: None,
            banner: None,
            knob: 0.35,
        }
    }

    fn state(v: f32) -> ControlState {
        ControlState {
            wifi: Some((true, Some("Studio".into()))),
            bluetooth: Some(true),
            volume: Some(v),
            muted: false,
            // With the Display row the panel is taller than this frame.
            brightness: None,
            playing: Some(NowPlayingView {
                title: "Prelude in A major".into(),
                artist: "Frédéric Chopin".into(),
                playing: true,
                art: Some(Rc::new(Image::new(picture(256, 256, 2)))),
            }),
            dark: false,
            focus: false,
            focus_windows: false,
        }
    }
}

impl Scene for Control {
    fn step(&mut self, t: f32, dt: f32) {
        if t >= 0.75 && self.cc.is_none() {
            let mut cc = ControlCenter::new(Self::state(self.knob), self.k.s);
            let r = cc.window_rect(W as i32, self.bar.height_px());
            cc.set_backdrop(&crop(&self.k.wall, r));
            self.bar.set_open(Some(BarItem::Control));
            self.cc = Some((cc, r));
        }
        if let Some((cc, _)) = &mut self.cc {
            let v = 0.35 + 0.4 * span(t, 1.15, 0.8);
            if v != self.knob {
                self.knob = v;
                cc.set_state(Self::state(v));
            }
            if t >= 2.15 && !cc.closing() {
                cc.close();
                self.bar.set_open(None);
            }
            cc.update(dt);
        }
        if t >= 2.3 && self.banner.is_none() {
            let note = NoteView {
                id: 1,
                app: "Messages".into(),
                title: "Grace".into(),
                body: "The prints came out well. Come and see them tonight?".into(),
                time: "now".into(),
                icon: Some(icon(SKY, IVORY, Mark::Chat)),
                image: None,
            };
            let mut b = Banner::new(note, self.k.s);
            let (w, h) = b.window_size(&self.k.ctx);
            let m = (macrust_ui::panel::MARGIN * self.k.s) as i32;
            let r = WinRect {
                x: W as i32 - w + m - (8.0 * self.k.s) as i32,
                y: self.bar.height_px() + (4.0 * self.k.s) as i32 - m,
                w,
                h,
            };
            b.set_backdrop(&crop(&self.k.wall, r));
            self.banner = Some((b, r));
        }
        if let Some((b, _)) = &mut self.banner {
            b.update(dt);
        }
    }
    fn draw(&self, pm: &mut Pixmap, t: f32) {
        self.k.base(pm);
        draw_bar(pm, &self.k, &self.bar);
        if let Some((cc, r)) = self.cc.as_ref().filter(|c| !c.0.finished()) {
            surface(pm, *r, |p| cc.draw(p, &self.k.ctx));
        }
        if let Some((b, r)) = &self.banner {
            surface(pm, *r, |p| b.draw(p, &self.k.ctx));
        }
        self.k.caption(
            pm,
            &["Control Center", "and notifications"],
            130.0,
            560.0,
            96.0,
            false,
            t,
            0.5,
            IVORY,
        );
    }
}

// ---------------------------------------------------------------- end

struct End(Kit);

impl Scene for End {
    fn step(&mut self, _: f32, _: f32) {}
    fn draw(&self, pm: &mut Pixmap, t: f32) {
        let k = &self.0;
        k.base(pm);
        k.caption(
            pm,
            &["macRust 0.10"],
            190.0,
            400.0,
            170.0,
            false,
            t,
            0.55,
            SLATE,
        );
        k.caption(
            pm,
            &[
                "One 7 MB exe, written in Rust.",
                "Windows 10 and 11. Free and open source.",
            ],
            196.0,
            520.0,
            58.0,
            false,
            t,
            0.95,
            SLATE,
        );
        k.caption(
            pm,
            &["github.com/trifonovsdev/macRust"],
            196.0,
            730.0,
            58.0,
            false,
            t,
            1.4,
            CLAY,
        );
    }
}

fn scene(i: usize) -> Box<dyn Scene> {
    match i {
        0 => Box::new(Title::new()),
        1 => Box::new(Menus::new()),
        2 => Box::new(DockScene::new()),
        3 => Box::new(Mission::new()),
        4 => Box::new(Tab::new()),
        5 => Box::new(Finder::new()),
        6 => Box::new(Search::new()),
        7 => Box::new(Control::new()),
        _ => Box::new(End(Kit::new(8, 2.0))),
    }
}

fn index(t: f32) -> usize {
    STARTS.iter().rposition(|&s| s <= t + 1e-4).unwrap_or(0)
}

/// Two steps per frame, as the shell runs on a 120 Hz screen.
fn advance(s: &mut dyn Scene, start: f32, frame: usize) {
    let t = frame as f32 / FPS - start;
    for k in [0.5, 0.0] {
        s.step(t - k / FPS, 0.5 / FPS);
    }
}

struct Player {
    i: usize,
    now: Box<dyn Scene>,
    /// The last picture of the scene before.
    last: Option<Pixmap>,
}

impl Player {
    fn run(i: usize, to: usize) -> Box<dyn Scene> {
        let mut s = scene(i);
        for f in (STARTS[i] * FPS).ceil() as usize..=to {
            advance(s.as_mut(), STARTS[i], f);
        }
        s
    }

    fn at(frame: usize) -> Self {
        let i = index(frame as f32 / FPS);
        let last = (i > 0).then(|| {
            let end = (STARTS[i] * FPS).ceil() as usize - 1;
            let s = Self::run(i - 1, end);
            let mut pm = Pixmap::new(W, H).unwrap();
            s.draw(&mut pm, end as f32 / FPS - STARTS[i - 1]);
            pm
        });
        Self {
            i,
            now: Self::run(i, frame),
            last,
        }
    }

    fn next(&mut self, frame: usize) {
        if index(frame as f32 / FPS) != self.i {
            *self = Self::at(frame);
        } else {
            advance(self.now.as_mut(), STARTS[self.i], frame);
        }
    }

    fn draw(&self, frame: usize) -> Pixmap {
        let t = frame as f32 / FPS - STARTS[self.i];
        let mut pm = Pixmap::new(W, H).unwrap();
        self.now.draw(&mut pm, t);
        let u = span(t, 0.0, SLIDE);
        let Some(last) = self.last.as_ref().filter(|_| u < 1.0) else {
            return pm;
        };
        // The next sheet slides up over the last one, its edge cut by hand.
        let y = H as f32 * (1.0 - u);
        let mut out = last.clone();
        let edge = |d: f32| {
            hill(&[
                y + 14.0 + d,
                y - 10.0 + d,
                y + 12.0 + d,
                y - 6.0 + d,
                y + 16.0 + d,
                y - 12.0 + d,
                y + 6.0 + d,
            ])
        };
        for (d, a) in [(-26.0, 0.03), (-16.0, 0.04), (-8.0, 0.05), (-3.0, 0.06)] {
            gfx::fill(&mut out, &edge(d), rgba(20, 20, 19, a));
        }
        let mut lifted = Pixmap::new(W, H).unwrap();
        blit(&mut lifted, &self.now_wall_filled(&pm, y), 0, 0);
        gfx::fill_from(&mut out, &edge(0.0), &lifted);
        out
    }

    /// The incoming picture moved down by `y`, its top row stretched over the
    /// uneven edge above it.
    fn now_wall_filled(&self, pm: &Pixmap, y: f32) -> Pixmap {
        let mut o = Pixmap::new(W, H).unwrap();
        let y = y.round() as i32;
        let row = W as usize * 4;
        for r in 0..H as i32 {
            let from = (r - y).clamp(0, H as i32 - 1) as usize * row;
            o.data_mut()[r as usize * row..(r as usize + 1) * row]
                .copy_from_slice(&pm.data()[from..from + row]);
        }
        o
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a[1].as_str() {
        "still" => {
            for (i, s) in a[2].split(',').enumerate() {
                let f = (s.parse::<f32>().unwrap() * FPS) as usize;
                Player::at(f)
                    .draw(f)
                    .save_png(a[3].replace("%", &format!("{i:02}")))
                    .unwrap();
            }
        }
        _ => {
            let (from, to): (usize, usize) = (a[2].parse().unwrap(), a[3].parse().unwrap());
            let to = to.min((END * FPS) as usize);
            let mut p = Player::at(from);
            let mut out = std::io::stdout().lock();
            for f in from..to {
                if f > from {
                    p.next(f);
                }
                out.write_all(p.draw(f).data()).unwrap();
            }
        }
    }
}
