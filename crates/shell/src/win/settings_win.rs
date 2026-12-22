//! The Settings window's process: `macrust.exe --settings`. One per user; a
//! second launch brings the first forward. It only edits settings.txt; the
//! shell and the Finder hear of a change through a broadcast message and
//! re-read the file.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Instant;

use macrust_ui::settings::{Command, Event, MIN_H, MIN_W, SettingsWindow, Values, WINDOW_H, WINDOW_W};
use macrust_ui::strings::{SettingsStrings, Strings};
use macrust_ui::text::Text;
use macrust_ui::theme::Theme;
use macrust_ui::tiny_skia::Pixmap;
use macrust_ui::{Ctx, Key, Mods};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, DIB_RGB_COLORS, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromWindow, PAINTSTRUCT, ScreenToClient, SetDIBitsToDevice,
};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand, PKEY_AppUserModel_RelaunchDisplayNameResource,
    PKEY_AppUserModel_RelaunchIconResource,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{SHStrDupW, SetCurrentProcessExplicitAppUserModelID};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
    GetClientRect, GetMessageW, HTCAPTION, HTCLIENT, HTMAXBUTTON, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_BROADCAST, IDC_ARROW, IsIconic,
    IsZoomed, KillTimer, LoadCursorW, LoadIconW, MINMAXINFO, MSG, NCCALCSIZE_PARAMS, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SM_CXPADDEDBORDER, SM_CYFRAME, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNORMAL, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WM_ACTIVATE,
    WM_CAPTURECHANGED, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP,
    WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_PAINT, WM_SETTINGCHANGE, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::config;
use super::fonts;
use super::system;
use super::util::{data_dir, log};

const CLASS: PCWSTR = w!("macRust.Settings");
const AUMID: &str = "macRust.Settings";
/// In Win32_UI_Controls, a feature we do not otherwise need.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The pop-up menu's fade and flash.
const TIMER_ANIM: usize = 1;

/// The "settings.txt changed" message, the same number in every process.
pub fn changed_message() -> u32 {
    static MSG: OnceLock<u32> = OnceLock::new();
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("macRust.SettingsChanged")) })
}

/// Tells the shell, the Finder and Settings to re-read settings.txt.
pub fn notify() {
    let msg = changed_message();
    if msg != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND_BROADCAST), msg, WPARAM(0), LPARAM(0));
        }
    }
}

fn bring_forward() -> bool {
    let Ok(h) = (unsafe { FindWindowW(CLASS, PCWSTR::null()) }) else { return false };
    if h.is_invalid() {
        return false;
    }
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
    }
    true
}

/// Opens the window from the shell or the Finder, or brings it forward.
pub fn open() {
    if bring_forward() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    if let Err(e) = std::process::Command::new(exe).arg("--settings").spawn() {
        log(format!("settings: could not start: {}", e.kind()));
    }
}

// ---------------------------------------------------------------------------
// Writing, off the UI thread

/// Changes sent to the writer and not yet in the file.
static PENDING: AtomicUsize = AtomicUsize::new(0);

type Change = (&'static str, String);

fn start_writer() -> (Sender<Change>, Option<std::thread::JoinHandle<()>>) {
    let (tx, rx) = channel::<Change>();
    let thread = std::thread::Builder::new().name("settings-save".into()).spawn(move || {
        while let Ok(first) = rx.recv() {
            // A dragged slider sends many values: write the last one per key.
            std::thread::sleep(std::time::Duration::from_millis(40));
            let mut last = BTreeMap::new();
            let mut taken = 0;
            for (key, value) in std::iter::once(first).chain(rx.try_iter()) {
                taken += 1;
                last.insert(key, value);
            }
            for (key, value) in last {
                if !config::set_value(key, &value) {
                    log(format!("settings: {key} was not saved"));
                }
            }
            PENDING.fetch_sub(taken, Ordering::SeqCst);
            notify();
        }
    });
    (tx, thread.ok())
}

// ---------------------------------------------------------------------------
// The window

struct Host {
    ui: SettingsWindow,
    ctx: Ctx,
    pm: Pixmap,
    bgra: Vec<u32>,
    writer: Sender<Change>,
    last_tick: Instant,
    timer: bool,
    zoom_down: bool,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

/// Runs `f` on the window's state; None when a re-entrant message finds it busy.
fn with<R>(f: impl FnOnce(&mut Host) -> R) -> Option<R> {
    HOST.with(|h| h.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn values() -> Values {
    Values::parse(&config::render(&config::load_settings()))
}

fn dark_wanted(values: &Values) -> bool {
    match values.get("appearance") {
        "dark" => true,
        "light" => false,
        _ => system::system_dark(),
    }
}

fn scale_of(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

fn frame_y(hwnd: HWND) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    unsafe { GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) }
}

fn set_dark(hwnd: HWND, dark: bool) {
    let v: i32 = dark as i32;
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &v as *const _ as *const _, 4);
    }
}

fn point(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xffff) as u16 as i16 as f32, ((lp.0 >> 16) & 0xffff) as u16 as i16 as f32)
}

fn screen_to_client(hwnd: HWND, lp: LPARAM) -> (f32, f32) {
    let (x, y) = point(lp);
    let mut p = POINT { x: x as i32, y: y as i32 };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut p);
    }
    (p.x as f32, p.y as f32)
}

/// Re-reads the file and the theme.
fn reload(hwnd: HWND) {
    // Our own unwritten changes are newer than the file.
    if PENDING.load(Ordering::SeqCst) == 0 && config::readable() {
        let fresh = values();
        with(|h| h.ui.set_values(fresh));
    }
    let dark = with(|h| {
        let dark = dark_wanted(&h.ui.values);
        h.ui.dirty |= h.ctx.theme.dark != dark;
        h.ctx.theme = Theme { dark };
        dark
    });
    if let Some(dark) = dark {
        set_dark(hwnd, dark);
    }
}

/// After input: hands changes to the writer, acts on window buttons, asks for
/// a repaint and keeps the animation timer. Win32 calls that send messages
/// back are made with the state released.
fn pump(hwnd: HWND) {
    let Some((events, dirty, animate, timer)) = with(|h| {
        let events = std::mem::take(&mut h.ui.events);
        for e in &events {
            if let Event::Change { key, value } = e {
                PENDING.fetch_add(1, Ordering::SeqCst);
                if h.writer.send((key, value.clone())).is_err() {
                    PENDING.fetch_sub(1, Ordering::SeqCst);
                }
                if *key == "appearance" {
                    h.ctx.theme = Theme { dark: dark_wanted(&h.ui.values) };
                }
            }
        }
        let animate = h.ui.animating();
        let timer = std::mem::replace(&mut h.timer, animate);
        if animate && !timer {
            h.last_tick = Instant::now();
        }
        (events, h.ui.dirty, animate, timer)
    }) else {
        return;
    };
    unsafe {
        if dirty {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        if animate && !timer {
            SetTimer(Some(hwnd), TIMER_ANIM, 15, None);
        } else if timer && !animate {
            let _ = KillTimer(Some(hwnd), TIMER_ANIM);
        }
    }
    for e in events {
        match e {
            Event::Change { key: "appearance", .. } => {
                if let Some(dark) = with(|h| h.ctx.theme.dark) {
                    set_dark(hwnd, dark);
                }
            }
            Event::Change { .. } => {}
            Event::Run(Command::WindowsSettings) => system::open("ms-settings:"),
            Event::Run(Command::SettingsFile) => system::open(&data_dir().join("settings.txt").display().to_string()),
            Event::Close => unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            Event::Minimize => unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            },
            Event::Zoom => unsafe {
                let _ = ShowWindow(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
            },
        }
    }
}

fn paint(hwnd: HWND) {
    let painted = with(|h| {
        let (w, height) = (h.pm.width(), h.pm.height());
        if h.ui.dirty {
            h.ui.draw(&mut h.pm, &h.ctx);
            // tiny-skia is RGBA, GDI wants BGRA; the window is opaque.
            for (d, s) in h.bgra.iter_mut().zip(h.pm.data().chunks_exact(4)) {
                *d = 0xFF00_0000 | (s[0] as u32) << 16 | (s[1] as u32) << 8 | s[2] as u32;
            }
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            SetDIBitsToDevice(hdc, 0, 0, w, height, 0, 0, 0, height, h.bgra.as_ptr() as *const _, &bmi, DIB_RGB_COLORS);
            let _ = EndPaint(hwnd, &ps);
        }
    });
    // Never leave WM_PAINT unanswered: Windows would send it again at once.
    if painted.is_none() {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
        }
    }
}

fn resize(hwnd: HWND) {
    let mut rc = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_err() || rc.right <= 0 || rc.bottom <= 0 {
        return;
    }
    let scale = scale_of(hwnd);
    with(|h| {
        let (w, height) = (rc.right as u32, rc.bottom as u32);
        if (h.pm.width(), h.pm.height()) != (w, height) {
            let Some(pm) = Pixmap::new(w, height) else { return };
            h.bgra.resize((w * height) as usize, 0);
            h.pm = pm;
        }
        h.ui.resize(w as f32, height as f32, scale);
    });
}

fn key_down(vk: u16) -> bool {
    unsafe { GetKeyState(vk as i32) < 0 }
}

/// True if the key was used.
fn on_key(hwnd: HWND, vk: u32) -> bool {
    let mods = Mods { ctrl: key_down(VK_CONTROL.0), shift: key_down(VK_SHIFT.0), alt: key_down(VK_MENU.0) };
    let key = match vk {
        0x25 => Key::Left,
        0x26 => Key::Up,
        0x27 => Key::Right,
        0x28 => Key::Down,
        0x09 => Key::Tab,
        // Space acts like Enter.
        0x0D | 0x20 if !mods.alt => Key::Enter,
        0x1B => Key::Escape,
        // Ctrl+W
        0x57 if mods.ctrl => {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return true;
        }
        _ => return false,
    };
    // Alt+Space and Alt+Tab belong to the system.
    if mods.alt && !matches!(key, Key::Left | Key::Right) {
        return false;
    }
    with(|h| h.ui.key(key, mods, &h.ctx));
    pump(hwnd);
    true
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == changed_message() && msg != 0 {
        reload(hwnd);
        pump(hwnd);
        return LRESULT(0);
    }
    let default = || unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        fonts::WM_APP_FONTS => {
            if with(|h| {
                let got = fonts::apply(&mut h.ctx.text);
                h.ui.dirty |= got;
                got
            }) == Some(true)
            {
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            LRESULT(0)
        }
        WM_NCCALCSIZE if wp.0 != 0 => {
            // As the Finder: keep the side and bottom frames, take the caption.
            let p = unsafe { &mut *(lp.0 as *mut NCCALCSIZE_PARAMS) };
            let top = p.rgrc[0].top;
            let r = default();
            p.rgrc[0].top = top;
            if unsafe { IsZoomed(hwnd) }.as_bool() {
                p.rgrc[0].top += frame_y(hwnd);
            }
            r
        }
        WM_NCHITTEST => {
            let r = default();
            if r.0 as u32 != HTCLIENT {
                return r;
            }
            let (x, y) = screen_to_client(hwnd, lp);
            let border = frame_y(hwnd) as f32;
            if !unsafe { IsZoomed(hwnd) }.as_bool() && y < border {
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let code = if x < border * 2.0 {
                    HTTOPLEFT
                } else if x >= rc.right as f32 - border * 2.0 {
                    HTTOPRIGHT
                } else {
                    HTTOP
                };
                return LRESULT(code as isize);
            }
            use macrust_ui::settings::Hit;
            let code = match with(|h| if h.ui.menu_open() { Hit::None } else { h.ui.hit(x, y, &h.ctx.text) }) {
                Some(Hit::Caption) => HTCAPTION,
                // Windows 11 shows its snap layouts over a maximize button.
                Some(Hit::Light(2)) => HTMAXBUTTON,
                _ => HTCLIENT,
            };
            LRESULT(code as isize)
        }
        WM_NCLBUTTONDOWN if wp.0 as u32 == HTMAXBUTTON => {
            with(|h| h.zoom_down = true);
            LRESULT(0)
        }
        WM_NCLBUTTONUP if wp.0 as u32 == HTMAXBUTTON => {
            if with(|h| std::mem::take(&mut h.zoom_down)) == Some(true) {
                with(|h| h.ui.events.push(Event::Zoom));
                pump(hwnd);
            }
            LRESULT(0)
        }
        WM_NCMOUSEMOVE => {
            let (x, y) = screen_to_client(hwnd, lp);
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: hwnd, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut t);
            }
            with(|h| h.ui.mouse_move(x, y, &h.ctx.text));
            pump(hwnd);
            default()
        }
        WM_NCMOUSELEAVE | WM_MOUSELEAVE => {
            with(|h| {
                h.zoom_down = false;
                h.ui.mouse_leave();
            });
            pump(hwnd);
            default()
        }
        WM_MOUSEMOVE => {
            let (x, y) = point(lp);
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut t);
            }
            with(|h| h.ui.mouse_move(x, y, &h.ctx.text));
            pump(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = point(lp);
            unsafe {
                SetCapture(hwnd);
            }
            with(|h| h.ui.mouse_down(x, y, &h.ctx));
            pump(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point(lp);
            with(|h| h.ui.mouse_up(x, y, &h.ctx));
            unsafe {
                let _ = ReleaseCapture();
            }
            pump(hwnd);
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            with(|h| h.ui.cancel());
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xffff) as u16 as i16 as f32;
            with(|h| h.ui.wheel(delta, &h.ctx.text));
            pump(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if on_key(hwnd, wp.0 as u32) { LRESULT(0) } else { default() }
        }
        WM_TIMER if wp.0 == TIMER_ANIM => {
            with(|h| {
                let now = Instant::now();
                let dt = now.saturating_duration_since(h.last_tick).as_secs_f32();
                h.last_tick = now;
                h.ui.update(dt);
            });
            pump(hwnd);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = wp.0 & 0xffff != 0;
            with(|h| {
                h.ui.active = active;
                h.ui.dirty = true;
            });
            // Picks up edits made in the file by hand.
            if active {
                reload(hwnd);
            }
            pump(hwnd);
            default()
        }
        WM_SETTINGCHANGE => {
            reload(hwnd);
            pump(hwnd);
            default()
        }
        WM_SIZE => {
            resize(hwnd);
            pump(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let r = unsafe { &*(lp.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            resize(hwnd);
            pump(hwnd);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let s = scale_of(hwnd);
            let mmi = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            mmi.ptMinTrackSize.x = (MIN_W * s) as i32;
            mmi.ptMinTrackSize.y = (MIN_H * s) as i32;
            LRESULT(0)
        }
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => default(),
    }
}

/// Groups the window as its own app in the Dock and names it there.
fn set_identity(hwnd: HWND, name: &str) {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let props = [
        (&PKEY_AppUserModel_ID, AUMID.to_string()),
        (&PKEY_AppUserModel_RelaunchCommand, format!("\"{exe}\" --settings")),
        (&PKEY_AppUserModel_RelaunchDisplayNameResource, name.to_string()),
        (&PKEY_AppUserModel_RelaunchIconResource, format!("{exe},0")),
    ];
    let result = (|| -> windows::core::Result<()> {
        let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd)? };
        for (key, value) in props {
            let p = unsafe { SHStrDupW(&HSTRING::from(value))? };
            let mut pv = PROPVARIANT::default();
            // PropVariantClear (PROPVARIANT's Drop) frees the CoTaskMem string.
            unsafe {
                let inner = &mut *pv.Anonymous.Anonymous;
                inner.vt = VT_LPWSTR;
                inner.Anonymous.pwszVal = p;
                store.SetValue(key, &pv)?;
            }
        }
        unsafe { store.Commit() }
    })();
    if let Err(e) = result {
        log(format!("settings: window identity failed 0x{:08x}", e.code().0));
    }
}

/// Sizes the new window in points and centres it on its monitor.
fn place(hwnd: HWND) {
    let scale = scale_of(hwnd);
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi) }.as_bool() {
        return;
    }
    let area = mi.rcWork;
    let w = ((WINDOW_W * scale) as i32).min(area.right - area.left);
    let h = ((WINDOW_H * scale) as i32).min(area.bottom - area.top);
    let x = area.left + (area.right - area.left - w) / 2;
    let y = area.top + (area.bottom - area.top - h) / 2;
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    }
}

/// Runs the Settings process.
pub fn run() {
    std::panic::set_hook(Box::new(|info| log(format!("settings: panic: {info}"))));
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mutex = CreateMutexW(None, false, w!("Local\\macRust.settings"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(m) = mutex {
                let _ = CloseHandle(m);
            }
            // The running one may still be starting.
            for _ in 0..25 {
                if bring_forward() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            log("settings: the running window did not answer");
            return;
        }
        // Opening the settings file goes through the shell.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(AUMID));
    }
    let ru = system::russian_ui();
    let (copy, strings) = if ru { (&SettingsStrings::RU, &Strings::RU) } else { (&SettingsStrings::EN, &Strings::EN) };
    let values = values();
    let dark = dark_wanted(&values);
    let (writer, writer_thread) = start_writer();
    let Some(pm) = Pixmap::new(1, 1) else { return };
    let host = Host {
        ui: SettingsWindow::new(copy, values, env!("CARGO_PKG_VERSION")),
        ctx: Ctx::new(Text::bundled(), Theme { dark }, strings),
        pm,
        bgra: vec![0],
        writer,
        last_tick: Instant::now(),
        timer: false,
        zoom_down: false,
    };
    HOST.with(|h| *h.borrow_mut() = Some(host));
    let hinst = unsafe { GetModuleHandleW(PCWSTR::null()).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst.into(),
        // Resource 1 is the app icon (app.rc).
        hIcon: unsafe { LoadIconW(Some(hinst.into()), PCWSTR(1 as _)).unwrap_or_default() },
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: CLASS,
        ..Default::default()
    };
    unsafe { RegisterClassExW(&wc) };
    let hwnd = match unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            &HSTRING::from(copy.window_title),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            WINDOW_W as i32,
            WINDOW_H as i32,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    } {
        Ok(h) => h,
        Err(e) => {
            log(format!("settings: window not created 0x{:08x}", e.code().0));
            return;
        }
    };
    let corner = DWMWCP_ROUND;
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4);
    }
    with(|h| fonts::install(&mut h.ctx.text, hwnd));
    set_dark(hwnd, dark);
    set_identity(hwnd, copy.window_title);
    place(hwnd);
    resize(hwnd);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Dropping the sender ends the writer once the last change is saved.
    HOST.with(|h| *h.borrow_mut() = None);
    if let Some(t) = writer_thread {
        let _ = t.join();
    }
}
