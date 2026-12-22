//! The Dock's interactions over a desktop: dragging icons, the auto-hide slide,
//! files over an item and the Downloads stack, as PNGs in both appearances at 1x and 2x.
//!
//! cargo run -p macrust-ui --example dock -- out/

use std::rc::Rc;

use macrust_ui::dock::{Dock, DockConfig, DockEntry, Fallback, Section};
use macrust_ui::gfx::{self, Image, rgba};
use macrust_ui::stack::{Stack, StackItem};
use macrust_ui::strings::Strings;
use macrust_ui::text::Text;
use macrust_ui::theme::Theme;
use macrust_ui::tiny_skia::{Pixmap, PixmapPaint, Transform};
use macrust_ui::wallpaper::{self, Vibrancy};
use macrust_ui::Ctx;

const W: f32 = 900.0;
const H: f32 = 520.0;

fn icon(hue: usize) -> Rc<Image> {
    const COLORS: [(u8, u8, u8); 6] =
        [(60, 150, 250), (30, 180, 140), (240, 80, 110), (245, 180, 40), (90, 90, 100), (150, 100, 230)];
    let (r, g, b) = COLORS[hue % COLORS.len()];
    let mut pm = Pixmap::new(256, 256).unwrap();
    let path = gfx::squircle(26.0, 26.0, 204.0, 204.0, 46.0).unwrap();
    gfx::fill(&mut pm, &path, rgba(r, g, b, 1.0));
    if let Some(c) = gfx::circle(128.0, 128.0, 40.0 + 6.0 * (hue % 3) as f32) {
        gfx::stroke(&mut pm, &c, rgba(255, 255, 255, 0.95), 16.0);
    }
    Rc::new(Image::with_shadow(pm))
}

/// A wide picture, as a photo's thumbnail arrives.
fn thumbnail() -> Rc<Image> {
    let mut pm = Pixmap::new(256, 170).unwrap();
    pm.fill(rgba(90, 150, 190, 1.0));
    if let Some(c) = gfx::circle(180.0, 60.0, 30.0) {
        gfx::fill(&mut pm, &c, rgba(250, 225, 140, 1.0));
    }
    gfx::fill_rect(&mut pm, 0.0, 120.0, 256.0, 50.0, rgba(60, 100, 70, 1.0));
    Rc::new(Image::new(pm))
}

fn entries() -> Vec<DockEntry> {
    let names = ["Проводник", "Браузер", "Почта", "Музыка", "Заметки", "Терминал"];
    let mut out: Vec<DockEntry> = names
        .iter()
        .enumerate()
        .map(|(i, n)| DockEntry {
            key: format!("app{i}"),
            label: (*n).into(),
            icon: Some(icon(i)),
            picture: None,
            running: i == 1 || i >= 4,
            section: Section::Apps,
            fallback: Fallback::App,
            pinned: i < 4,
        })
        .collect();
    for (key, label, fallback) in [("dl", "Загрузки", Fallback::Folder), ("trash", "Корзина", Fallback::Trash)] {
        out.push(DockEntry {
            key: key.into(),
            label: label.into(),
            icon: None,
            picture: None,
            running: false,
            section: Section::Stacks,
            fallback,
            pinned: true,
        });
    }
    out
}

/// Two minimized windows (a wide and a tall one) and one with no picture.
fn minimized() -> Vec<DockEntry> {
    let tall = |w: u32, h: u32| {
        let mut pm = Pixmap::new(w, h).unwrap();
        pm.fill(rgba(250, 250, 250, 1.0));
        gfx::fill_rect(&mut pm, 0.0, 0.0, w as f32, 14.0, rgba(210, 210, 214, 1.0));
        for i in 0..6 {
            gfx::fill_rect(&mut pm, 12.0, 28.0 + 14.0 * i as f32, w as f32 - 30.0, 6.0, rgba(150, 150, 155, 1.0));
        }
        Rc::new(Image::new(pm))
    };
    let mut out = entries();
    let at = out.len() - 1;
    let windows = [("Фото с отпуска — Браузер", Some(tall(192, 108))), ("Заметки", Some(tall(96, 160))), ("Терминал", None)];
    out.splice(
        at..at,
        windows.into_iter().enumerate().map(|(i, (label, picture))| DockEntry {
            key: format!("win{i}"),
            label: label.into(),
            icon: Some(icon(i + 1)),
            picture,
            running: false,
            section: Section::Stacks,
            fallback: Fallback::Window,
            pinned: false,
        }),
    );
    out
}

struct Scene {
    ctx: Ctx,
    wall: Pixmap,
    scale: f32,
}

impl Scene {
    fn new(dark: bool, scale: f32) -> Self {
        let (w, h) = ((W * scale) as u32, (H * scale) as u32);
        let wall = wallpaper::procedural(w, h, dark);
        let mut ctx = Ctx::new(Text::bundled(), Theme { dark }, &Strings::RU);
        ctx.vibrancy = Some(Vibrancy::new(&wall));
        Self { ctx, wall, scale }
    }

    fn dock(&self) -> Dock {
        let mut d = Dock::new(DockConfig { magnify: true, ..DockConfig::default() });
        d.set_screen(W * self.scale, H * self.scale, self.scale);
        d.set_entries(entries());
        d
    }

    /// Window point at the middle of `key`'s icon.
    fn mid(&self, d: &Dock, key: &str) -> (f32, f32) {
        let wr = d.window_rect();
        let (x, y, w, h) = d.icon_rect(key).unwrap();
        (x + w / 2.0 - wr.x as f32, y + h / 2.0 - wr.y as f32)
    }

    fn shot(&self, d: &Dock) -> Pixmap {
        let mut screen = self.wall.clone();
        let paint = PixmapPaint::default();
        let wr = d.window_rect();
        let mut pm = Pixmap::new(wr.w as u32, wr.h as u32).unwrap();
        d.draw(&mut pm, &self.ctx);
        screen.draw_pixmap(wr.x, wr.y, pm.as_ref(), &paint, Transform::identity(), None);
        if let Some(r) = d.ghost_rect() {
            let mut pm = Pixmap::new(r.w as u32, r.h as u32).unwrap();
            d.draw_ghost(&mut pm, &self.ctx);
            screen.draw_pixmap(r.x, r.y, pm.as_ref(), &paint, Transform::identity(), None);
        }
        screen
    }
}

fn run(d: &mut Dock, seconds: f32) {
    for _ in 0..(seconds * 120.0).round() as usize {
        d.update(1.0 / 120.0);
    }
}

/// The minimized windows once more with English labels.
fn english(out: &str) {
    let mut sc = Scene::new(false, 1.0);
    sc.ctx.strings = &Strings::EN;
    let mut list = minimized();
    for e in &mut list {
        e.label = match e.key.as_str() {
            "win0" => "Vacation photos — Browser".into(),
            "win1" => "Notes".into(),
            "win2" => "Terminal".into(),
            "dl" => Strings::EN.downloads.into(),
            "trash" => Strings::EN.trash.into(),
            _ => e.label.clone(),
        };
    }
    let mut d = sc.dock();
    d.set_entries(list);
    run(&mut d, 0.6);
    let (x, y) = sc.mid(&d, "win0");
    d.mouse_move(x, y);
    run(&mut d, 0.4);
    sc.shot(&d).save_png(format!("{out}/dock-windows-en.png")).unwrap();
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "out".into());
    std::fs::create_dir_all(&out).unwrap();
    english(&out);
    for (dark, scale) in [(true, 1.0), (false, 1.0), (true, 2.0), (false, 2.0)] {
        let sc = Scene::new(dark, scale);
        let tag = format!("{}-{}x", if dark { "dark" } else { "light" }, scale as u32);
        let save = |name: &str, d: &Dock| sc.shot(d).save_png(format!("{out}/dock-{name}-{tag}.png")).unwrap();
        let pick = |key: &str| {
            let mut d = sc.dock();
            let (x, y) = sc.mid(&d, key);
            d.mouse_down(x, y);
            d.mouse_move(x + 8.0 * scale, y);
            d
        };

        // Carried among the others.
        let mut d = pick("app0");
        let (x, y) = sc.mid(&sc.dock(), "app2");
        d.mouse_move(x, y - 30.0 * scale);
        run(&mut d, 0.6);
        save("drag", &d);
        d.mouse_up(x, y - 30.0 * scale);
        run(&mut d, 0.12);
        save("drop", &d);

        // Far enough above to be removed.
        let mut d = pick("app2");
        let (x, y) = sc.mid(&sc.dock(), "app2");
        d.mouse_move(x + 40.0 * scale, y - 170.0 * scale);
        run(&mut d, 0.6);
        save("remove", &d);

        let mut d = sc.dock();
        d.set_entries(minimized());
        run(&mut d, 0.6);
        save("windows", &d);
        let (x, y) = sc.mid(&d, "win0");
        d.mouse_move(x, y);
        run(&mut d, 0.4);
        save("windows-hover", &d);

        let mut d = sc.dock();
        d.set_shown(false, true);
        run(&mut d, 0.1);
        save("hiding", &d);

        let mut d = sc.dock();
        d.set_drop_target(Some("trash"));
        run(&mut d, 0.3);
        save("files-over", &d);

        for (name, count) in [("stack", 12), ("stack-few", 2)] {
            let names = [
                "Отчёт за квартал финальная версия 2026.pdf",
                "IMG_20261221_184233.jpg",
                "setup.exe",
                "Фото с отпуска",
                "macRust-0.8.3-windows-x86_64.zip",
                "заметки.txt",
            ];
            let items = (0..count)
                .map(|i| StackItem {
                    name: names[i % names.len()].into(),
                    path: format!("{i}"),
                    dir: i % names.len() == 3,
                    icon: (i % 6 == 1).then(thumbnail),
                })
                .collect();
            let mut d = sc.dock();
            d.set_menu_open(true);
            let mut stack = Stack::new(items, scale);
            let (x, y, w, _) = d.icon_rect("dl").unwrap();
            let r = stack.place(x + w / 2.0, y - 8.0 * scale, W * scale);
            let mut screen = sc.shot(&d);
            let behind = macrust_ui::tiny_skia::IntRect::from_xywh(r.x, r.y, r.w as u32, r.h as u32).unwrap();
            // Only the part on screen can be sampled.
            if let Some(b) = screen.clone_rect(behind) {
                stack.set_backdrop(&b);
            }
            let (cx, cy) = (stack.body_rect().x as f32 + 60.0 * scale, stack.body_rect().y as f32 + 60.0 * scale);
            stack.mouse_move(cx, cy);
            let mut pm = Pixmap::new(r.w as u32, r.h as u32).unwrap();
            stack.draw(&mut pm, &sc.ctx);
            screen.draw_pixmap(r.x, r.y, pm.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            screen.save_png(format!("{out}/dock-{name}-{tag}.png")).unwrap();
        }
    }
}
