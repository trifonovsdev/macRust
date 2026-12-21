//! The menus an app shows in the menu bar. Win32 apps with a real menu get
//! that one (`menu_label` cleans its texts); for the rest there are only
//! commands known to work in that kind of app.

/// Virtual-key codes of the keys the menus send.
pub mod vk {
    pub const RETURN: u16 = 0x0D;
    pub const ESCAPE: u16 = 0x1B;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const DELETE: u16 = 0x2E;
    pub const F2: u16 = 0x71;
    pub const F5: u16 = 0x74;
    pub const F11: u16 = 0x7A;
    pub const PLUS: u16 = 0xBB;
    pub const MINUS: u16 = 0xBD;
    pub const PERIOD: u16 = 0xBE;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub vk: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// A shortcut typed into the active window.
    Keys(Keys),
    /// A command of the app's own Win32 menu.
    Message { msg: u32, wp: usize, lp: isize },
    CloseWindow,
    /// A new Finder window at this place.
    Go(Place),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Computer,
    Trash,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub label: String,
    pub shortcut: String,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    pub command: Option<Command>,
    pub children: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Title {
    pub label: String,
    pub items: Vec<Item>,
}

/// Win32 menu text: `&Save As...\tCtrl+S` -> ("Save As…", "Ctrl+S").
pub fn menu_label(raw: &str) -> (String, String) {
    let (text, short) = raw.split_once('\t').or_else(|| raw.split_once('\u{8}')).unwrap_or((raw, ""));
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            // "&&" is a literal ampersand, a single one marks the access key.
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    // "File(&F)": Asian translations append the access key.
    let trimmed = out.trim();
    let text = match trimmed.strip_suffix(')').and_then(|t| t.rsplit_once('(')) {
        Some((head, key)) if key.chars().count() == 1 && raw.contains(&format!("(&{key})")) => head.trim_end(),
        _ => trimmed,
    };
    let text = text.strip_suffix("...").map(|t| format!("{t}…")).unwrap_or_else(|| text.to_string());
    (text, short.trim().to_string())
}

/// Drops separators at the ends and in a row (left over after nameless
/// owner-drawn items were skipped).
pub fn tidy(items: Vec<Item>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::with_capacity(items.len());
    for i in items {
        if !i.separator || out.last().is_some_and(|l| !l.separator) {
            out.push(i);
        }
    }
    while out.last().is_some_and(|l| l.separator) {
        out.pop();
    }
    out
}

/// Whether the app's own menus already include Window.
pub fn has_window_menu(titles: &[String]) -> bool {
    titles.iter().any(|t| matches!(t.to_lowercase().as_str(), "window" | "windows" | "окно" | "окна"))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The desktop is in front: no window to type into.
    Desktop,
    /// macRust's file manager.
    Finder,
    /// Windows Explorer.
    Explorer,
    Browser,
    /// No commands are certain except editing and closing.
    Other,
}

pub fn kind_of(exe_name: &str) -> Kind {
    match exe_name.to_lowercase().as_str() {
        "explorer.exe" => Kind::Explorer,
        "chrome.exe" | "msedge.exe" | "firefox.exe" | "brave.exe" | "opera.exe" | "vivaldi.exe" | "browser.exe" | "chromium.exe"
        | "librewolf.exe" | "zen.exe" | "thorium.exe" | "waterfox.exe" => Kind::Browser,
        _ => Kind::Other,
    }
}

struct Menu {
    ru: bool,
    live: bool,
    items: Vec<Item>,
}

const C: u8 = 1;
const S: u8 = 2;
const A: u8 = 4;

impl Menu {
    fn new(ru: bool, live: bool) -> Self {
        Self { ru, live, items: Vec::new() }
    }

    fn add(mut self, ru: &str, en: &str, enabled: bool, shortcut: String, command: Command) -> Self {
        let label = if self.ru { ru } else { en }.to_string();
        self.items.push(Item { label, shortcut, enabled, command: Some(command), ..Item::default() });
        self
    }

    /// A row that types `mods` + `vk` into the active window.
    fn key(self, ru: &str, en: &str, mods: u8, vk: u16) -> Self {
        let keys = Keys { ctrl: mods & C != 0, shift: mods & S != 0, alt: mods & A != 0, vk };
        let live = self.live;
        self.add(ru, en, live, shortcut(keys), Command::Keys(keys))
    }

    fn go(self, ru: &str, en: &str, p: Place) -> Self {
        self.add(ru, en, true, String::new(), Command::Go(p))
    }

    fn close(self) -> Self {
        let live = self.live;
        self.add("Закрыть окно", "Close Window", live, "Alt+F4".into(), Command::CloseWindow)
    }

    fn sep(mut self) -> Self {
        self.items.push(Item { separator: true, ..Item::default() });
        self
    }

    fn title(self, ru: &str, en: &str) -> Title {
        Title { label: if self.ru { ru } else { en }.to_string(), items: self.items }
    }
}

pub fn shortcut(k: Keys) -> String {
    let mut s = String::new();
    for (on, name) in [(k.ctrl, "Ctrl+"), (k.alt, "Alt+"), (k.shift, "Shift+")] {
        if on {
            s.push_str(name);
        }
    }
    match k.vk {
        vk::RETURN => s.push('↵'),
        vk::ESCAPE => s.push_str("Esc"),
        vk::LEFT => s.push('←'),
        vk::UP => s.push('↑'),
        vk::RIGHT => s.push('→'),
        vk::DOWN => s.push('↓'),
        vk::DELETE => s.push_str("Del"),
        vk::F2 => s.push_str("F2"),
        vk::F5 => s.push_str("F5"),
        vk::F11 => s.push_str("F11"),
        vk::PLUS => s.push('+'),
        vk::MINUS => s.push('−'),
        vk::PERIOD => s.push('.'),
        c => s.push(c as u8 as char),
    }
    s
}

fn edit(ru: bool, live: bool, find: bool) -> Title {
    let m = Menu::new(ru, live)
        .key("Отменить", "Undo", C, b'Z' as u16)
        .key("Повторить", "Redo", C, b'Y' as u16)
        .sep()
        .key("Вырезать", "Cut", C, b'X' as u16)
        .key("Скопировать", "Copy", C, b'C' as u16)
        .key("Вставить", "Paste", C, b'V' as u16)
        .key("Выбрать всё", "Select All", C, b'A' as u16);
    if find { m.sep().key("Найти…", "Find…", C, b'F' as u16) } else { m }.title("Правка", "Edit")
}

/// Menus of an app without a Win32 menu.
pub fn builtin(kind: Kind, ru: bool) -> Vec<Title> {
    match kind {
        Kind::Desktop | Kind::Finder | Kind::Explorer => finder(kind, ru),
        Kind::Browser => browser(ru),
        Kind::Other => vec![Menu::new(ru, true).close().title("Файл", "File"), edit(ru, true, false)],
    }
}

fn finder(kind: Kind, ru: bool) -> Vec<Title> {
    let live = kind != Kind::Desktop;
    let file = Menu::new(ru, live)
        .add("Новое окно Finder", "New Finder Window", true, "Ctrl+N".into(), Command::Go(Place::Home))
        .key("Новая папка", "New Folder", C | S, b'N' as u16)
        .key("Открыть", "Open", 0, vk::RETURN)
        .sep()
        .key("Переименовать", "Rename", 0, vk::F2)
        .key("Переместить в Корзину", "Move to Recycle Bin", 0, vk::DELETE)
        .sep()
        .close()
        .title("Файл", "File");
    let mut out = vec![file, edit(ru, live, true)];
    if kind == Kind::Finder {
        out.push(
            Menu::new(ru, true)
                .key("Значки", "as Icons", C, b'1' as u16)
                .key("Список", "as List", C, b'2' as u16)
                .key("Колонки", "as Columns", C, b'3' as u16)
                .sep()
                .key("Просмотр", "Preview", A, b'P' as u16)
                .key("Скрытые файлы", "Hidden Files", C | S, vk::PERIOD)
                .sep()
                .key("Обновить", "Refresh", 0, vk::F5)
                .title("Вид", "View"),
        );
    }
    out.push(
        Menu::new(ru, live)
            .key("Назад", "Back", A, vk::LEFT)
            .key("Вперёд", "Forward", A, vk::RIGHT)
            .key("Вложенная папка уровнем выше", "Enclosing Folder", A, vk::UP)
            .sep()
            .go("Личное", "Home", Place::Home)
            .go("Рабочий стол", "Desktop", Place::Desktop)
            .go("Документы", "Documents", Place::Documents)
            .go("Загрузки", "Downloads", Place::Downloads)
            .go("Изображения", "Pictures", Place::Pictures)
            .sep()
            .go("Компьютер", "Computer", Place::Computer)
            .go("Корзина", "Recycle Bin", Place::Trash)
            .title("Переход", "Go"),
    );
    out
}

fn browser(ru: bool) -> Vec<Title> {
    let m = || Menu::new(ru, true);
    vec![
        m().key("Новая вкладка", "New Tab", C, b'T' as u16)
            .key("Новое окно", "New Window", C, b'N' as u16)
            .key("Открыть закрытую вкладку", "Reopen Closed Tab", C | S, b'T' as u16)
            .key("Открыть файл…", "Open File…", C, b'O' as u16)
            .sep()
            .key("Закрыть вкладку", "Close Tab", C, b'W' as u16)
            .close()
            .key("Сохранить как…", "Save As…", C, b'S' as u16)
            .sep()
            .key("Напечатать…", "Print…", C, b'P' as u16)
            .title("Файл", "File"),
        edit(ru, true, true),
        m().key("Перезагрузить страницу", "Reload Page", C, b'R' as u16)
            .sep()
            .key("Фактический размер", "Actual Size", C, b'0' as u16)
            .key("Увеличить", "Zoom In", C, vk::PLUS)
            .key("Уменьшить", "Zoom Out", C, vk::MINUS)
            .sep()
            .key("Перейти в полноэкранный режим", "Enter Full Screen", 0, vk::F11)
            .title("Вид", "View"),
        m().key("Назад", "Back", A, vk::LEFT)
            .key("Вперёд", "Forward", A, vk::RIGHT)
            .sep()
            .key("Показать всю историю", "Show All History", C, b'H' as u16)
            .title("История", "History"),
        m().key("Добавить закладку…", "Add Bookmark…", C, b'D' as u16).title("Закладки", "Bookmarks"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win32_labels_lose_access_keys_and_split_the_shortcut() {
        let l = |s: &str| menu_label(s);
        assert_eq!(l("&Save As...\tCtrl+S"), ("Save As…".into(), "Ctrl+S".into()));
        assert_eq!(l("Find && Replace"), ("Find & Replace".into(), String::new()));
        assert_eq!(l("ファイル(&F)"), ("ファイル".into(), String::new()));
        assert_eq!(l("Copy (2)"), ("Copy (2)".into(), String::new()));
        assert_eq!(l("&"), (String::new(), String::new()));
        assert_eq!(l(""), (String::new(), String::new()));
    }

    #[test]
    fn stray_separators_go_away() {
        let sep = || Item { separator: true, ..Item::default() };
        let item = || Item { label: "x".into(), ..Item::default() };
        let out = tidy(vec![sep(), item(), sep(), sep(), item(), sep()]);
        assert_eq!(out.iter().map(|i| i.separator).collect::<Vec<_>>(), [false, true, false]);
        assert!(tidy(vec![sep(), sep()]).is_empty());
    }

    #[test]
    fn on_the_desktop_only_commands_that_need_no_window_are_enabled() {
        for t in builtin(Kind::Desktop, false) {
            for i in t.items.iter().filter(|i| !i.separator) {
                assert_eq!(i.enabled, matches!(i.command, Some(Command::Go(_))), "{}", i.label);
            }
        }
    }

    #[test]
    fn every_builtin_menu_is_complete_in_both_languages() {
        for kind in [Kind::Desktop, Kind::Finder, Kind::Explorer, Kind::Browser, Kind::Other] {
            let (ru, en) = (builtin(kind, true), builtin(kind, false));
            assert_eq!(ru.len(), en.len());
            for (r, e) in ru.iter().zip(&en) {
                assert!(!r.items.is_empty() && r.items == tidy(r.items.clone()));
                assert_eq!(r.items.len(), e.items.len());
                assert!(r.label.chars().any(|c| ('а'..='я').contains(&c)) && e.label.is_ascii());
            }
        }
    }

    #[test]
    fn shortcuts_read_like_windows_ones() {
        assert_eq!(shortcut(Keys { ctrl: true, shift: true, alt: false, vk: b'N' as u16 }), "Ctrl+Shift+N");
        assert_eq!(shortcut(Keys { ctrl: false, shift: false, alt: true, vk: vk::LEFT }), "Alt+←");
    }

    #[test]
    fn an_apps_own_window_menu_replaces_ours() {
        assert!(has_window_menu(&["Файл".into(), "Окно".into()]));
        assert!(!has_window_menu(&["File".into(), "View".into()]));
    }
}
