#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod apps_logic;
#[cfg(all(test, not(windows)))]
mod config_tests;
#[cfg(any(windows, test))]
mod backdrop_logic;
#[cfg(any(windows, test))]
mod drop_logic;
mod files_logic;
#[cfg(any(windows, test))]
mod fonts_logic;
#[cfg(any(windows, test))]
mod hotcorners_logic;
#[cfg(any(windows, test))]
mod fullscreen_logic;
#[cfg(any(windows, test))]
mod media_dock_logic;
mod icon_logic;
#[cfg(any(windows, test))]
mod mini_logic;
#[cfg(any(windows, test))]
mod monitors_logic;
mod net_logic;
#[cfg(any(windows, test))]
mod switcher_logic;
#[cfg(any(windows, test))]
mod settings_logic;
mod wifi_logic;
mod update_logic;
#[cfg(any(windows, test))]
mod workarea_logic;
#[cfg(any(windows, test))]
mod zip_logic;
#[cfg(windows)]
mod win;

fn main() {
    #[cfg(windows)]
    win::run();
    #[cfg(not(windows))]
    eprintln!(
        "macRust is a Windows 10/11 shell. To look at the UI on this system, run:\n  cargo run --release -p macrust-ui --example preview -- out"
    );
}
