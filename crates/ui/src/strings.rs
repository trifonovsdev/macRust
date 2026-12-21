//! UI copy in Russian and English.

pub struct Strings {
    pub about: &'static str,
    pub settings: &'static str,
    pub store: &'static str,
    pub force_quit: &'static str,
    pub sleep: &'static str,
    pub restart: &'static str,
    pub restart_now: &'static str,
    pub shut_down: &'static str,
    pub shut_down_now: &'static str,
    pub lock: &'static str,
    pub log_out: &'static str,
    pub log_out_now: &'static str,
    pub cancel: &'static str,
    pub hide: &'static str,
    pub hide_others: &'static str,
    pub show_all: &'static str,
    pub quit: &'static str,
    pub window: &'static str,
    pub minimize: &'static str,
    pub zoom: &'static str,
    pub move_resize: &'static str,
    pub tile_left: &'static str,
    pub tile_right: &'static str,
    pub tile_top: &'static str,
    pub tile_bottom: &'static str,
    pub tile_top_left: &'static str,
    pub tile_top_right: &'static str,
    pub tile_bottom_left: &'static str,
    pub tile_bottom_right: &'static str,
    pub center: &'static str,
    pub bring_all: &'static str,
    pub app_windows: &'static str,
    pub desktop: &'static str,
    pub open: &'static str,
    pub keep_in_dock: &'static str,
    pub remove_from_dock: &'static str,
    pub show_in_folder: &'static str,
    pub new_window: &'static str,
    pub trash: &'static str,
    pub empty_trash: &'static str,
    pub downloads: &'static str,
    pub search_placeholder: &'static str,
    pub kind_app: &'static str,
    pub kind_setting: &'static str,
    pub kind_folder: &'static str,
    pub kind_file: &'static str,
    pub kind_calc: &'static str,
    pub kind_web: &'static str,
    pub web_search: &'static str,
    pub copied: &'static str,
    pub no_results: &'static str,
    pub quit_shell: &'static str,
    pub report: &'static str,
    pub check_updates: &'static str,
    pub checking_updates: &'static str,
    pub downloading_update: &'static str,
    pub up_to_date: &'static str,
    pub update_failed: &'static str,
    pub install_update: &'static str,
    pub calc_hint: &'static str,
    pub days: [&'static str; 7],
    pub months: [&'static str; 12],
    pub wifi: &'static str,
    /// Wi-Fi menu section titles: one known network, several.
    pub wifi_known_one: &'static str,
    pub wifi_known: &'static str,
    pub wifi_other_networks: &'static str,
    /// The last row of Other Networks: join a hidden network.
    pub wifi_hidden: &'static str,
    pub wifi_settings: &'static str,
    pub wifi_searching: &'static str,
    pub wifi_none: &'static str,
    pub wifi_no_adapter: &'static str,
    pub wifi_unavailable: &'static str,
    pub wifi_needs_location: &'static str,
    pub wifi_allow_location: &'static str,
    pub bluetooth: &'static str,
    pub on: &'static str,
    pub off: &'static str,
    pub not_connected: &'static str,
    pub not_playing: &'static str,
    pub dark_mode: &'static str,
    pub screenshot: &'static str,
    pub display: &'static str,
    pub sound: &'static str,
    /// The text pill under Control Center (Tahoe's "Edit Controls" spot) that opens Windows Settings.
    pub control_settings: &'static str,
    pub no_notifications: &'static str,
    pub clear_all: &'static str,
    pub now: &'static str,
    pub min_ago: &'static str,
    pub days_full: [&'static str; 7],
    pub months_full: [&'static str; 12],
    /// Weekday letters starting from the first day of the week.
    pub week_letters: [&'static str; 7],
    /// 0 = Sunday, 1 = Monday.
    pub week_start: usize,
}

impl Strings {
    pub const RU: Strings = Strings {
        about: "Об этом компьютере",
        settings: "Системные настройки…",
        store: "Microsoft Store…",
        force_quit: "Завершить принудительно…",
        sleep: "Режим сна",
        restart: "Перезагрузить…",
        restart_now: "Перезагрузить сейчас",
        shut_down: "Выключить…",
        shut_down_now: "Выключить сейчас",
        lock: "Заблокировать экран",
        log_out: "Завершить сеанс…",
        log_out_now: "Завершить сеанс сейчас",
        cancel: "Отменить",
        hide: "Скрыть",
        hide_others: "Скрыть остальные",
        show_all: "Показать все",
        quit: "Завершить",
        window: "Окно",
        minimize: "Свернуть",
        zoom: "Изменить масштаб",
        move_resize: "Переместить и изменить размер",
        tile_left: "Слева",
        tile_right: "Справа",
        tile_top: "Сверху",
        tile_bottom: "Снизу",
        tile_top_left: "Сверху слева",
        tile_top_right: "Сверху справа",
        tile_bottom_left: "Снизу слева",
        tile_bottom_right: "Снизу справа",
        center: "Расположить по центру",
        bring_all: "Все окна — на передний план",
        app_windows: "Окна приложения",
        desktop: "Рабочий стол",
        open: "Открыть",
        keep_in_dock: "Оставить в Dock",
        remove_from_dock: "Удалить из Dock",
        show_in_folder: "Показать в Проводнике",
        new_window: "Новое окно",
        trash: "Корзина",
        empty_trash: "Очистить Корзину",
        downloads: "Загрузки",
        search_placeholder: "Поиск",
        kind_app: "Программа",
        kind_setting: "Параметры",
        kind_folder: "Папка",
        kind_file: "Документ",
        kind_calc: "Калькулятор",
        kind_web: "Интернет",
        web_search: "Искать в интернете",
        copied: "Скопировано",
        no_results: "Нет результатов",
        quit_shell: "Завершить macRust",
        report: "Отчёт для разработчика",
        check_updates: "Проверить обновления…",
        checking_updates: "Проверка обновлений…",
        downloading_update: "Загрузка обновления",
        up_to_date: "Установлена последняя версия",
        update_failed: "Не удалось проверить обновления",
        install_update: "Установить обновление",
        calc_hint: "Enter — скопировать результат",
        days: ["Вс", "Пн", "Вт", "Ср", "Чт", "Пт", "Сб"],
        months: ["янв.", "февр.", "мар.", "апр.", "мая", "июн.", "июл.", "авг.", "сент.", "окт.", "нояб.", "дек."],
        wifi: "Wi‑Fi",
        wifi_known_one: "Известная сеть",
        wifi_known: "Известные сети",
        wifi_other_networks: "Другие сети",
        wifi_hidden: "Другое…",
        wifi_settings: "Настройки Wi‑Fi…",
        wifi_searching: "Поиск сетей…",
        wifi_none: "Сети не найдены",
        wifi_no_adapter: "Нет адаптера Wi‑Fi",
        wifi_unavailable: "Служба Wi‑Fi недоступна",
        wifi_needs_location: "Windows скрывает список сетей",
        wifi_allow_location: "Разрешить доступ к местоположению…",
        bluetooth: "Bluetooth",
        on: "Вкл.",
        off: "Выкл.",
        not_connected: "Не подключено",
        not_playing: "Не воспроизводится",
        dark_mode: "Тёмный режим",
        screenshot: "Снимок экрана",
        display: "Дисплей",
        sound: "Звук",
        control_settings: "Параметры…",
        no_notifications: "Нет уведомлений",
        clear_all: "Очистить",
        now: "сейчас",
        min_ago: "мин назад",
        days_full: ["Воскресенье", "Понедельник", "Вторник", "Среда", "Четверг", "Пятница", "Суббота"],
        months_full: [
            "Январь", "Февраль", "Март", "Апрель", "Май", "Июнь", "Июль", "Август", "Сентябрь", "Октябрь", "Ноябрь", "Декабрь",
        ],
        week_letters: ["П", "В", "С", "Ч", "П", "С", "В"],
        week_start: 1,
    };

    pub const EN: Strings = Strings {
        about: "About This PC",
        settings: "System Settings…",
        store: "Microsoft Store…",
        force_quit: "Force Quit…",
        sleep: "Sleep",
        restart: "Restart…",
        restart_now: "Restart Now",
        shut_down: "Shut Down…",
        shut_down_now: "Shut Down Now",
        lock: "Lock Screen",
        log_out: "Log Out…",
        log_out_now: "Log Out Now",
        cancel: "Cancel",
        hide: "Hide",
        hide_others: "Hide Others",
        show_all: "Show All",
        quit: "Quit",
        window: "Window",
        minimize: "Minimize",
        zoom: "Zoom",
        move_resize: "Move & Resize",
        tile_left: "Left",
        tile_right: "Right",
        tile_top: "Top",
        tile_bottom: "Bottom",
        tile_top_left: "Top Left",
        tile_top_right: "Top Right",
        tile_bottom_left: "Bottom Left",
        tile_bottom_right: "Bottom Right",
        center: "Center",
        bring_all: "Bring All to Front",
        app_windows: "Application Windows",
        desktop: "Desktop",
        open: "Open",
        keep_in_dock: "Keep in Dock",
        remove_from_dock: "Remove from Dock",
        show_in_folder: "Show in Explorer",
        new_window: "New Window",
        trash: "Recycle Bin",
        empty_trash: "Empty Recycle Bin",
        downloads: "Downloads",
        search_placeholder: "Search",
        kind_app: "Application",
        kind_setting: "Settings",
        kind_folder: "Folder",
        kind_file: "Document",
        kind_calc: "Calculator",
        kind_web: "Web",
        web_search: "Search the web for",
        copied: "Copied",
        no_results: "No results",
        quit_shell: "Quit macRust",
        report: "Diagnostic Report",
        check_updates: "Check for Updates…",
        checking_updates: "Checking for Updates…",
        downloading_update: "Downloading Update",
        up_to_date: "macRust Is Up to Date",
        update_failed: "Update Check Failed",
        install_update: "Install Update",
        calc_hint: "Press Enter to copy the result",
        days: ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
        months: ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
        wifi: "Wi‑Fi",
        wifi_known_one: "Known Network",
        wifi_known: "Known Networks",
        wifi_other_networks: "Other Networks",
        wifi_hidden: "Other…",
        wifi_settings: "Wi‑Fi Settings…",
        wifi_searching: "Searching for networks…",
        wifi_none: "No networks found",
        wifi_no_adapter: "No Wi‑Fi adapter",
        wifi_unavailable: "Wi‑Fi service unavailable",
        wifi_needs_location: "Windows hides the network list",
        wifi_allow_location: "Allow Location Access…",
        bluetooth: "Bluetooth",
        on: "On",
        off: "Off",
        not_connected: "Not Connected",
        not_playing: "Not Playing",
        dark_mode: "Dark Mode",
        screenshot: "Screenshot",
        display: "Display",
        sound: "Sound",
        control_settings: "Settings…",
        no_notifications: "No Notifications",
        clear_all: "Clear",
        now: "now",
        min_ago: "min ago",
        days_full: ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"],
        months_full: [
            "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
            "December",
        ],
        week_letters: ["S", "M", "T", "W", "T", "F", "S"],
        week_start: 0,
    };

    /// Age of a notification: «сейчас», «5 мин назад», «3 ч назад», «2 дн. назад».
    pub fn ago(&self, minutes: u64) -> String {
        let ru = self.is_ru();
        match minutes {
            0 => self.now.to_string(),
            m if m < 60 => format!("{m} {}", self.min_ago),
            m if m < 24 * 60 => format!("{} {}", m / 60, if ru { "ч назад" } else { "h ago" }),
            m => format!("{} {}", m / (24 * 60), if ru { "дн. назад" } else { "d ago" }),
        }
    }

    pub fn is_ru(&self) -> bool {
        self.days[0] == "Вс"
    }

    /// «Установить обновление 0.4.0…» / «Install Update 0.4.0…»; without a version just the label and «…».
    pub fn update_label(&self, label: &str, version: &str) -> String {
        if version.is_empty() { format!("{label}…") } else { format!("{label} {version}…") }
    }

    /// «Скрыть «Блокнот»» / «Hide Notepad».
    pub fn with_app(&self, label: &str, app: &str) -> String {
        if app.is_empty() {
            label.to_string()
        } else if self.is_ru() {
            format!("{label} «{app}»")
        } else {
            format!("{label} {app}")
        }
    }

    /// Menu-bar clock as Tahoe writes it: «Сб, 21 нояб.  14:32» /
    /// «Sat Nov 21  14:32». The double space marks the date/time gap, which
    /// the menu bar draws 10.5 pt wide.
    pub fn clock(&self, weekday: usize, day: u32, month: usize, hour: u32, minute: u32) -> String {
        let wd = self.days[weekday % 7];
        let mo = self.months[month.min(11)];
        if !self.is_ru() {
            format!("{wd} {mo} {day}  {hour:02}:{minute:02}")
        } else {
            format!("{wd}, {day} {mo}  {hour:02}:{minute:02}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_matches_tahoe() {
        assert_eq!(Strings::RU.clock(6, 21, 10, 14, 36), "Сб, 21 нояб.  14:36");
        assert_eq!(Strings::EN.clock(6, 21, 10, 14, 36), "Sat Nov 21  14:36");
    }
}
