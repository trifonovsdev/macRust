//! Own-window stand-in for hosted native regression only. Not Telegram.

// The real native viewer is a GUI process. Do not start a console-subsystem
// process that can introduce a distinct activation on this hosted desktop.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::ffi::c_void;
type Hwnd = isize;
type Instance = isize;

#[repr(C)]
struct Class {
    size: u32, style: u32,
    proc: Option<unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize>,
    cls_extra: i32, win_extra: i32, instance: Instance,
    icon: isize, cursor: isize, brush: isize,
    menu: *const u16, name: *const u16, icon_small: isize,
}
#[repr(C)]
#[derive(Default)]
struct Message { window: Hwnd, kind: u32, w: usize, l: isize, time: u32, x: i32, y: i32, private: u32 }

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassExW(wc: *const Class) -> u16;
    fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32,
        w: i32, h: i32, parent: Hwnd, menu: isize, instance: Instance, param: *const c_void) -> Hwnd;
    fn DefWindowProcW(h: Hwnd, msg: u32, w: usize, l: isize) -> isize;
    fn PostQuitMessage(exit: i32);
    fn GetMessageW(msg: *mut Message, h: Hwnd, min: u32, max: u32) -> i32;
    fn DispatchMessageW(msg: *const Message) -> isize;
    fn ShowWindow(h: Hwnd, how: i32) -> i32;
    fn SetForegroundWindow(h: Hwnd) -> i32;
    fn SetProcessDpiAwarenessContext(ctx: isize) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Instance;
}

unsafe extern "system" fn wnd_proc(h: Hwnd, msg: u32, w: usize, l: isize) -> isize {
    unsafe {
        if msg == 0x0002 { PostQuitMessage(0); 0 } // WM_DESTROY
        else { DefWindowProcW(h, msg, w, l) }
    }
}

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

fn main() {
    fn env_is(k: &str, value: &str) -> bool { std::env::var(k).is_ok_and(|s| s == value) }
    assert!(env_is("GITHUB_ACTIONS", "true") && env_is("RUNNER_ENVIRONMENT", "github-hosted")
        && env_is("RUNNER_OS", "Windows") && env_is("RUNNER_ARCH", "X64"));
    let root = std::fs::canonicalize(std::env::var_os("RUNNER_TEMP").unwrap()).unwrap();
    let exe = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
    assert!(exe.starts_with(&root) && exe.file_name().unwrap() == "Telegram.exe");
    let title = wide(match std::env::args().nth(1).as_deref() {
        Some("viewer") => "Media viewer",
        Some("plain") => "Other fullscreen fixture",
        _ => panic!("select a synthetic mode"),
    });
    let class = wide("Qt683QWindowOwnDCIcon");
    unsafe {
        let _ = SetProcessDpiAwarenessContext(-4); // this child only, physical geometry
        let instance = GetModuleHandleW(core::ptr::null());
        assert_ne!(instance, 0);
        let wc = Class {
            size: size_of::<Class>() as u32, style: 0, proc: Some(wnd_proc), cls_extra: 0,
            win_extra: 0, instance, icon: 0, cursor: 0, brush: 6, // COLOR_WINDOW + 1
            menu: core::ptr::null(), name: class.as_ptr(), icon_small: 0,
        };
        assert_ne!(RegisterClassExW(&wc), 0);
        let h = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0x80000000, 0, 0,
            GetSystemMetrics(0), GetSystemMetrics(1), 0, 0, instance, core::ptr::null()); // WS_POPUP
        assert_ne!(h, 0);
        let _ = ShowWindow(h, 5); // SW_SHOW, ask for normal activation in our fixture
        let _ = SetForegroundWindow(h);
        let mut msg = Message::default();
        loop {
            let result = GetMessageW(&mut msg, 0, 0, 0);
            assert!(result >= 0);
            if result == 0 { break; }
            DispatchMessageW(&msg);
        }
    }
}
