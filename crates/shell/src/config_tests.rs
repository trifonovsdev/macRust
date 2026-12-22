//! The settings file as config.rs reads and writes it, checked against the
//! rows of the Settings window. config.rs is otherwise built only on Windows;
//! it needs nothing from there but the data folder.

use std::sync::{Mutex, MutexGuard};

use macrust_ui::settings::{Control, PAGES, Values, groups};
use macrust_ui::strings::SettingsStrings;

mod util {
    use std::path::PathBuf;

    pub fn data_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("macrust-config-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }
}

#[allow(dead_code)]
#[path = "win/config.rs"]
mod config;

/// One file, so one test at a time.
fn fresh(text: Option<&str>) -> MutexGuard<'static, ()> {
    static FILE: Mutex<()> = Mutex::new(());
    let guard = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_file(path());
    if let Some(t) = text {
        std::fs::write(path(), t).expect("write");
    }
    guard
}

fn path() -> std::path::PathBuf {
    util::data_dir().join("settings.txt")
}

fn read() -> String {
    std::fs::read_to_string(path()).expect("read")
}

fn values() -> Values {
    Values::parse(&config::render(&config::load_settings()))
}

#[test]
fn every_row_writes_a_key_that_config_reads_back() {
    let _file = fresh(None);
    let mut seen = std::collections::BTreeSet::new();
    for page in PAGES {
        let rows = groups(page, &values(), &SettingsStrings::EN, "0").into_iter().flat_map(|g| g.rows);
        for row in rows {
            let Some(key) = row.key else { continue };
            seen.insert(key);
            assert!(!values().get(key).is_empty(), "{key} is not a key of config.rs");
            let choices: Vec<String> = match &row.control {
                Control::Switch => vec!["false".into(), "true".into()],
                Control::Segmented(o) | Control::Popup(o) => o.iter().map(|c| c.0.to_string()).collect(),
                Control::Slider { min, max } => vec![format!("{min}"), format!("{max}")],
                Control::Button(_) | Control::Info(_) => panic!("{key} has no value to choose"),
            };
            for choice in choices {
                assert!(config::set_value(key, &choice));
                assert_eq!(values().get(key), choice, "{key}");
            }
        }
    }
    // And no preference is left without a row. `version` is bookkeeping,
    // `minimize_effect` is a legacy token nothing reads.
    for line in config::render(&config::Settings::default()).lines().filter(|l| !l.starts_with('#')) {
        let key = line.split(" = ").next().unwrap_or_default();
        assert!(
            seen.contains(key) || matches!(key, "version" | "minimize_effect"),
            "add a row for {key} in crates/ui/src/settings.rs"
        );
    }
}

#[test]
fn a_change_keeps_comments_and_unknown_keys() {
    let text = "# mine\r\nversion = 8\r\nfuture_key = 3\r\nbanners=yes\r\n";
    let _file = fresh(Some(text));
    assert!(config::set_value("banners", "false"));
    assert_eq!(read(), "# mine\r\nversion = 8\r\nfuture_key = 3\r\nbanners = false\r\n");
}

#[test]
fn an_old_file_is_migrated_before_the_change() {
    // Version 1 would turn magnification back on; the choice made now stays.
    let _file = fresh(Some("magnification = true\n"));
    assert!(config::set_value("magnification", "false"));
    assert!(!config::load_settings().magnify);
}

#[test]
fn two_writers_keep_each_others_change() {
    let _file = fresh(None);
    config::load_settings();
    let writers = ["banners", "tray_icons", "volume_hud"].map(|key| {
        std::thread::spawn(move || {
            for i in 0..40 {
                assert!(config::set_value(key, if i % 2 == 0 { "true" } else { "false" }));
            }
        })
    });
    for w in writers {
        w.join().expect("writer");
    }
    let s = config::load_settings();
    assert!(!s.banners && !s.tray_icons && !s.volume_hud);
}
