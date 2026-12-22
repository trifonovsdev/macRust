//! User settings and the pinned dock items, as plain text files in %APPDATA%\macRust.

use std::path::PathBuf;

use super::util::data_dir;
use crate::hotcorners_logic::Action;

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A program file path.
    Exe(String),
    /// An AppUserModelID, launched through shell:AppsFolder.
    Aumid(String),
}

impl Source {
    /// The name the shell can parse for icons and launching.
    pub fn parse_name(&self) -> String {
        match self {
            Source::Exe(p) => p.clone(),
            Source::Aumid(id) => format!("shell:AppsFolder\\{id}"),
        }
    }

    pub fn key(&self) -> String {
        match self {
            Source::Exe(p) => p.to_lowercase(),
            Source::Aumid(id) => format!("aumid:{}", id.to_lowercase()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Pin {
    pub name: String,
    pub source: Source,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub icon_size: f32,
    pub magnified: f32,
    pub magnify: bool,
    pub hide_taskbar: bool,
    pub reserve_dock: bool,
    /// The Dock stays off screen until the pointer rests at the bottom edge.
    pub dock_autohide: bool,
    /// Minimized windows go into their app's icon instead of getting a tile.
    pub minimize_to_app: bool,
    /// The Apps item next to Finder in the Dock.
    pub apps_in_dock: bool,
    /// "auto", "light" or "dark".
    pub appearance: String,
    /// Host the notification area so tray icons appear in the menu bar.
    pub tray_icons: bool,
    /// Announce new Windows notifications with banners at the top right.
    pub banners: bool,
    /// Do Not Disturb: banners stay hidden.
    pub focus: bool,
    /// Windows' own Do Not Disturb turns ours on.
    pub follow_windows_focus: bool,
    /// Install a downloaded update at the next start of the shell.
    pub auto_update: bool,
    /// Optional brief launch confirmation in the Dock.
    pub launch_bounce: bool,
    pub window_opening: bool,
    /// Legacy setting token, retained so an older build can still read it.
    pub minimize_effect: String,
    /// Folders open in macRust's own file manager; false hands them to
    /// Windows Explorer.
    pub file_manager: bool,
    /// The volume keys show macRust's indicator instead of the Windows one.
    pub volume_hud: bool,
    /// Alt+Tab opens the macOS-style app switcher instead of Windows'.
    pub app_switcher: bool,
    /// Ctrl+Up and Ctrl+Down open Mission Control and App Exposé.
    pub mission_keys: bool,
    /// The Show Desktop strip at the right end of the menu bar.
    pub desktop_button: bool,
    /// Top left, top right, bottom left, bottom right.
    pub hot_corners: [Action; 4],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            icon_size: 52.0,
            magnified: 72.0,
            // Off by default in macOS; the owner wants it on.
            magnify: true,
            hide_taskbar: true,
            reserve_dock: true,
            dock_autohide: false,
            minimize_to_app: false,
            apps_in_dock: true,
            appearance: "auto".into(),
            tray_icons: true,
            banners: true,
            focus: false,
            follow_windows_focus: false,
            auto_update: true,
            launch_bounce: false,
            window_opening: true,
            minimize_effect: "genie".into(),
            file_manager: true,
            volume_hud: true,
            app_switcher: true,
            mission_keys: true,
            desktop_button: true,
            hot_corners: [Action::None; 4],
        }
    }
}

/// Reads a text file in any of the encodings Notepad saves; `None` only if it
/// does not exist. Other read errors keep the file untouched.
fn read_text(path: &std::path::Path) -> Option<Result<String, ()>> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let text = if bytes.starts_with(&[0xFF, 0xFE]) {
                let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                String::from_utf16_lossy(&units)
            } else {
                let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(&bytes);
                String::from_utf8_lossy(b).into_owned()
            };
            Some(Ok(text))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(Err(())),
    }
}

fn settings_path() -> PathBuf {
    data_dir().join("settings.txt")
}

fn dock_path() -> PathBuf {
    data_dir().join("dock.txt")
}

/// False while the file exists but cannot be read: `load_settings` then
/// returns the defaults, which a running shell must not apply.
pub fn readable() -> bool {
    !matches!(read_text(&settings_path()), Some(Err(())))
}

pub fn load_settings() -> Settings {
    let mut s = Settings::default();
    let mut version = 1;
    let text = match read_text(&settings_path()) {
        Some(Ok(t)) => t,
        Some(Err(())) => return s,
        None => {
            save_settings(&s);
            return s;
        }
    };
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        let b = matches!(v, "1" | "true" | "yes" | "on");
        match k {
            "icon_size" => s.icon_size = v.parse().unwrap_or(s.icon_size).clamp(24.0, 128.0),
            "magnified_size" => s.magnified = v.parse().unwrap_or(s.magnified).clamp(24.0, 160.0),
            "magnification" => s.magnify = b,
            "version" => version = v.parse().unwrap_or(1),
            "hide_taskbar" => s.hide_taskbar = b,
            "reserve_dock_space" => s.reserve_dock = b,
            "dock_autohide" => s.dock_autohide = b,
            "minimize_to_app" => s.minimize_to_app = b,
            "apps_in_dock" => s.apps_in_dock = b,
            "appearance" => s.appearance = v.to_string(),
            "tray_icons" => s.tray_icons = b,
            "banners" => s.banners = b,
            "focus" => s.focus = b,
            "follow_windows_focus" => s.follow_windows_focus = b,
            "auto_update" => s.auto_update = b,
            "animate_opening" => s.launch_bounce = b,
            "window_opening" => s.window_opening = b,
            "minimize_effect" if matches!(v, "scale" | "genie") => s.minimize_effect = v.to_string(),
            "volume_hud" => s.volume_hud = b,
            "file_manager" => s.file_manager = v != "explorer",
            "app_switcher" => s.app_switcher = b,
            "mission_control_keys" => s.mission_keys = b,
            "show_desktop_button" => s.desktop_button = b,
            "hot_corner_tl" | "hot_corner_tr" | "hot_corner_bl" | "hot_corner_br" => {
                let i = ["tl", "tr", "bl", "br"].iter().position(|c| k.ends_with(c)).unwrap_or(0);
                s.hot_corners[i] = Action::parse(v).unwrap_or(s.hot_corners[i]);
            }
            _ => {}
        }
    }
    // Versions 2-3 turned magnification off; version 4 turns it back on for
    // everyone (owner, 2026-11-21).
    if version < 4 {
        s.magnify = true;
    }
    // Version 5: the owner found 92 pt too big; the old default moves to 72.
    if version < 5 && s.magnified == 92.0 {
        s.magnified = 72.0;
    }
    // Version 9: the Genie, now drawn by the graphics card, is the default as
    // in macOS. Versions 6-8 wrote "scale" without offering a choice.
    if version < 9 {
        s.minimize_effect = "genie".into();
    }
    // Version 3 added `auto_update`, version 4 `animate_opening`, version 7
    // `file_manager`, version 8 the volume indicator, the app switcher, Mission
    // Control keys and hot corners; older files get them with their defaults.
    if version < SETTINGS_VERSION {
        save_settings(&s);
    }
    s
}

const SETTINGS_VERSION: u32 = 9;

pub fn save_settings(s: &Settings) {
    let _lock = lock();
    let _ = write_atomic(&settings_path(), &render(s));
}

/// The whole file for `s`, every key in its canonical form.
pub fn render(s: &Settings) -> String {
    let mut text = format!("# macRust settings. Restart macRust after editing.\nversion = {SETTINGS_VERSION}\n");
    let mut put = |note: &str, key: &str, value: &dyn std::fmt::Display| {
        if !note.is_empty() {
            text.push_str(&format!("# {note}\n"));
        }
        text.push_str(&format!("{key} = {value}\n"));
    };
    put("", "icon_size", &s.icon_size);
    put("", "magnified_size", &s.magnified);
    put("", "magnification", &s.magnify);
    put("", "hide_taskbar", &s.hide_taskbar);
    put("", "reserve_dock_space", &s.reserve_dock);
    put("the Dock hides until the pointer rests at the bottom edge", "dock_autohide", &s.dock_autohide);
    put("minimized windows go into their app's icon, without tiles of their own", "minimize_to_app", &s.minimize_to_app);
    put("the Apps item next to Finder in the Dock", "apps_in_dock", &s.apps_in_dock);
    put("auto | light | dark", "appearance", &s.appearance);
    put("", "tray_icons", &s.tray_icons);
    put("", "banners", &s.banners);
    put("Do Not Disturb: banners stay hidden", "focus", &s.focus);
    put("Windows' Do Not Disturb turns it on too", "follow_windows_focus", &s.follow_windows_focus);
    put("", "auto_update", &s.auto_update);
    put("one brief launch hop", "animate_opening", &s.launch_bounce);
    put("animate Finder's own windows", "window_opening", &s.window_opening);
    put("how windows go into the Dock: genie | scale", "minimize_effect", &s.minimize_effect);
    put("macrust (our Finder) | explorer (Windows Explorer opens folders)", "file_manager", if s.file_manager { &"macrust" } else { &"explorer" });
    put("the volume keys show macRust's indicator", "volume_hud", &s.volume_hud);
    put("macOS-style Alt+Tab (app switcher)", "app_switcher", &s.app_switcher);
    put("Ctrl+Up: Mission Control, Ctrl+Down: the front app's windows", "mission_control_keys", &s.mission_keys);
    put("the strip at the right end of the menu bar shows the desktop", "show_desktop_button", &s.desktop_button);
    put("hot corners: none | mission | app_windows | desktop | lock | notifications", "hot_corner_tl", &s.hot_corners[0].name());
    put("", "hot_corner_tr", &s.hot_corners[1].name());
    put("", "hot_corner_bl", &s.hot_corners[2].name());
    put("", "hot_corner_br", &s.hot_corners[3].name());
    text
}

/// One writer at a time, across the shell, the Finder and Settings. Released
/// when the file closes.
fn lock() -> Option<std::fs::File> {
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(data_dir().join("settings.lock")).ok()?;
    file.lock().ok()?;
    Some(file)
}

/// A reader never sees half a file: the new text replaces the old in one step.
fn write_atomic(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path).or_else(|_| {
        // Something holds the old file open without allowing it to be replaced.
        let _ = std::fs::remove_file(&temp);
        std::fs::write(path, text)
    })
}

/// Persists one switch, leaving the rest of the user's file as it is.
pub fn set_setting(key: &str, value: bool) {
    set_value(key, if value { "true" } else { "false" });
}

/// Changes one key in the file as it is now; other keys, unknown ones and
/// comments stay. False if nothing was written.
pub fn set_value(key: &str, value: &str) -> bool {
    // A missing or old file gets every key first, so that no later version
    // migration overrides this change.
    load_settings();
    let path = settings_path();
    let _lock = lock();
    let text = match read_text(&path) {
        Some(Ok(t)) => t,
        None => String::new(),
        // Unreadable for now: never overwrite it.
        Some(Err(())) => return false,
    };
    write_atomic(&path, &crate::settings_logic::set_key(&text, key, value)).is_ok()
}

/// `None` when the file does not exist yet (first run).
pub fn load_pins() -> Option<Vec<Pin>> {
    let text = match read_text(&dock_path())? {
        Ok(t) => t,
        // Unreadable for now (locked, permissions): show no pins, never overwrite.
        Err(()) => return Some(Vec::new()),
    };
    let mut pins = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(3, '|');
        let (Some(name), Some(kind), Some(value)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let source = match kind {
            "exe" => Source::Exe(value.to_string()),
            "aumid" => Source::Aumid(value.to_string()),
            _ => continue,
        };
        pins.push(Pin { name: name.to_string(), source });
    }
    Some(pins)
}

pub fn save_pins(pins: &[Pin]) {
    let mut text = String::from("# name|exe|path  or  name|aumid|AppUserModelID\n");
    for p in pins {
        let (kind, value) = match &p.source {
            Source::Exe(v) => ("exe", v),
            Source::Aumid(v) => ("aumid", v),
        };
        text.push_str(&format!("{}|{kind}|{value}\n", p.name.replace('|', " ")));
    }
    let _ = std::fs::write(dock_path(), text);
}
