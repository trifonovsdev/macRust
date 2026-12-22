//! Renders the Settings window into PNGs: every page, light and dark, RU and EN.
//!
//! cargo run --release -p macrust-ui --example settings -- out/settings

use macrust_ui::settings::{MIN_H, MIN_W, PAGES, SettingsWindow, Values, WINDOW_H, WINDOW_W};
use macrust_ui::strings::{SettingsStrings, Strings};
use macrust_ui::text::Text;
use macrust_ui::theme::Theme;
use macrust_ui::tiny_skia::Pixmap;
use macrust_ui::{Ctx, Key, Mods};

const VALUES: &str = "appearance = auto\nicon_size = 52\nmagnified_size = 72\nmagnification = true\ndock_autohide = false\nreserve_dock_space = true\nanimate_opening = false\napp_switcher = true\nmission_control_keys = true\nhide_taskbar = true\ntray_icons = true\nvolume_hud = true\nhot_corner_tl = mission\nhot_corner_tr = notifications\nhot_corner_bl = none\nhot_corner_br = desktop\nfile_manager = macrust\nwindow_opening = true\nbanners = true\nfocus = false\nfollow_windows_focus = true\nauto_update = true\n";

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "out/settings".into());
    std::fs::create_dir_all(&out).expect("output folder");
    for (lang, copy, strings) in [("en", &SettingsStrings::EN, &Strings::EN), ("ru", &SettingsStrings::RU, &Strings::RU)] {
        for dark in [false, true] {
            let ctx = Ctx::new(Text::bundled(), Theme { dark }, strings);
            let theme = if dark { "dark" } else { "light" };
            for scale in [1.0f32, 2.0] {
                let save = |name: &str, w: f32, h: f32, f: &dyn Fn(&mut SettingsWindow)| {
                    let mut win = SettingsWindow::new(copy, Values::parse(VALUES), "0.9.1");
                    win.resize(w * scale, h * scale, scale);
                    f(&mut win);
                    let mut pm = Pixmap::new((w * scale) as u32, (h * scale) as u32).expect("pixmap");
                    win.draw(&mut pm, &ctx);
                    pm.save_png(format!("{out}/{name}-{lang}-{theme}-{scale}x.png")).expect("png");
                };
                for page in PAGES {
                    save(&format!("{page:?}").to_lowercase(), WINDOW_W, WINDOW_H, &|w| w.show_page(page));
                }
                save("small", MIN_W, MIN_H, &|w| {
                    w.show_page(PAGES[1]);
                    for _ in 0..4 {
                        w.key(Key::Tab, Mods::default(), &ctx);
                    }
                });
                save("popup", WINDOW_W, WINDOW_H, &|w| {
                    w.show_page(PAGES[3]);
                    w.key(Key::Tab, Mods::default(), &ctx);
                    w.key(Key::Enter, Mods::default(), &ctx);
                });
            }
        }
    }
}
