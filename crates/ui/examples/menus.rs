//! Renders context menus over a plain backdrop: `cargo run -p macrust-ui --example menus -- <outdir>`.

use macrust_ui::Ctx;
use macrust_ui::menu::{MenuEntry, PopupMenu};
use macrust_ui::strings::Strings;
use macrust_ui::symbols::Symbol;
use macrust_ui::text::Text;
use macrust_ui::theme::Theme;
use macrust_ui::tiny_skia::{Color, GradientStop, LinearGradient, Paint, Pixmap, PixmapPaint, Point, Rect, SpreadMode, Transform};

fn file_menu() -> Vec<MenuEntry> {
    let i = MenuEntry::item;
    vec![
        i("Открыть", 1).icon(Symbol::Open),
        i("Открыть в программе", 2).lazy(),
        MenuEntry::sep(),
        i("Переместить в Корзину", 3).icon(Symbol::Trash),
        MenuEntry::sep(),
        i("Свойства", 4).icon(Symbol::Info),
        i("Переименовать", 5).icon(Symbol::Pencil),
        i("Сжать «Отчёт за год.docx»", 6).icon(Symbol::Archive),
        i("Дублировать", 7).icon(Symbol::Duplicate).shortcut("Ctrl+D"),
        i("Создать псевдоним", 8).icon(Symbol::Alias),
        i("Быстрый просмотр", 9).icon(Symbol::Eye).shortcut("Пробел"),
        MenuEntry::sep(),
        i("Скопировать", 10).icon(Symbol::Copy).shortcut("Ctrl+C"),
        i("Скопировать путь", 11).icon(Symbol::Link).enabled(false),
        i("Поделиться…", 12).icon(Symbol::Share),
        MenuEntry::sep(),
        i("Быстрые действия", 13).lazy(),
        i("Все действия Windows", 14).lazy(),
    ]
}

fn view_menu() -> Vec<MenuEntry> {
    let i = MenuEntry::item;
    vec![
        i("New Folder", 1).icon(Symbol::FolderPlus),
        MenuEntry::sep(),
        i("as Icons", 2).icon(Symbol::Grid).checked(true).shortcut("Ctrl+1"),
        i("as List", 3).icon(Symbol::List).shortcut("Ctrl+2"),
        i("as Columns", 4).icon(Symbol::Columns).shortcut("Ctrl+3"),
        MenuEntry::sep(),
        i("Sort By", 5).lazy(),
        MenuEntry::sep(),
        MenuEntry::header("Halves"),
        i("Left", 6).icon(Symbol::TileLeft).shortcut("Win+←"),
        i("Right", 7).icon(Symbol::TileRight),
        i("Top", 8).icon(Symbol::TileTop),
        i("Bottom", 9).icon(Symbol::TileBottom),
        MenuEntry::sep(),
        MenuEntry::header("Quarters"),
        i("Top Left", 10).icon(Symbol::TileTopLeft),
        i("Top Right", 11).icon(Symbol::TileTopRight),
        i("Bottom Left", 12).icon(Symbol::TileBottomLeft),
        i("Bottom Right", 13).icon(Symbol::TileBottomRight),
    ]
}

fn rest() -> Vec<MenuEntry> {
    use Symbol::*;
    [
        Bag, Bubble, Clock, Computer, Cut, Download, Eject, EyeSlash, Folder, Gear, Lock, Minimize, More, Paste, PathBar, Person, Photo,
        Power, Restart, RotateLeft, RotateRight, SidebarRight, Sleep, Sort, Terminal, Undo, Window, WindowPlus, X, XCircle,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, s)| MenuEntry::item(format!("{s:?}"), i as u32).icon(s))
    .collect()
}

fn main() {
    let out = std::env::args().nth(1).expect("output folder");
    for (dark, scale) in [(false, 1.0), (true, 1.0), (false, 2.0), (true, 2.0)] {
        let ctx = Ctx::new(Text::bundled(), Theme { dark }, &Strings::RU);
        let mut menus: Vec<PopupMenu> = [file_menu(), view_menu(), rest()].into_iter().map(|e| PopupMenu::new(e, 0, scale, &ctx)).collect();
        let w: i32 = menus.iter().map(|m| m.window_size().0).sum();
        let h = menus.iter().map(|m| m.window_size().1).max().unwrap_or(1);
        let mut screen = Pixmap::new(w as u32, h as u32).unwrap();
        let mut paint = Paint::default();
        let stops = if dark { [Color::from_rgba8(40, 30, 90, 255), Color::from_rgba8(20, 120, 110, 255)] } else { [Color::from_rgba8(188, 189, 196, 255), Color::from_rgba8(120, 170, 220, 255)] };
        paint.shader = LinearGradient::new(
            Point::from_xy(0.0, 0.0),
            Point::from_xy(w as f32, h as f32),
            vec![GradientStop::new(0.0, stops[0]), GradientStop::new(1.0, stops[1])],
            SpreadMode::Pad,
            Transform::identity(),
        )
        .unwrap();
        screen.fill_rect(Rect::from_xywh(0.0, 0.0, w as f32, h as f32).unwrap(), &paint, Transform::identity(), None);
        let mut x = 0;
        for m in &mut menus {
            let (mw, mh) = m.window_size();
            let mut behind = Pixmap::new(mw as u32, mh as u32).unwrap();
            behind.draw_pixmap(-x, 0, screen.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            m.set_backdrop(&behind);
            let (ox, oy) = m.body_offset();
            m.mouse_move(ox as f32 + 60.0 * scale, oy as f32 + 124.0 * scale);
            let mut pm = Pixmap::new(mw as u32, mh as u32).unwrap();
            m.draw(&mut pm, &ctx);
            screen.draw_pixmap(x, 0, pm.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            x += mw;
        }
        let name = format!("{out}/menus-{}-{scale}x.png", if dark { "dark" } else { "light" });
        screen.save_png(&name).unwrap();
        println!("{name}");
    }
}
