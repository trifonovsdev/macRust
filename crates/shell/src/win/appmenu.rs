//! Reads the menu bars of Win32 apps (`HMENU`) on a thread of its own. Menus
//! are session-wide USER objects, so another process may read them, but many
//! apps only fill in and enable rows when told a menu is about to open, and
//! that message has to wait for the app.

use std::sync::mpsc::{Receiver, Sender, channel};

use macrust_ui::appmenu::{self, Command, Item};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMenu, GetMenuInfo, GetMenuItemCount, GetMenuItemInfoW, HMENU, MENUINFO, MENUITEMINFOW, MFS_CHECKED, MFS_DISABLED,
    MFT_SEPARATOR, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU, MIM_STYLE, MNS_NOTIFYBYPOS, PostMessageW,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, WM_COMMAND, WM_INITMENU, WM_INITMENUPOPUP, WM_MENUCOMMAND,
};
use windows::core::PWSTR;

use super::util::{hwnd_from_isize, hwnd_to_isize, log};

/// An app that needs longer than this to prepare a menu gets it as it is.
const PREPARE_MS: u32 = 250;
const MAX_DEPTH: usize = 4;
const MAX_ROWS: i32 = 300;

pub enum Request {
    Titles(HWND),
    Items { window: HWND, at: u32, seq: u32 },
}

pub enum Reply {
    /// Positions and labels of the menu bar; empty without one.
    Titles { window: isize, titles: Vec<(u32, String)> },
    Items { seq: u32, items: Vec<Item> },
}

enum Job {
    Titles(isize),
    Items(isize, u32, u32),
}

pub struct AppMenus {
    tx: Sender<Job>,
    pub rx: Receiver<Reply>,
}

impl AppMenus {
    pub fn start(notify: HWND, msg: u32) -> Self {
        let (tx, jobs) = channel::<Job>();
        let (out, rx) = channel();
        let to = hwnd_to_isize(notify);
        let spawned = std::thread::Builder::new().name("app menus".into()).spawn(move || {
            while let Ok(job) = jobs.recv() {
                let reply = match job {
                    Job::Titles(h) => Reply::Titles { window: h, titles: titles(hwnd_from_isize(h)) },
                    Job::Items(h, at, seq) => Reply::Items { seq, items: items(hwnd_from_isize(h), at) },
                };
                if out.send(reply).is_err() {
                    return;
                }
                unsafe {
                    let _ = PostMessageW(Some(hwnd_from_isize(to)), msg, WPARAM(0), LPARAM(0));
                }
            }
        });
        if let Err(e) = spawned {
            log(format!("app menus: cannot start thread: {e}"));
        }
        Self { tx, rx }
    }

    /// False when the thread is gone.
    pub fn ask(&self, r: Request) -> bool {
        let job = match r {
            Request::Titles(h) => Job::Titles(hwnd_to_isize(h)),
            Request::Items { window, at, seq } => Job::Items(hwnd_to_isize(window), at, seq),
        };
        self.tx.send(job).is_ok()
    }
}

struct Raw {
    text: String,
    id: u32,
    sub: HMENU,
    enabled: bool,
    checked: bool,
    separator: bool,
}

fn row(menu: HMENU, at: u32) -> Option<Raw> {
    unsafe {
        let mut mii = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_SUBMENU | MIIM_STRING,
            ..Default::default()
        };
        // Without a buffer the call reports the length of the text.
        GetMenuItemInfoW(menu, at, true, &mut mii).ok()?;
        let mut text = String::new();
        let separator = mii.fType.0 & MFT_SEPARATOR.0 != 0;
        if !separator && mii.cch > 0 {
            let mut buf = vec![0u16; mii.cch as usize + 1];
            let mut t = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_STRING,
                dwTypeData: PWSTR(buf.as_mut_ptr()),
                cch: buf.len() as u32,
                ..Default::default()
            };
            if GetMenuItemInfoW(menu, at, true, &mut t).is_ok() {
                text = super::util::from_wide(&buf);
            }
        }
        Some(Raw {
            text,
            id: mii.wID,
            sub: mii.hSubMenu,
            enabled: mii.fState.0 & MFS_DISABLED.0 == 0,
            checked: mii.fState.0 & MFS_CHECKED.0 != 0,
            separator,
        })
    }
}

fn count(menu: HMENU) -> u32 {
    unsafe { GetMenuItemCount(Some(menu)) }.clamp(0, MAX_ROWS) as u32
}

fn titles(h: HWND) -> Vec<(u32, String)> {
    let menu = unsafe { GetMenu(h) };
    if menu.is_invalid() {
        return Vec::new();
    }
    (0..count(menu))
        .filter_map(|i| {
            let r = row(menu, i)?;
            let (label, _) = appmenu::menu_label(&r.text);
            // The system icon of a maximized MDI child has no text.
            (!label.is_empty() && !r.separator).then_some((i, label))
        })
        .collect()
}

fn tell(h: HWND, msg: u32, wp: usize, lp: isize) {
    unsafe {
        SendMessageTimeoutW(h, msg, WPARAM(wp), LPARAM(lp), SMTO_ABORTIFHUNG | SMTO_BLOCK, PREPARE_MS, None);
    }
}

fn items(h: HWND, at: u32) -> Vec<Item> {
    let bar = unsafe { GetMenu(h) };
    if bar.is_invalid() {
        return Vec::new();
    }
    tell(h, WM_INITMENU, bar.0 as usize, 0);
    let by_position = unsafe {
        let mut mi = MENUINFO { cbSize: size_of::<MENUINFO>() as u32, fMask: MIM_STYLE, ..Default::default() };
        GetMenuInfo(bar, &mut mi).is_ok() && mi.dwStyle.0 & MNS_NOTIFYBYPOS.0 != 0
    };
    let Some(r) = row(bar, at) else { return Vec::new() };
    if r.sub.is_invalid() {
        // A command right in the menu bar.
        return vec![item(r, bar, at, by_position)];
    }
    read(h, r.sub, at, by_position, 0)
}

fn item(r: Raw, menu: HMENU, at: u32, by_position: bool) -> Item {
    let (label, shortcut) = appmenu::menu_label(&r.text);
    let command = if by_position {
        Command::Message { msg: WM_MENUCOMMAND, wp: at as usize, lp: menu.0 as isize }
    } else {
        // LOWORD: the id; HIWORD 0: from a menu.
        Command::Message { msg: WM_COMMAND, wp: (r.id & 0xffff) as usize, lp: 0 }
    };
    Item { label, shortcut, enabled: r.enabled, checked: r.checked, command: Some(command), ..Item::default() }
}

fn read(h: HWND, menu: HMENU, at: u32, by_position: bool, depth: usize) -> Vec<Item> {
    tell(h, WM_INITMENUPOPUP, menu.0 as usize, at as isize);
    let mut out = Vec::new();
    for i in 0..count(menu) {
        let Some(r) = row(menu, i) else { continue };
        if r.separator {
            out.push(Item { separator: true, ..Item::default() });
            continue;
        }
        let sub = r.sub;
        let mut it = item(r, menu, i, by_position);
        if it.label.is_empty() {
            continue; // Owner-drawn without a text: nothing to show.
        }
        if !sub.is_invalid() {
            it.command = None;
            if it.enabled && depth < MAX_DEPTH {
                it.children = read(h, sub, i, by_position, depth + 1);
            }
        }
        out.push(it);
    }
    appmenu::tidy(out)
}
