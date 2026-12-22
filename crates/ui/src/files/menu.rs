//! Rows of the Finder's context menus, in macOS order. The tags are commands
//! the Windows host carries out.

use super::format;
use super::layout::View;
use super::model::{Column, Entry};
use super::strings::FileStrings;
use super::view::Browser;
use crate::menu::MenuEntry;
use crate::symbols::Symbol;

pub const ICONS: u32 = 1;
pub const LIST: u32 = 2;
pub const COLUMNS: u32 = 3;
/// Four in a row: name, modified, size, kind.
pub const SORT: u32 = 10;
pub const FOLDERS_FIRST: u32 = 14;
pub const HIDDEN: u32 = 20;
pub const PATHBAR: u32 = 21;
pub const PREVIEW: u32 = 22;
pub const NEW_FOLDER: u32 = 30;
pub const PASTE: u32 = 31;
pub const REFRESH: u32 = 32;
pub const EXPLORER: u32 = 40;
pub const UNDO: u32 = 50;
pub const FOLDER_WITH: u32 = 51;
pub const DUPLICATE: u32 = 52;
pub const COPY_PATH: u32 = 53;
pub const OPEN: u32 = 54;
pub const NEW_WINDOW: u32 = 55;
pub const RUN_AS: u32 = 56;
pub const TRASH: u32 = 57;
pub const INFO: u32 = 58;
pub const RENAME: u32 = 59;
pub const COMPRESS: u32 = 60;
pub const ALIAS: u32 = 61;
pub const QUICK_LOOK: u32 = 62;
pub const COPY: u32 = 63;
pub const SHARE: u32 = 64;
pub const TO_PNG: u32 = 65;
pub const TO_JPEG: u32 = 66;
pub const DESKTOP_PICTURE: u32 = 67;
pub const EJECT: u32 = 68;
pub const WINDOWS_MENU: u32 = 69;
/// Submenus the host fills when they are opened.
pub const OPEN_WITH: u32 = 80;
pub const MORE: u32 = 81;
pub const OTHER_APP: u32 = 82;
/// The program of this number in "Open With".
pub const APP_BASE: u32 = 0x100;
/// The shell command of this number in "More Actions".
pub const SHELL_BASE: u32 = 0x1000;

fn row(label: &str, tag: u32, symbol: Symbol) -> MenuEntry {
    MenuEntry::item(label, tag).icon(symbol)
}

fn more(s: &FileStrings) -> MenuEntry {
    MenuEntry::item(s.more_actions, MORE).lazy()
}

/// Pictures Windows' own codecs both read and write.
fn picture(e: &Entry) -> bool {
    matches!(e.ext.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "tif" | "tiff" | "gif" | "heic" | "webp")
}

fn program(e: &Entry) -> bool {
    matches!(e.ext.as_str(), "exe" | "bat" | "cmd" | "msi")
}

/// The menu of the selected items.
pub fn items(b: &Browser) -> Vec<MenuEntry> {
    let s = b.strings;
    let sel: Vec<&Entry> = b.list.selected_entries().collect();
    let one = match sel[..] {
        [e] => Some(e),
        _ => None,
    };
    let files = sel.iter().all(|e| !e.dir);
    let mut m = Vec::new();
    if one.is_none() {
        m.push(row(&format!("{} ({})", s.new_folder_with_selection, sel.len()), FOLDER_WITH, Symbol::FolderPlus));
        m.push(MenuEntry::sep());
    }
    m.push(row(s.open, OPEN, Symbol::Open));
    if one.is_some_and(|e| e.dir) {
        m.push(row(s.open_new_window, NEW_WINDOW, Symbol::WindowPlus));
    }
    if one.is_some_and(program) {
        m.push(MenuEntry::item(s.run_as_admin, RUN_AS));
    } else if files {
        m.push(MenuEntry::item(s.open_with, OPEN_WITH).lazy());
    }
    m.push(MenuEntry::sep());
    m.push(row(s.move_to_trash, TRASH, Symbol::Trash).shortcut("Del"));
    m.push(MenuEntry::sep());
    m.push(row(s.get_info, INFO, Symbol::Info).shortcut("Alt+Enter"));
    let compress = match one {
        Some(e) => {
            // The label must not push the shortcuts off the menu.
            let name = format::shorten(&e.name, 32);
            if s.ru { format!("{} «{name}»", s.compress) } else { format!("{} “{name}”", s.compress) }
        }
        None => s.compress.to_string(),
    };
    if one.is_some() {
        m.push(row(s.rename, RENAME, Symbol::Pencil).shortcut("F2"));
    }
    m.push(row(&compress, COMPRESS, Symbol::Archive));
    m.push(row(s.duplicate, DUPLICATE, Symbol::Duplicate).shortcut("Ctrl+D"));
    m.push(row(s.make_alias, ALIAS, Symbol::Alias));
    if one.is_some() {
        m.push(row(s.quick_look, QUICK_LOOK, Symbol::Eye).shortcut(s.space_key));
    }
    m.push(MenuEntry::sep());
    m.push(row(s.copy, COPY, Symbol::Copy).shortcut("Ctrl+C"));
    m.push(row(s.copy_as_path, COPY_PATH, Symbol::Link).shortcut("Ctrl+Shift+C"));
    if files {
        m.push(row(s.share, SHARE, Symbol::Share));
    }
    m.push(MenuEntry::sep());
    if let Some(e) = one.filter(|e| !e.dir && picture(e)) {
        let mut quick = Vec::new();
        if e.ext != "png" {
            quick.push(row(s.convert_png, TO_PNG, Symbol::Photo));
        }
        if !matches!(e.ext.as_str(), "jpg" | "jpeg") {
            quick.push(row(s.convert_jpeg, TO_JPEG, Symbol::Photo));
        }
        m.push(MenuEntry::item(s.quick_actions, 0).submenu(quick));
        m.push(MenuEntry::item(s.set_desktop_picture, DESKTOP_PICTURE));
    }
    m.push(more(s));
    m
}

/// The menu of a sidebar place.
pub fn place(s: &FileStrings, eject: bool) -> Vec<MenuEntry> {
    let mut m = vec![row(s.open, OPEN, Symbol::Open), row(s.open_new_window, NEW_WINDOW, Symbol::WindowPlus), MenuEntry::sep()];
    if eject {
        m.push(row(s.eject, EJECT, Symbol::Eject));
    }
    m.extend([row(s.get_info, INFO, Symbol::Info), row(s.copy_as_path, COPY_PATH, Symbol::Link), MenuEntry::sep(), more(s)]);
    m
}

/// The menu of the folder's empty space; `paste` when the clipboard holds files.
pub fn background(b: &Browser, paste: bool) -> Vec<MenuEntry> {
    let s = b.strings;
    let sort = b.list.sort;
    let view = |label: &str, tag, symbol, v: View, key: &str| row(label, tag, symbol).checked(b.view == v).shortcut(key);
    let col = |c: Column, i: u32| MenuEntry::item(s.column(c), SORT + i).checked(sort.column == c);
    let mut m = vec![row(s.new_folder, NEW_FOLDER, Symbol::FolderPlus).shortcut("Ctrl+Shift+N")];
    if paste {
        m.push(row(s.paste, PASTE, Symbol::Paste).shortcut("Ctrl+V"));
    }
    if !b.undo.is_empty() {
        m.push(row(s.undo, UNDO, Symbol::Undo).shortcut("Ctrl+Z"));
    }
    m.extend([
        MenuEntry::sep(),
        row(s.get_info, INFO, Symbol::Info),
        MenuEntry::sep(),
        MenuEntry::item(s.view, 0).submenu(vec![
            view(s.view_icons, ICONS, Symbol::Grid, View::Icons, "Ctrl+1"),
            view(s.view_list, LIST, Symbol::List, View::List, "Ctrl+2"),
            view(s.view_columns, COLUMNS, Symbol::Columns, View::Columns, "Ctrl+3"),
            MenuEntry::sep(),
            row(s.show_path_bar, PATHBAR, Symbol::PathBar).checked(b.show_pathbar),
            row(s.show_preview, PREVIEW, Symbol::SidebarRight).checked(b.show_preview).shortcut("Alt+P"),
            row(s.show_hidden, HIDDEN, Symbol::Eye).checked(b.list.show_hidden).shortcut("Ctrl+Shift+."),
        ]),
        MenuEntry::item(s.sort_by, 0).submenu(vec![
            col(Column::Name, 0),
            col(Column::Modified, 1),
            col(Column::Size, 2),
            col(Column::Kind, 3),
            MenuEntry::sep(),
            MenuEntry::item(s.folders_first, FOLDERS_FIRST).checked(sort.folders_first),
        ]),
        row(s.refresh, REFRESH, Symbol::RotateRight).shortcut("F5"),
        MenuEntry::sep(),
        row(s.open_in_explorer, EXPLORER, Symbol::Window),
        more(s),
    ]);
    m
}

/// A row of Windows' own menu, before it is ours.
#[derive(Clone, Debug, Default)]
pub struct ShellRow {
    pub label: String,
    /// Command number, without the base.
    pub id: u32,
    pub verb: String,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    pub icon: Option<(u32, u32, Vec<u8>)>,
    pub children: Vec<ShellRow>,
}

/// Commands our own menu already has.
const OURS: [&str; 13] =
    ["open", "delete", "rename", "copy", "cut", "paste", "pastelink", "properties", "link", "copyaspath", "eject", "openas", "windows.modernshare"];

/// The label without its mnemonic, and the shortcut after the tab.
pub fn split_label(text: &str) -> (String, String) {
    let (label, key) = text.split_once('\t').unwrap_or((text, ""));
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars();
    while let Some(c) = chars.next() {
        if c != '&' {
            out.push(c);
        } else if let Some(next) = chars.next() {
            out.push(next);
        }
    }
    // East Asian menus put the mnemonic in brackets at the end: "Open(O)".
    if label.ends_with(')')
        && let Some(at) = label.rfind("(&")
        && label[at..].chars().count() == 4
    {
        out.truncate(out.char_indices().rev().nth(2).map_or(out.len(), |c| c.0));
    }
    (out.trim().to_string(), key.trim().to_string())
}

/// Windows' rows as ours: without the commands our menu has, empty submenus
/// and doubled separators.
pub fn from_shell(rows: Vec<ShellRow>, top: bool) -> Vec<MenuEntry> {
    let mut out: Vec<MenuEntry> = Vec::new();
    for r in rows {
        if r.separator {
            if out.last().is_some_and(|l| !l.separator) {
                out.push(MenuEntry::sep());
            }
            continue;
        }
        if r.label.is_empty() || top && OURS.contains(&r.verb.to_lowercase().as_str()) {
            continue;
        }
        let (label, key) = split_label(&r.label);
        let icon = r.icon.and_then(|(w, h, data)| crate::gfx::Image::from_rgba(w, h, data)).map(std::rc::Rc::new);
        let e = MenuEntry::item(label, SHELL_BASE + r.id).enabled(r.enabled).checked(r.checked).shortcut(key).image(icon);
        if r.children.is_empty() {
            out.push(e);
        } else {
            let kids = from_shell(r.children, false);
            if !kids.is_empty() {
                out.push(e.submenu(kids));
            }
        }
    }
    if out.last().is_some_and(|l| l.separator) {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_lose_their_mnemonics() {
        assert_eq!(split_label("&Print\tCtrl+P"), ("Print".into(), "Ctrl+P".into()));
        assert_eq!(split_label("Save && &Quit"), ("Save & Quit".into(), "".into()));
        assert_eq!(split_label("開く(&O)"), ("開く".into(), "".into()));
        assert_eq!(split_label("Notes (old)"), ("Notes (old)".into(), "".into()));
        assert_eq!(split_label("Stray &"), ("Stray".into(), "".into()));
    }

    #[test]
    fn windows_rows_are_filtered_and_their_gaps_closed() {
        let row = |label: &str, id, verb: &str| ShellRow { label: label.into(), id, verb: verb.into(), enabled: true, ..Default::default() };
        let gap = || ShellRow { separator: true, ..Default::default() };
        let rows = vec![
            gap(),
            row("&Open", 1, "Open"),
            gap(),
            row("7-Zip", 2, "").with(vec![row("Add", 3, ""), gap(), row("open", 4, "open")]),
            gap(),
            gap(),
            row("Empty", 5, "").with(vec![gap()]),
            row("", 6, ""),
            row("&Delete", 7, "delete"),
            gap(),
        ];
        let got = from_shell(rows, true);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].label, "7-Zip");
        // Only the top level repeats our commands.
        assert_eq!(got[0].children.len(), 3);
        assert_eq!(got[0].children[2].tag, SHELL_BASE + 4);
    }

    impl ShellRow {
        fn with(mut self, children: Vec<ShellRow>) -> Self {
            self.children = children;
            self
        }
    }

    fn browser(entries: Vec<Entry>, select: &[usize]) -> Browser {
        let mut b = Browser::new(&FileStrings::EN, std::rc::Rc::new(super::super::art::Art::new()), 900.0, 600.0, 1.0);
        b.navigate("C:\\x");
        b.loaded(entries, Vec::new(), true, None);
        b.list.select_none();
        for &i in select {
            b.list.click(i, true, false);
        }
        b
    }

    fn tags(m: &[MenuEntry]) -> Vec<u32> {
        m.iter().filter(|e| !e.separator).map(|e| e.tag).collect()
    }

    #[test]
    fn the_item_menu_fits_what_is_selected() {
        let entries = || {
            vec![
                Entry::new("Folder", true, 0, 0, 0),
                Entry::new("photo.png", false, 5, 0, 0),
                Entry::new("setup.exe", false, 5, 0, 0),
            ]
        };
        let folder = tags(&items(&browser(entries(), &[0])));
        assert!(folder.contains(&NEW_WINDOW) && !folder.contains(&OPEN_WITH) && !folder.contains(&SHARE));
        let photo = items(&browser(entries(), &[1]));
        assert!(tags(&photo).contains(&OPEN_WITH) && tags(&photo).contains(&DESKTOP_PICTURE));
        // A PNG is not offered as a PNG again.
        let quick = photo.iter().find(|e| e.label == "Quick Actions").unwrap();
        assert_eq!(tags(&quick.children), [TO_JPEG]);
        assert!(photo.iter().any(|e| e.label == "Compress “photo.png”"));
        let exe = tags(&items(&browser(entries(), &[2])));
        assert!(exe.contains(&RUN_AS) && !exe.contains(&OPEN_WITH));
        let many = items(&browser(entries(), &[0, 1]));
        assert_eq!(many[0].label, "New Folder with Selection (2)");
        assert!(!tags(&many).contains(&RENAME) && !tags(&many).contains(&QUICK_LOOK));
    }

    #[test]
    fn paste_shows_only_with_files_on_the_clipboard() {
        let b = browser(Vec::new(), &[]);
        assert!(!tags(&background(&b, false)).contains(&PASTE));
        assert!(tags(&background(&b, true)).contains(&PASTE));
        // Commands of one menu never share a tag.
        let m = background(&b, true);
        let mut all: Vec<u32> = m.iter().chain(m.iter().flat_map(|e| &e.children)).filter(|e| e.tag != 0).map(|e| e.tag).collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
    }
}
