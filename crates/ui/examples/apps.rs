//! Renders the Apps window over a desktop.
//!
//! cargo run --release -p macrust-ui --example apps -- out/

use std::rc::Rc;
use std::time::Instant;

use macrust_ui::apps::{AppItem, Apps, View};
use macrust_ui::gfx::{self, Image, rgba};
use macrust_ui::strings::Strings;
use macrust_ui::text::Text;
use macrust_ui::theme::Theme;
use macrust_ui::tiny_skia::{Pixmap, PixmapPaint, Transform};
use macrust_ui::{Ctx, Key, Mods, glyphs, wallpaper};

/// Stand-in app icons: coloured tiles with a simple mark.
fn icon(i: usize) -> Rc<Image> {
    let mut pm = Pixmap::new(256, 256).unwrap();
    let hue = |k: usize| (60 + (i * k) % 190) as u8;
    pm.fill(rgba(hue(47), hue(91), hue(139), 1.0));
    if let Some(c) = gfx::circle(128.0, 128.0, 40.0 + (i % 4) as f32 * 14.0) {
        gfx::stroke(&mut pm, &c, rgba(255, 255, 255, 0.95), 18.0);
    }
    let m = gfx::mac_icon(&pm).unwrap();
    Rc::new(Image::with_shadow(m.pixmap))
}

fn main() {
    let out = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| "out".into()));
    std::fs::create_dir_all(&out).unwrap();
    for (lang, strings, ru) in [("ru", &Strings::RU, true), ("en", &Strings::EN, false)] {
        let names: &[&str] = if ru {
            &["Блокнот", "Калькулятор", "Paint", "Google Chrome", "Фотографии", "Параметры", "Диспетчер задач", "Visual Studio Code",
              "Проводник", "Ножницы", "Камера", "Часы", "Telegram Desktop", "Steam", "Microsoft Store", "Очень длинное название программы",
              "Терминал", "Карты", "Почта", "Календарь", "OBS Studio", "7-Zip", "Ёлка", "Spotify", "Discord", "Firefox", "Яндекс", "Zoom",
              "Word", "Excel", "PowerPoint", "Outlook", "Edge", "WordPad"]
        } else {
            &["Notepad", "Calculator", "Paint", "Google Chrome", "Photos", "Settings", "Task Manager", "Visual Studio Code", "Explorer",
              "Snipping Tool", "Camera", "Clock", "Telegram Desktop", "Steam", "Microsoft Store", "A very long application name indeed",
              "Terminal", "Maps", "Mail", "Calendar", "OBS Studio", "7-Zip", "Spotify", "Discord", "Firefox", "Zoom", "Word", "Excel",
              "PowerPoint", "Outlook", "Edge", "WordPad"]
        };
        for (scale, dark) in [(1.0f32, false), (1.0, true), (2.0, false), (2.0, true)] {
            let (sw, sh) = (1440.0 * scale, 900.0 * scale);
            let ctx = Ctx::new(Text::bundled(), Theme { dark }, strings);
            let desk = wallpaper::procedural(sw as u32, sh as u32, dark);
            let mut a = Apps::new();
            a.set_screen(sw, sh, scale);
            a.set_catalogue(names.iter().map(|n| AppItem { name: n.to_string(), target: n.to_string() }), ru);
            a.note_used("Paint");
            a.note_used("Google Chrome");
            a.note_used("Steam");
            a.show();
            a.update(1.0);
            let r = a.window_rect();
            let mut behind = Pixmap::new(r.w as u32, r.h as u32).unwrap();
            behind.draw_pixmap(-r.x, -r.y, desk.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            a.set_backdrop(&behind);
            let icons: Vec<Rc<Image>> = (0..names.len()).map(icon).collect();
            let shot = |a: &Apps, name: &str| {
                let mut pm = Pixmap::new(r.w as u32, r.h as u32).unwrap();
                let t = Instant::now();
                a.draw(&mut pm, &ctx, &|i| icons.get(i).cloned());
                let first = t.elapsed();
                let t = Instant::now();
                a.draw(&mut pm, &ctx, &|i| icons.get(i).cloned());
                println!("{lang} {name} {scale}x: first {first:?}, again {:?}", t.elapsed());
                let mut full = behind.clone();
                full.draw_pixmap(0, 0, pm.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                let theme = if dark { "dark" } else { "light" };
                full.save_png(out.join(format!("apps-{lang}-{theme}-{scale}x-{name}.png"))).unwrap();
            };
            shot(&a, "grid");
            a.key(Key::Down, Mods::default());
            a.key(Key::Down, Mods::default());
            a.wheel(-200.0);
            for _ in 0..200 {
                a.update(1.0 / 120.0);
            }
            shot(&a, "scrolled");
            a.set_view(View::List);
            shot(&a, "list");
            a.set_view(View::Grid);
            a.char_input(if ru { 'к' } else { 'c' });
            a.char_input('а');
            if !ru {
                a.key(Key::Backspace, Mods::default());
                a.char_input('a');
            }
            shot(&a, "filter");
            a.char_input('щ');
            shot(&a, "empty");
        }
    }
    let mut tile = Pixmap::new(512, 160).unwrap();
    tile.fill(rgba(140, 170, 200, 1.0));
    glyphs::apps_tile(&mut tile, 16.0, 16.0, 128.0);
    glyphs::apps_tile(&mut tile, 180.0, 50.0, 60.0);
    glyphs::apps_mono(&mut tile, 280.0, 50.0, 44.0, rgba(0, 0, 0, 0.8));
    tile.save_png(out.join("apps-tile.png")).unwrap();
}
