//! On a disposable Windows desktop, start the candidate in the existing safe
//! shell fixture with Search closed and point MACRUST_SEARCH_TEST_PID at it.
//! cargo test --locked -p macrust --test windows_search -- --ignored --nocapture
//! No shell startup, global input, desktop settings or app launches here.

#![cfg(windows)]

use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, VK_DOWN, VK_ESCAPE, VK_SPACE};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, WM_CHAR, WM_HOTKEY, WM_KEYDOWN,
};
use windows::core::w;

fn wait_for(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for the Search window");
        std::thread::sleep(Duration::from_millis(8));
    }
}

#[test]
#[ignore = "requires an explicitly selected macRust test process in a disposable Windows desktop"]
fn search_hotkey_query_escape_and_reversal() {
    let pid: u32 = std::env::var("MACRUST_SEARCH_TEST_PID").expect("select a disposable test process").parse().unwrap();
    exercise_search(pid);
}

pub fn exercise_search(pid: u32) {
    assert_ne!(pid, 0);
    let bar = unsafe { FindWindowW(w!("macRustSurface"), w!("macRust menu bar")).unwrap() };
    let search = unsafe { FindWindowW(w!("macRustSurface"), w!("macRust search")).unwrap() };
    let check = |hwnd: HWND| {
        let mut owner = 0;
        let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
        assert_eq!(owner, pid, "refusing to interact with an unrelated process");
        thread
    };
    let thread = check(search);
    assert_eq!(thread, check(bar));
    let post = |hwnd, message, value, param| {
        check(hwnd);
        unsafe { PostMessageW(Some(hwnd), message, WPARAM(value), LPARAM(param)).unwrap() };
    };
    let visible = || unsafe { IsWindowVisible(search).as_bool() };
    let focused = || {
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        unsafe {
            GetGUIThreadInfo(thread, &mut info).is_ok() && info.hwndFocus == search && GetForegroundWindow() == search
        }
    };
    let bounds = || {
        let mut r = RECT::default();
        unsafe { GetWindowRect(search, &mut r).unwrap() };
        (r.left, r.top, r.right, r.bottom)
    };
    // Same message as Alt+Space, delivered only to the fixture's menu bar.
    let toggle = || post(bar, WM_HOTKEY, 1, (VK_SPACE.0 as isize) << 16 | MOD_ALT.0 as isize);
    let esc = || post(search, WM_KEYDOWN, VK_ESCAPE.0 as usize, 1);
    assert!(!visible());
    toggle();
    wait_for(|| visible() && focused());
    let rect = bounds();
    for c in "2+2".chars() {
        post(search, WM_CHAR, c as usize, 1);
    }
    post(search, WM_KEYDOWN, VK_DOWN.0 as usize, 1);
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(45));
        toggle();
        std::thread::sleep(Duration::from_millis(28));
        toggle();
        wait_for(|| visible() && focused());
        assert_eq!(bounds(), rect);
    }
    esc(); // Clear the query, not the panel. Never send Enter or click a result.
    std::thread::sleep(Duration::from_millis(550));
    assert!(visible() && focused());
    assert_eq!(bounds(), rect);
    esc();
    wait_for(|| !visible());
    toggle();
    wait_for(|| visible() && focused());
    esc(); // Close during opening.
    wait_for(|| !visible());
}
