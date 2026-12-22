//! Operations on other apps' windows. All asynchronous: a hung app must not
//! freeze the shell.

use macrust_ui::WinRect;
use macrust_ui::appmenu::{Keys, vk};

use crate::fullscreen_logic::{self, Cover, CoverKind};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect, MonitorFromWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC,
    MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GW_OWNER, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, HWND_TOP,
    IsIconic, IsWindowVisible, IsZoomed, PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SWP_ASYNCWINDOWPOS, SetForegroundWindow, SetWindowPos, ShowWindowAsync, WM_CLOSE,
    WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_THICKFRAME,
};

pub fn activate(h: HWND) {
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
    }
    front(h);
}

/// Gives `h` the foreground.
pub fn front(h: HWND) {
    unsafe {
        if !SetForegroundWindow(h).as_bool() {
            // A synthetic Alt press satisfies the foreground lock rules.
            let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_MENU, dwFlags: flags, ..Default::default() } },
            };
            SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
            let _ = SetForegroundWindow(h);
        }
    }
}

pub fn is_minimized(h: HWND) -> bool {
    unsafe { IsIconic(h).as_bool() }
}

pub fn is_maximized(h: HWND) -> bool {
    unsafe { IsZoomed(h).as_bool() }
}

pub fn minimize(h: HWND) {
    unsafe {
        let _ = ShowWindowAsync(h, SW_MINIMIZE);
    }
}

/// What the title bar's button does. Electron keeps a snapped window snapped
/// only this way: it handles the command itself.
pub fn minimize_by_title(h: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongPtrW, SC_MINIMIZE, WM_SYSCOMMAND, WS_MINIMIZEBOX};
    let has = unsafe { GetWindowLongPtrW(h, GWL_STYLE) } & WS_MINIMIZEBOX.0 as isize != 0;
    if !has || unsafe { PostMessageW(Some(h), WM_SYSCOMMAND, WPARAM(SC_MINIMIZE as usize), LPARAM(0)) }.is_err() {
        minimize(h);
    }
}

/// The whole window, invisible borders included.
pub fn window_rect(h: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(h, &mut r) }.ok().map(|()| r)
}

/// Moves the whole window onto `r`.
pub fn put(h: HWND, r: RECT) {
    unsafe {
        let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }
}

pub fn restore(h: HWND) {
    unsafe {
        let _ = ShowWindowAsync(h, SW_RESTORE);
    }
}

pub fn toggle_zoom(h: HWND) {
    unsafe {
        let _ = ShowWindowAsync(h, if IsZoomed(h).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
    }
}

pub fn close(h: HWND) {
    unsafe {
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn raise(h: HWND) {
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOSIZE | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }
}

fn work_area(h: HWND) -> RECT {
    unsafe {
        let mon = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        mi.rcWork
    }
}

/// Invisible resize borders: window rect minus the visible frame, per side.
pub fn borders(h: HWND) -> (i32, i32, i32, i32) {
    unsafe {
        let mut wr = RECT::default();
        let mut fr = RECT::default();
        if GetWindowRect(h, &mut wr).is_err()
            || DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut fr as *mut RECT as *mut _, size_of::<RECT>() as u32)
                .is_err()
        {
            return (0, 0, 0, 0);
        }
        (fr.left - wr.left, fr.top - wr.top, wr.right - fr.right, wr.bottom - fr.bottom)
    }
}

/// Whether screen `x, y` is on the minimize button Windows draws in the title
/// bar of `h`; None when the app draws its own. WM_NCHITTEST does not tell:
/// asked from outside, DefWindowProc answers for the narrower buttons of the
/// classic frame (measured: HTCAPTION over the drawn button).
pub fn on_minimize_button(h: HWND, x: i32, y: i32) -> Option<bool> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::{Dwm::DWMWA_CAPTION_BUTTON_BOUNDS, Gdi::ClientToScreen};
    use windows::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_EX_LAYOUTRTL, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU};
    let (style, ex) = unsafe { (GetWindowLongPtrW(h, GWL_STYLE) as u32, GetWindowLongPtrW(h, GWL_EXSTYLE) as u32) };
    let has = |s: u32| style & s == s;
    if !has(WS_CAPTION.0 | WS_SYSMENU.0) || ex & WS_EX_LAYOUTRTL.0 != 0 {
        return None;
    }
    let (mut wr, mut b, mut client) = (RECT::default(), RECT::default(), POINT::default());
    unsafe {
        GetWindowRect(h, &mut wr).ok()?;
        DwmGetWindowAttribute(h, DWMWA_CAPTION_BUTTON_BOUNDS, &mut b as *mut RECT as *mut _, size_of::<RECT>() as u32).ok()?;
        if !ClientToScreen(h, &mut client).as_bool() {
            return None;
        }
    }
    // An app that draws its own title bar has its client area up there.
    if b.right - b.left < 3 || b.bottom <= b.top || client.y - wr.top < b.bottom - 2 {
        return None;
    }
    // Both boxes are drawn when the window has either; without them only Close.
    let drawn = has(WS_MINIMIZEBOX.0) || has(WS_MAXIMIZEBOX.0);
    let left = wr.left + b.left;
    let on = x >= left && x < left + (b.right - b.left) / 3 && y >= wr.top && y < wr.top + b.bottom;
    Some(drawn && has(WS_MINIMIZEBOX.0) && on)
}

/// Places the visible frame of `h` exactly on `r`.
fn place(h: HWND, r: RECT) {
    unsafe {
        if IsZoomed(h).as_bool() || IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        let (l, t, rr, b) = borders(h);
        let _ = SetWindowPos(
            h,
            None,
            r.left - l,
            r.top - t,
            (r.right - r.left) + l + rr,
            (r.bottom - r.top) + t + b,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );
    }
}

/// Left, right, top and bottom half, then the quarters from the top left.
pub fn tile(h: HWND, part: u32) {
    let wa = work_area(h);
    let (mx, my) = ((wa.left + wa.right) / 2, (wa.top + wa.bottom) / 2);
    place(h, match part {
        0 => RECT { right: mx, ..wa },
        1 => RECT { left: mx, ..wa },
        2 => RECT { bottom: my, ..wa },
        3 => RECT { top: my, ..wa },
        4 => RECT { right: mx, bottom: my, ..wa },
        5 => RECT { left: mx, bottom: my, ..wa },
        6 => RECT { right: mx, top: my, ..wa },
        _ => RECT { left: mx, top: my, ..wa },
    });
}

/// Types a shortcut into the active window.
pub fn send_keys(k: Keys) {
    let key = |vk: u16, up: bool| {
        // Without the flag the arrows and Delete are those of the numeric pad.
        let extended = matches!(vk, vk::LEFT..=vk::DOWN | vk::DELETE);
        let mut flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, ..Default::default() } },
        }
    };
    let mods: Vec<u16> =
        [(k.ctrl, VK_CONTROL), (k.alt, VK_MENU), (k.shift, VK_SHIFT)].into_iter().filter(|m| m.0).map(|m| m.1.0).collect();
    let down = mods.iter().map(|&m| key(m, false)).chain([key(k.vk, false), key(k.vk, true)]);
    let inputs: Vec<INPUT> = down.chain(mods.iter().rev().map(|&m| key(m, true))).collect();
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

pub fn center(h: HWND) {
    let wa = work_area(h);
    let mut wr = RECT::default();
    unsafe {
        if IsZoomed(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        if GetWindowRect(h, &mut wr).is_err() {
            return;
        }
        let (w, ht) = (wr.right - wr.left, wr.bottom - wr.top);
        let x = (wa.left + wa.right - w) / 2;
        let y = (wa.top + wa.bottom - ht) / 2;
        let _ = SetWindowPos(h, None, x, y.max(wa.top), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }
}

/// The visible frame of `h` on screen (DWM extended frame bounds).
pub fn frame_rect(h: HWND) -> Option<macrust_ui::WinRect> {
    let mut fr = RECT::default();
    unsafe {
        DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut fr as *mut RECT as *mut _, size_of::<RECT>() as u32).ok()?;
    }
    let r = macrust_ui::WinRect { x: fr.left, y: fr.top, w: fr.right - fr.left, h: fr.bottom - fr.top };
    (r.w > 0 && r.h > 0).then_some(r)
}

/// Where the visible frame of a minimized window was, which is also where a
/// restore puts it back, and whether it was maximized. `borders` are the
/// window's invisible resize borders when known.
pub fn restore_frame(h: HWND, borders: Option<(i32, i32, i32, i32)>) -> Option<(macrust_ui::WinRect, bool)> {
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, GetWindowPlacement, SM_CXPADDEDBORDER, SM_CXSIZEFRAME, WINDOWPLACEMENT,
        WPF_RESTORETOMAXIMIZED, WS_EX_TOOLWINDOW, WS_THICKFRAME,
    };
    let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe { GetWindowPlacement(h, &mut wp).ok()? };
    let mon = unsafe {
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // For a minimized window this is the monitor it was on before.
        let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
        mi
    };
    let rect = |r: RECT| macrust_ui::WinRect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top };
    if (wp.flags & WPF_RESTORETOMAXIMIZED).0 != 0 {
        // A maximized frame fills the work area exactly.
        return Some((rect(mon.rcWork), true));
    }
    let mut r = wp.rcNormalPosition;
    let ex = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) };
    if ex & WS_EX_TOOLWINDOW.0 as isize == 0 {
        // Workspace coordinates: relative to the work area, not the monitor.
        let (dx, dy) = (mon.rcWork.left - mon.rcMonitor.left, mon.rcWork.top - mon.rcMonitor.top);
        r = RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy };
    }
    let (l, t, rr, b) = borders.unwrap_or_else(|| unsafe {
        if GetWindowLongPtrW(h, GWL_STYLE) & WS_THICKFRAME.0 as isize == 0 {
            return (0, 0, 0, 0);
        }
        // The resize frame minus the 1 px border DWM draws visibly.
        let dpi = GetDpiForWindow(h).max(96);
        let f = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) - 1;
        (f, 0, f, f)
    });
    let r = RECT { left: r.left + l, top: r.top + t, right: r.right - rr, bottom: r.bottom - b };
    (r.right > r.left && r.bottom > r.top).then(|| (rect(r), false))
}

/// Recheck the live foreground and the monitor where the Dock is placed.
/// The monitor is selected from the intended Dock rect, including while its
/// HWND is hidden, not from Explorer's global ABN_FULLSCREENAPP state.
pub fn foreground_fullscreen(own_pid: u32, dock: WinRect, keep_owner: bool) -> FullscreenObservation {
    let pick = unsafe { MonitorFromRect(&screen_rect(dock), MONITOR_DEFAULTTONULL) };
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !unsafe { GetMonitorInfoW(pick, &mut mi) }.as_bool() {
        return FullscreenObservation::default();
    }
    let display = as_win_rect(mi.rcMonitor);
    let active = unsafe { GetForegroundWindow() };
    let direct = fullscreen_window(active, display, own_pid);
    let media_viewer = direct.filter(|c| is_telegram_viewer(active, c.window.1)).map(|c| c.window);
    let cover = direct.or_else(|| {
        // Keep a currently hidden Dock behind a fullscreen player when its
        // small owned tool takes focus on the same display. A tool cannot
        // start a hide solely because of its owner.
        if !keep_owner || active.is_invalid()
            || unsafe { MonitorFromWindow(active, MONITOR_DEFAULTTONULL) } != pick
            || cover_style(active) != CoverKind::OwnedTool
        {
            return None;
        }
        let owner = unsafe { GetWindow(active, GW_OWNER) }.ok()?;
        fullscreen_window(owner, display, own_pid)
    });
    if unsafe { GetForegroundWindow() } == active {
        FullscreenObservation { cover, media_viewer }
    } else {
        FullscreenObservation::default()
    }
}

/// The window that covered `display` still does, whatever is in front now.
pub fn still_covers(window: WindowIdentity, display: WinRect, own_pid: u32) -> bool {
    let h = super::util::hwnd_from_isize(window.0);
    fullscreen_window(h, display, own_pid).is_some_and(|c| c.window == window)
}

#[derive(Default)]
pub struct FullscreenObservation {
    pub cover: Option<Cover<WindowIdentity>>,
    pub media_viewer: Option<WindowIdentity>,
}

fn is_telegram_viewer(h: HWND, pid: u32) -> bool {
    use super::tracker;
    use crate::media_dock_logic as identity;
    // Do not request window text until the known native class and process
    // are established; nothing about the path or title is retained or logged.
    identity::qt_viewer_class(&tracker::class_name(h))
        && tracker::process_image(pid).as_deref().is_some_and(identity::telegram_image)
        && identity::viewer_title(&tracker::title(h))
}

pub type WindowIdentity = (isize, u32);

fn screen_rect(r: WinRect) -> RECT {
    RECT { left: r.x, top: r.y, right: r.x.saturating_add(r.w), bottom: r.y.saturating_add(r.h) }
}

fn as_win_rect(r: RECT) -> WinRect {
    WinRect { x: r.left, y: r.top, w: r.right.saturating_sub(r.left), h: r.bottom.saturating_sub(r.top) }
}

fn has_flag(style: isize, mask: u32) -> bool {
    style & mask as isize == mask as isize
}

fn cover_style(h: HWND) -> CoverKind {
    let ex = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) };
    let owned = unsafe { GetWindow(h, GW_OWNER) }.is_ok();
    CoverKind::from_style(owned, has_flag(ex, WS_EX_TOOLWINDOW.0), has_flag(ex, WS_EX_APPWINDOW.0))
}

fn fullscreen_window(h: HWND, display: WinRect, own_pid: u32) -> Option<Cover<WindowIdentity>> {
    if h.is_invalid() || !unsafe { IsWindowVisible(h) }.as_bool() || is_minimized(h) {
        return None;
    }
    let pid = super::tracker::window_pid(h);
    if pid == 0 || pid == own_pid || super::files::owns_window(h) {
        return None;
    }
    if super::tracker::is_system_cover(&super::tracker::class_name(h)) {
        return None;
    }
    let mut cloaked = 0u32;
    if unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), size_of::<u32>() as u32) }.is_ok() && cloaked != 0 {
        return None;
    }
    let ex = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) };
    if has_flag(ex, WS_EX_NOACTIVATE.0) && !has_flag(ex, WS_EX_APPWINDOW.0) {
        return None;
    }
    let style = unsafe { GetWindowLongPtrW(h, GWL_STYLE) };
    let captioned = has_flag(style, WS_CAPTION.0);
    let frame = frame_rect(h).or_else(|| {
        // GetWindowRect may include resize borders. An actually frameless
        // window can use it when the compositor can't return its bounds.
        if captioned || has_flag(style, WS_THICKFRAME.0) {
            return None;
        }
        let mut r = RECT::default();
        unsafe { GetWindowRect(h, &mut r) }.ok()?;
        Some(as_win_rect(r))
    })?;
    if !fullscreen_logic::covers_monitor(frame, display, captioned && is_maximized(h)) {
        return None;
    }
    Some(Cover { window: (h.0 as isize, pid), kind: cover_style(h) })
}

#[cfg(test)]
mod fullscreen_native {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{LRESULT, POINT};
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, SW_HIDE, SW_SHOWMINNOACTIVE,
        SW_SHOWNOACTIVATE, ShowWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW, WS_POPUP, WNDCLASSEXW,
    };
    use windows::core::{PCWSTR, w};

    #[test]
    #[ignore = "synthetic HWNDs only on a disposable GitHub-hosted Windows desktop"]
    fn detect_real_bounds_of_windowed_viewer_owned_tool_and_borderless_video() {
        assert!(std::env::var("GITHUB_ACTIONS").is_ok_and(|s| s == "true")
            && std::env::var("RUNNER_ENVIRONMENT").is_ok_and(|s| s == "github-hosted")
            && std::env::var("RUNNER_OS").is_ok_and(|s| s == "Windows")
            && std::env::var("RUNNER_ARCH").is_ok_and(|s| s == "X64"));

        // The helper never activates its windows and never starts macRust.
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }
        unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            unsafe { DefWindowProcW(h, m, w, l) }
        }
        let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let win_class = w!("macRust.FullscreenFixture");
        let instance = unsafe { GetModuleHandleW(PCWSTR::null()) }.unwrap();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc),
            hInstance: instance.into(), lpszClassName: win_class, ..Default::default()
        };
        assert_ne!(unsafe { RegisterClassExW(&wc) }, 0);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        assert!(unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool());
        let display = as_win_rect(info.rcMonitor);
        let bordered = WinRect { y: display.y + 32, h: display.h - 42, ..display };
        let create = |rect: WinRect, style, extra, owner| Window(unsafe {
            CreateWindowExW(extra, win_class, w!("synthetic fullscreen input"), style,
                rect.x, rect.y, rect.w, rect.h, owner, None, Some(instance.into()), None).unwrap()
        });
        let owner = create(bordered, WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE(0), None);
        let video = create(display, WS_POPUP, WINDOW_EX_STYLE(0), Some(owner.0));
        let tool = create(display, WS_POPUP, WS_EX_TOOLWINDOW, Some(owner.0));
        let no_activate = create(display, WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, Some(owner.0));
        assert!(fullscreen_window(video.0, display, 0).is_none());
        let show = |h| { let _ = unsafe { ShowWindow(h, SW_SHOWNOACTIVATE) }; };
        show(owner.0);
        show(video.0);
        show(tool.0);
        show(no_activate.0);
        let kind = |h, expected| {
            let until = Instant::now() + Duration::from_secs(3);
            while Instant::now() < until {
                if fullscreen_window(h, display, 0).is_some_and(|c| c.kind == expected) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            panic!("expected fullscreen kind {expected:?}; actual frame {:?}", frame_rect(h));
        };
        kind(video.0, CoverKind::App); // regular owned fullscreen still works
        kind(tool.0, CoverKind::OwnedTool);
        assert!(fullscreen_window(owner.0, display, 0).is_none());
        assert!(fullscreen_window(no_activate.0, display, 0).is_none());
        assert!(fullscreen_window(video.0, display, std::process::id()).is_none());
        assert!(fullscreen_window(video.0, WinRect { x: display.x - display.w, ..display }, 0).is_none());
        let _ = unsafe { ShowWindow(video.0, SW_SHOWMINNOACTIVE) };
        assert!(is_minimized(video.0));
        assert!(fullscreen_window(video.0, display, 0).is_none());
        let _ = unsafe { ShowWindow(tool.0, SW_HIDE) };
        assert!(fullscreen_window(tool.0, display, 0).is_none());
    }
}
