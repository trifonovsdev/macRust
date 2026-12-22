//! Renders the actual Finder/Dock and reversible Genie geometry, without a
//! Windows desktop, installed applications or captured user files.
//!
//! cargo run --release -p macrust-ui --example own_genie -- out/genie

use std::io::Write;
use std::rc::Rc;
use std::time::Instant;

use macrust_ui::dock::{Dock, DockConfig, DockEntry, Fallback, Section as DockSection};
use macrust_ui::files::art::{Art, PlaceIcon};
use macrust_ui::files::layout::View;
use macrust_ui::files::model::Entry;
use macrust_ui::files::strings::FileStrings;
use macrust_ui::files::{Browser, Place, Section};
use macrust_ui::genie::{self, Bounds, Dst, OWN_DURATION, OwnPath, Snapshot};
use macrust_ui::gfx::{self, Image, rgba};
use macrust_ui::launch::{Anchor, ENTRANCE_S, Path as Lift, Point};
use macrust_ui::strings::Strings;
use macrust_ui::text::{Text, Weight};
use macrust_ui::theme::Theme;
use macrust_ui::tiny_skia::{
    FillRule, GradientStop, LinearGradient, Paint, Pixmap, PixmapPaint, SpreadMode, Transform,
};
use macrust_ui::{Ctx, WinRect, glyphs, wallpaper};

const W: u32 = 960;
const H: u32 = 600;
const WINDOW: WinRect = WinRect {
    x: 151,
    y: 101,
    w: 667,
    h: 377,
};

fn finder(ctx: &Ctx) -> Pixmap {
    let s = &FileStrings::RU;
    let art = Rc::new(Art::new());
    let mut browser = Browser::new(s, art, WINDOW.w as f32, WINDOW.h as f32, 1.0);
    browser.sections = vec![Section {
        title: s.favourites,
        places: [
            ("Рабочий стол", "Desktop", PlaceIcon::Desktop),
            ("Загрузки", "Downloads", PlaceIcon::Downloads),
            ("Документы", "Documents", PlaceIcon::Documents),
            ("Изображения", "Pictures", PlaceIcon::Pictures),
            ("Музыка", "Music", PlaceIcon::Music),
        ]
        .into_iter()
        .map(|(n, p, i)| Place {
            name: n.into(),
            path: format!(r"C:\Demo\{p}"),
            icon: i,
            eject: false,
        })
        .collect(),
    }];
    browser.set_reduce_motion(true);
    browser.active = true;
    let _ = browser.navigate(r"C:\Demo\Downloads");
    let files = [
        ("Заметки", true),
        ("Мудборд", true),
        ("macRust", true),
        ("Бриф.pdf", false),
        ("Прототип.fig", false),
        ("Пейзаж.png", false),
        ("Шрифты.zip", false),
        ("README.txt", false),
        ("Видео.mov", false),
    ];
    browser.loaded(
        files
            .into_iter()
            .enumerate()
            .map(|(i, (n, dir))| Entry::new(n, dir, 10_000 + i as u64 * 12_500, 0, 0))
            .collect(),
        Vec::new(),
        true,
        None,
    );
    let _ = browser.set_view(View::Icons);
    let mut pm = Pixmap::new(WINDOW.w as u32, WINDOW.h as u32).unwrap();
    browser.draw(&mut pm, ctx);
    genie::round_corners(pm.data_mut(), WINDOW.w as usize, WINDOW.h as usize, 8.0);
    pm
}

fn desktop(ctx: &Ctx) -> (Pixmap, Pixmap, WinRect, Anchor) {
    let background = wallpaper::procedural(W, H, false);
    let mut dock = Dock::new(DockConfig::default());
    dock.set_screen(W as f32, H as f32, 1.0);
    let entries = [
        ("files", "Finder", Fallback::Folder),
        ("browser", "Браузер", Fallback::App),
        ("mail", "Почта", Fallback::App),
        ("notes", "Заметки", Fallback::App),
        ("music", "Музыка", Fallback::App),
        ("trash", "Корзина", Fallback::Trash),
    ];
    dock.set_entries(
        entries
            .into_iter()
            .map(|(k, label, fallback)| DockEntry {
                key: k.into(),
                label: label.into(),
                icon: app_icon(k),
                picture: None,
                running: k == "files",
                fallback,
                pinned: true,
                section: if k == "trash" {
                    DockSection::Stacks
                } else {
                    DockSection::Apps
                },
            })
            .collect(),
    );
    for _ in 0..120 {
        dock.update(1.0 / 120.0);
    }
    let r = dock.window_rect();
    let mut behind = Pixmap::new(r.w as u32, r.h as u32).unwrap();
    behind.draw_pixmap(
        -r.x,
        -r.y,
        background.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    dock.set_backdrop(&behind);
    let mut bar = Pixmap::new(r.w as u32, r.h as u32).unwrap();
    dock.draw(&mut bar, ctx);
    let (x, y, w, h) = dock.icon_rect("files").unwrap();
    let anchor = Anchor {
        center: Point {
            x: (x + w * 0.5).round() as i32,
            y: (y + h * 0.5).round() as i32,
        },
        width: w.round() as i32,
        clip: dock.bar_top().round() as i32,
    };
    (background, bar, r, anchor)
}

fn app_icon(key: &str) -> Option<Rc<Image>> {
    let (top, bottom, draw) = match key {
        "browser" => (
            (114, 215, 249),
            (41, 112, 222),
            glyphs::globe as fn(&mut Pixmap, f32, f32, f32),
        ),
        "notes" => (
            (250, 203, 101),
            (235, 139, 47),
            glyphs::document as fn(&mut Pixmap, f32, f32, f32),
        ),
        "files" | "trash" => return None,
        _ => {
            let mut pm = Pixmap::new(256, 256).unwrap();
            let pale = rgba(247, 250, 255, 0.96);
            let shape = gfx::squircle(24.0, 24.0, 208.0, 208.0, 48.0).unwrap();
            if key == "music" {
                gfx::fill(&mut pm, &shape, rgba(219, 70, 124, 1.0));
                glyphs::music_note(&mut pm, 69.0, 69.0, 118.0, pale);
            } else {
                gfx::fill(&mut pm, &shape, rgba(112, 139, 225, 1.0));
                glyphs::paper_plane(&mut pm, 69.0, 69.0, 118.0, pale);
            }
            return Some(Rc::new(Image::with_shadow(pm)));
        }
    };
    let mut pm = Pixmap::new(256, 256).unwrap();
    let shape = gfx::squircle(24.0, 24.0, 208.0, 208.0, 48.0).unwrap();
    let shader = LinearGradient::new(
        macrust_ui::tiny_skia::Point::from_xy(24.0, 24.0),
        macrust_ui::tiny_skia::Point::from_xy(232.0, 232.0),
        vec![
            GradientStop::new(0.0, rgba(top.0, top.1, top.2, 1.0)),
            GradientStop::new(1.0, rgba(bottom.0, bottom.1, bottom.2, 1.0)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap();
    pm.fill_path(
        &shape,
        &Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        },
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    draw(&mut pm, 66.0, 66.0, 124.0);
    Some(Rc::new(Image::with_shadow(pm)))
}

fn at(pm: &mut Pixmap, text: &Text, msg: &str, size: f32, y: f32, bold: bool) {
    text.draw(
        pm,
        msg,
        36.0,
        y,
        size,
        if bold { Weight::Bold } else { Weight::Regular },
        rgba(246, 250, 255, 0.97),
        None,
    );
}

fn blit(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32, opacity: f32) {
    dst.draw_pixmap(
        x,
        y,
        src.as_ref(),
        &PixmapPaint {
            opacity,
            ..PixmapPaint::default()
        },
        Transform::identity(),
        None,
    );
}

fn bench(w: i32, h: i32, large: bool) {
    let win = if large { WinRect { x: 0, y: 24, w, h: h - 24 } } else { WinRect { x: 36, y: 48, w, h } };
    let monitor = WinRect { x: 0, y: 0, w: if large { w } else { 1920 }, h: if large { h } else { 1080 } };
    let a = Anchor {
        center: Point { x: monitor.w / 2, y: monitor.h - 45 },
        width: 58,
        clip: monitor.h - 72,
    };
    let path = if large { OwnPath::maximized(win, monitor, a, 1.0, true) } else { OwnPath::new(win, monitor, a, 1.0, false) };
    let Some(p) = path else {
        println!("{w}×{h}: skipped (checked path/pixel budget for this CPU)");
        return;
    };
    let (w,h) = (win.w,win.h);
    let (sw, sh) = (w as usize, h as usize);
    let pixels: Vec<_> = (0..sw * sh)
        .map(|i| u32::from_le_bytes([(i % 251) as u8, (i / sw % 253) as u8, 147, 255]))
        .collect();
    let t = Instant::now();
    let mut source = Snapshot::from_finder_bgra(&pixels, sw, sh, 8.0);
    source.build_levels_owned();
    let prep = t.elapsed().as_secs_f64() * 1000.0;
    let r = p.surface();
    let mut payload = vec![0; r.w as usize * r.h as usize * 4];
    let mut dst = Dst {
        px: &mut payload,
        w: r.w as usize,
        h: r.h as usize,
        x: r.x,
        y: r.y,
    };
    let mut bounds = Bounds::default();
    let mut times = Vec::with_capacity(21 * 10);
    for i in 0..21 * 11 {
        let t = Instant::now();
        bounds = p.draw_layer(&source, (i % 21) as f32 / 21.0, &mut dst, bounds);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if i >= 21 {
            times.push(ms);
        }
        std::hint::black_box(&mut dst);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "{}×{}: snapshot + mip prep {prep:.2} ms; raster+clear p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms ({} frames)",
        w,
        h,
        times[times.len() / 2],
        times[times.len() * 95 / 100],
        times[times.len() - 1],
        times.len()
    );
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "out/genie".into());
    if out == "--bench" {
        for (w, h) in [(920, 560), (1500, 820)] {
            bench(w, h, false);
        }
        return;
    }
    if out == "--bench-max" {
        for (w, h) in [(1920, 1080), (2560, 1440), (3840, 2160)] { bench(w, h, true); }
        return;
    }
    std::fs::create_dir_all(&out).unwrap();
    let pipe = std::env::args().any(|a| a == "--pipe");
    let stdout = std::io::stdout();
    let mut stdout = stdout.lock();
    let ctx = Ctx::new(Text::bundled(), Theme { dark: false }, &Strings::RU);
    let finder = finder(&ctx);
    let mut snap = Snapshot::new(
        finder.data().to_vec(),
        finder.width() as usize,
        finder.height() as usize,
    );
    snap.build_levels_owned();
    let (desktop, dock, dock_rect, anchor) = desktop(&ctx);
    let p = OwnPath::new(
        WINDOW,
        WinRect {
            x: 0,
            y: 0,
            w: W as i32,
            h: H as i32,
        },
        anchor,
        1.0,
        false,
    )
    .unwrap();
    let prev = Lift::new(WINDOW, Some(anchor.center), 1.0);
    let mut layer = Pixmap::new(W, H).unwrap();
    let duration = OWN_DURATION.as_secs_f32();
    for i in 0..430 {
        let t = i as f32 / 60.0;
        let intro = t < 3.70;
        let t0 = (t - 0.60).max(0.0);
        let after = if intro {
            let dt = if t0 < 0.95 {
                t0
            } else {
                (t0 - 1.44).max(0.0) * 0.5
            };
            (1.0 - dt / duration).clamp(0.0, 1.0)
        } else {
            let dt = t - 3.70;
            if dt < 1.09 {
                ((dt - 0.51) / duration).clamp(0.0, 1.0)
            } else {
                (1.0 - (dt - 1.09).max(0.0) / duration).clamp(0.0, 1.0)
            }
        };
        layer.data_mut().fill(0);
        p.draw(
            &snap,
            after,
            &mut Dst {
                px: layer.data_mut(),
                w: W as usize,
                h: H as usize,
                x: 0,
                y: 0,
            },
        );
        let mut right = desktop.clone();
        blit(&mut right, &layer, 0, 0, 1.0);
        blit(&mut right, &dock, dock_rect.x, dock_rect.y, 1.0);
        let pair = if intro {
            let mut left = desktop.clone();
            let dt = if t0 < 0.95 {
                t0
            } else {
                (t0 - 1.44).max(0.0) * 0.5
            };
            let f = prev.frame(Some(dt.min(ENTRANCE_S)), false);
            blit(
                &mut left,
                &finder,
                f.origin.x,
                f.origin.y,
                f.alpha as f32 / 255.0,
            );
            blit(&mut left, &dock, dock_rect.x, dock_rect.y, 1.0);
            at(
                &mut left,
                &ctx.text,
                "R2  /  Подъём и проявление",
                23.0,
                43.0,
                true,
            );
            at(
                &mut right,
                &ctx.text,
                "R3  /  Обратный Genie",
                23.0,
                43.0,
                true,
            );
            let speed = if t0 < 0.95 {
                "Открытие · 1×"
            } else {
                "Повтор · ½×"
            };
            at(&mut left, &ctx.text, speed, 14.0, 65.0, false);
            at(&mut right, &ctx.text, speed, 14.0, 65.0, false);
            let mut pair = Pixmap::new(2 * W, H).unwrap();
            blit(&mut pair, &left, 0, 0, 1.0);
            blit(&mut pair, &right, W as i32, 0, 1.0);
            pair
        } else {
            at(
                &mut right,
                &ctx.text,
                "R3  /  Сворачивание и восстановление",
                23.0,
                43.0,
                true,
            );
            at(
                &mut right,
                &ctx.text,
                "Одна траектория в обе стороны · 1×",
                14.0,
                65.0,
                false,
            );
            let mut pair = Pixmap::new(2 * W, H).unwrap();
            pair.fill(rgba(16, 26, 38, 1.0));
            blit(&mut pair, &right, (W / 2) as i32, 0, 1.0);
            pair
        };
        if !pipe || matches!(i, 47 | 262) {
            pair.save_png(format!("{out}/frame-{i:04}.png")).unwrap();
        }
        if pipe {
            stdout.write_all(pair.data()).unwrap();
        }
    }
}
