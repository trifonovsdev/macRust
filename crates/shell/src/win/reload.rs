//! Applies a changed settings.txt to the running shell, key by key, without a
//! restart. Keys read at the moment of use (banners, window_opening,
//! animate_opening, file_manager, auto_update) need nothing beyond the reload.

use macrust_ui::dock::DockConfig;
use macrust_ui::theme::Theme;

use super::super::config;
use super::super::system;
use super::super::workarea;
use super::App;

impl App {
    pub(super) fn reload_settings(&mut self) {
        if !config::readable() {
            return;
        }
        let new = config::load_settings();
        let old = std::mem::replace(&mut self.settings, new);
        let now = self.settings.clone();

        let dark = match now.appearance.as_str() {
            "dark" => true,
            "light" => false,
            _ => system::system_dark(),
        };
        if dark != self.ctx.theme.dark {
            self.ctx.theme = Theme { dark };
            self.configure(false);
            self.rebuild_dock();
            self.x.cc_s.dirty = true;
        }

        let resized = (old.icon_size, old.magnified, old.magnify) != (now.icon_size, now.magnified, now.magnify);
        if resized {
            self.dock.cfg = DockConfig { icon: now.icon_size, magnified: now.magnified, magnify: now.magnify };
            self.rebuild_dock();
        }

        if old.hide_taskbar != now.hide_taskbar {
            if now.hide_taskbar {
                system::hide_taskbar();
                system::spawn_watchdog();
            } else {
                system::restore_taskbar();
            }
            self.taskbar_hidden = now.hide_taskbar;
        }

        let reserved = old.reserve_dock && !old.dock_autohide;
        if reserved && !self.dock_reserves() {
            system::appbar_remove(self.dock_s.hwnd);
            workarea::release();
        } else if !reserved && self.dock_reserves() {
            system::appbar_register(self.dock_s.hwnd);
        }
        if old.dock_autohide != now.dock_autohide {
            if now.dock_autohide {
                self.dock_hide_soon();
            } else {
                self.dock.set_shown(true, true);
            }
        }
        if resized || old.hide_taskbar != now.hide_taskbar || reserved != self.dock_reserves() || old.dock_autohide != now.dock_autohide {
            // Also schedules the work area check that refits maximized windows.
            self.place_appbars();
        }

        if (old.minimize_to_app, old.apps_in_dock) != (now.minimize_to_app, now.apps_in_dock) {
            self.rebuild_dock();
        }
        if (old.focus, old.follow_windows_focus) != (now.focus, now.follow_windows_focus) {
            self.focus_changed();
        }
        self.bar.set_desktop_button(now.desktop_button, &self.ctx);
        self.mirror_bars();
        if old.tray_icons != now.tray_icons {
            self.set_tray_host(now.tray_icons);
        }
        if old.volume_hud != now.volume_hud {
            if now.volume_hud {
                self.v.grab(self.bar_s.hwnd);
            } else {
                self.v.release(self.bar_s.hwnd);
            }
        }
        if old.app_switcher != now.app_switcher {
            self.switcher_enable();
        }
        if old.mission_keys != now.mission_keys {
            self.mission_hotkeys(!self.mon.full(self.mon.front));
        }
        if old.hot_corners != now.hot_corners {
            self.corners_sync();
        }
        self.bar_s.dirty = true;
        self.dock_s.dirty = true;
    }
}
