//! System state and actions: screen, appearance, battery, input language,
//! network, power, the stock taskbar, app bars, wallpaper and the clipboard.

use std::ffi::c_void;

use macrust_ui::WinRect;
use macrust_ui::tiny_skia::{IntSize, Pixmap};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, GENERIC_READ, HANDLE, HWND, LPARAM, LUID, POINT, RECT, WPARAM,
};
use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
use windows::Win32::Graphics::Gdi::{
    COLOR_BACKGROUND, EnumDisplayMonitors, GetMonitorInfoW, GetSysColor, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MONITORINFOEXW, MonitorFromPoint,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeHighQualityCubic, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::Networking::NetworkListManager::{
    INetworkListManager, NLM_CONNECTIVITY_IPV4_INTERNET, NLM_CONNECTIVITY_IPV6_INTERNET, NetworkListManager,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS, SetSuspendState};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD, RRF_RT_REG_SZ, RegCloseKey,
    RegDeleteKeyValueW, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};
use windows::Win32::System::Shutdown::{
    EWX_LOGOFF, EWX_POWEROFF, EWX_REBOOT, EWX_SHUTDOWN, ExitWindowsEx, LockWorkStation, SHTDN_REASON_FLAG_PLANNED,
    SHTDN_REASON_MAJOR_OTHER,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_TOP, ABM_GETSTATE, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABM_SETSTATE, ABS_AUTOHIDE,
    APPBARDATA, SHAppBarMessage, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetClassNameW, HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE, GetWindowThreadProcessId, IsWindowVisible, SPI_GETDESKWALLPAPER,
    SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SW_HIDE, SW_SHOWNA, SW_SHOWNORMAL,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, ShowWindow, SystemParametersInfoW,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

use super::util::{data_dir, from_wide, log, wide};
use crate::monitors_logic::{self, Monitor};

/// Not in this crate version.
const MONITORINFOF_PRIMARY: u32 = 1;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Screen {
    /// Its corner on the desktop: (0, 0) for the primary, maybe negative for others.
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: f32,
}

impl Screen {
    pub fn rect(&self) -> WinRect {
        WinRect { x: self.x, y: self.y, w: self.w, h: self.h }
    }

    /// A rect of this display as desktop px.
    pub fn place(&self, r: WinRect) -> WinRect {
        WinRect { x: r.x + self.x, y: r.y + self.y, ..r }
    }
}

/// Every monitor of the desktop, see `monitors_logic::order`.
pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn one(mon: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        let out = unsafe { &mut *(out.0 as *mut Vec<Monitor>) };
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let (mut dx, mut dy) = (96u32, 96u32);
        unsafe {
            if GetMonitorInfoW(mon, (&mut mi as *mut MONITORINFOEXW).cast()).as_bool() {
                let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
                let r = mi.monitorInfo.rcMonitor;
                out.push(Monitor {
                    name: from_wide(&mi.szDevice),
                    rect: WinRect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top },
                    scale: dx as f32 / 96.0,
                    primary: mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                });
            }
        }
        BOOL(1)
    }
    let mut v: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(one), LPARAM(&mut v as *mut Vec<Monitor> as isize));
    }
    monitors_logic::order(v)
}

pub fn primary_screen() -> Screen {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let r = mi.rcMonitor;
        Screen { x: 0, y: 0, w: (r.right - r.left).max(640), h: (r.bottom - r.top).max(480), scale: dx as f32 / 96.0 }
    }
}

pub fn reg_dword(root: HKEY, sub: &str, value: &str) -> Option<u32> {
    let (sub, value) = (wide(sub), wide(value));
    let mut data = 0u32;
    let mut len = 4u32;
    let r = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut len),
        )
    };
    (r == ERROR_SUCCESS).then_some(data)
}

/// The build number of Windows; 22000 is the first Windows 11.
pub fn windows_build() -> u32 {
    reg_string(HKEY_LOCAL_MACHINE, "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", "CurrentBuild")
        .and_then(|b| b.trim().parse().ok())
        .unwrap_or(0)
}

pub fn reg_string(root: HKEY, sub: &str, value: &str) -> Option<String> {
    let (sub, value) = (wide(sub), wide(value));
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut len),
        )
    };
    (r == ERROR_SUCCESS).then(|| from_wide(&buf))
}

/// (microphone, camera) in use right now by any app. Windows records each
/// access in the capability consent store; an access still running has no
/// stop time yet.
pub fn privacy_in_use() -> (bool, bool) {
    let base = "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore";
    let active = |cap: &str| {
        let root = format!("{base}\\{cap}");
        let mut keys: Vec<String> = reg_subkeys(&root).into_iter().map(|k| format!("{root}\\{k}")).collect();
        let np = format!("{root}\\NonPackaged");
        keys.extend(reg_subkeys(&np).into_iter().map(|k| format!("{np}\\{k}")));
        keys.iter().any(|k| {
            reg_qword(HKEY_CURRENT_USER, k, "LastUsedTimeStart").is_some_and(|t| t > 0)
                && reg_qword(HKEY_CURRENT_USER, k, "LastUsedTimeStop") == Some(0)
        })
    };
    (active("microphone"), active("webcam"))
}

fn reg_qword(root: HKEY, sub: &str, value: &str) -> Option<u64> {
    let (sub, value) = (wide(sub), wide(value));
    let mut data = 0u64;
    let mut len = 8u32;
    let r = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_QWORD,
            None,
            Some(&mut data as *mut u64 as *mut c_void),
            Some(&mut len),
        )
    };
    (r == ERROR_SUCCESS).then_some(data)
}

fn reg_subkeys(sub: &str) -> Vec<String> {
    let mut out = Vec::new();
    let w = wide(sub);
    let mut key = HKEY::default();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(w.as_ptr()), None, KEY_READ, &mut key) != ERROR_SUCCESS {
            return out;
        }
        for i in 0.. {
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            if RegEnumKeyExW(key, i, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        let _ = RegCloseKey(key);
    }
    out
}

/// Switches Windows between light and dark mode, as the macOS appearance does.
pub fn set_system_dark(dark: bool) {
    let sub = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let v: u32 = if dark { 0 } else { 1 };
    for name in ["AppsUseLightTheme", "SystemUsesLightTheme"] {
        let n = wide(name);
        unsafe {
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(sub.as_ptr()),
                PCWSTR(n.as_ptr()),
                REG_DWORD.0,
                Some(&v as *const u32 as *const c_void),
                4,
            );
        }
    }
    // Apps re-read the theme on this broadcast. It waits on every top-level
    // window in turn, so it runs off the UI thread.
    std::thread::spawn(|| {
        let topic = wide("ImmersiveColorSet");
        unsafe {
            let _ = SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(topic.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                200,
                None,
            );
        }
    });
}

pub fn system_dark() -> bool {
    reg_dword(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme")
        == Some(0)
}

pub fn russian_ui() -> bool {
    const LANG_RUSSIAN: u16 = 0x19;
    unsafe { GetUserDefaultUILanguage() & 0x3ff == LANG_RUSSIAN }
}

/// Charge percent and "plugged in"; `None` on machines without a battery.
pub fn battery() -> Option<(u8, bool)> {
    let mut st = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut st).ok()? };
    if st.BatteryFlag & 128 != 0 || st.BatteryFlag == 255 || st.BatteryLifePercent > 100 {
        return None;
    }
    Some((st.BatteryLifePercent, st.ACLineStatus == 1 && st.BatteryLifePercent < 100))
}

/// Two-letter code of the keyboard layout used by the window's thread ("RU", "EN").
pub fn input_language(hwnd: HWND) -> String {
    unsafe {
        let tid = GetWindowThreadProcessId(hwnd, None);
        let hkl = GetKeyboardLayout(tid);
        let lang = (hkl.0 as usize & 0xffff) as u32;
        let mut buf = [0u16; 85];
        let n = LCIDToLocaleName(lang, Some(&mut buf), 0);
        if n <= 0 {
            return String::new();
        }
        from_wide(&buf).split('-').next().unwrap_or("").to_uppercase()
    }
}

pub struct Network(Option<INetworkListManager>);

impl Network {
    pub fn new() -> Self {
        Self(unsafe { CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok() })
    }

    pub fn connected(&self) -> Option<bool> {
        let nlm = self.0.as_ref()?;
        let c = unsafe { nlm.GetConnectivity().ok()? };
        Some(c.0 & (NLM_CONNECTIVITY_IPV4_INTERNET.0 | NLM_CONNECTIVITY_IPV6_INTERNET.0) != 0)
    }
}

/// Local time as (weekday 0 = Sunday, day, month 0-based, hour, minute, second).
pub fn local_time() -> (usize, u32, usize, u32, u32, u32) {
    let t = unsafe { GetLocalTime() };
    (
        t.wDayOfWeek as usize,
        t.wDay as u32,
        (t.wMonth as usize).saturating_sub(1),
        t.wHour as u32,
        t.wMinute as u32,
        t.wSecond as u32,
    )
}

/// (year, month 0..11, day, weekday 0 = Sunday).
pub fn today() -> (i32, usize, u32, usize) {
    let t = unsafe { GetLocalTime() };
    (t.wYear as i32, (t.wMonth as usize).saturating_sub(1), t.wDay as u32, t.wDayOfWeek as usize)
}

// ---------------------------------------------------------------------------
// Launching

/// Opens a file, folder, program or URI. Runs on its own thread: ShellExecute
/// can block or pump messages for seconds (network paths, slow handlers), and
/// the shell's UI thread must keep running meanwhile.
pub fn open(target: &str) {
    open_with(target, "");
}

pub fn open_with(target: &str, args: &str) {
    open_from(target, args, None);
}

pub fn animation_effects_enabled() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::SPI_GETCLIENTAREAANIMATION;
    let mut enabled = 0i32;
    unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0,
            Some((&mut enabled as *mut i32).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok()
            && enabled != 0
    }
}

pub fn open_from(target: &str, args: &str, origin: Option<macrust_ui::launch::Anchor>) {
    let (target, args) = (target.to_string(), args.to_string());
    std::thread::spawn(move || {
        // Folders (and Explorer itself) open in our file manager unless the
        // settings send them to Explorer. Decided here, off the UI thread:
        // checking a network path can take seconds.
        if super::files::enabled()
            && let Some((folder, select)) = super::files::route(&target, &args)
            && super::files::open_window(folder.as_deref(), select.as_deref(), origin)
        {
            return;
        }
        let (t, a) = (wide(&target), wide(&args));
        let r = unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(t.as_ptr()),
                if args.is_empty() { PCWSTR::null() } else { PCWSTR(a.as_ptr()) },
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if r.0 as isize <= 32 {
            log(format!("open failed ({}): {target} {args}", r.0 as isize));
        }
    });
}

/// Opens Explorer with the item selected.
pub fn reveal(path: &str) {
    open_with("explorer.exe", &format!("/select,\"{path}\""));
}

pub fn set_clipboard(hwnd: HWND, text: &str) {
    let data: Vec<u16> = wide(text);
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2) {
            let p = GlobalLock(mem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                let _ = GlobalUnlock(mem);
                const CF_UNICODETEXT: u32 = 13;
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

pub fn clipboard_text(hwnd: HWND) -> Option<String> {
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let mut out = None;
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT) {
            let p = GlobalLock(windows::Win32::Foundation::HGLOBAL(h.0)) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 && n < 4096 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                let _ = GlobalUnlock(windows::Win32::Foundation::HGLOBAL(h.0));
            }
        }
        let _ = CloseClipboard();
        out
    }
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Starts macRust at sign-in (HKCU Run key).
pub fn set_autostart(on: bool) -> bool {
    let (key, name) = (wide(RUN_KEY), wide("macRust"));
    unsafe {
        if on {
            let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            let value = wide(&format!("\"{exe}\""));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                REG_SZ.0,
                Some(value.as_ptr() as *const c_void),
                (value.len() * 2) as u32,
            ) == ERROR_SUCCESS
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr())) == ERROR_SUCCESS
        }
    }
}

// ---------------------------------------------------------------------------
// Power

fn enable_shutdown_privilege() {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return;
        }
        let mut luid = LUID::default();
        if LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid).is_ok() {
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            let _ = AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None);
        }
        let _ = CloseHandle(token);
    }
}

/// A presentation or an exclusive fullscreen game: Windows holds its own
/// toasts back then, and so do we. Do Not Disturb is `App::focus_on`.
pub fn banners_unwelcome() -> bool {
    use windows::Win32::UI::Shell::{QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_PRESENTATION_MODE || s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

pub enum Power {
    Sleep,
    Restart,
    ShutDown,
    LogOut,
    Lock,
}

pub fn power(action: Power) {
    unsafe {
        let reason = SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED;
        let r = match action {
            Power::Sleep => {
                enable_shutdown_privilege();
                if SetSuspendState(false, false, false) { Ok(()) } else { Err(windows::core::Error::from_thread()) }
            }
            Power::Lock => LockWorkStation(),
            Power::LogOut => ExitWindowsEx(EWX_LOGOFF, reason),
            Power::Restart => {
                enable_shutdown_privilege();
                ExitWindowsEx(EWX_REBOOT, reason)
            }
            Power::ShutDown => {
                enable_shutdown_privilege();
                ExitWindowsEx(EWX_SHUTDOWN | EWX_POWEROFF, reason)
            }
        };
        if let Err(e) = r {
            log(format!("power action failed: {e}"));
        }
    }
}

// ---------------------------------------------------------------------------
// The stock taskbar

/// Explorer's taskbars. Skips windows of this process: the tray host registers
/// its own "Shell_TrayWnd" so apps send their tray icons here.
fn taskbars() -> Vec<HWND> {
    let own = std::process::id();
    let mut v = Vec::new();
    for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut prev: Option<HWND> = None;
        unsafe {
            while let Ok(h) = FindWindowExW(None, prev, class, PCWSTR::null()) {
                if h.is_invalid() {
                    break;
                }
                prev = Some(h);
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, Some(&mut pid));
                if pid != own {
                    v.push(h);
                }
            }
        }
    }
    v
}

/// Auto-hide makes Explorer slide the taskbar back in when the pointer touches
/// the screen edge (where the dock is) or on the Windows key; hide it again.
pub fn keep_taskbar_hidden() -> bool {
    let mut shown = false;
    for h in taskbars() {
        unsafe {
            if IsWindowVisible(h).as_bool() {
                let _ = ShowWindow(h, SW_HIDE);
                shown = true;
            }
        }
    }
    shown
}

pub fn is_taskbar(h: HWND) -> bool {
    let mut buf = [0u16; 32];
    let n = unsafe { GetClassNameW(h, &mut buf) }.max(0) as usize;
    let c = String::from_utf16_lossy(&buf[..n]);
    (c == "Shell_TrayWnd" || c == "Shell_SecondaryTrayWnd") && {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        pid != std::process::id()
    }
}

fn taskbar_state_file() -> std::path::PathBuf {
    data_dir().join("taskbar-state.txt")
}

fn appbar_data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() }
}

/// Hides the stock taskbar and sets it to auto-hide so it frees its strip of the
/// work area. The previous state goes to a file first, so a crash or a forced
/// kill can still be undone on the next start or with `--restore`.
pub fn hide_taskbar() {
    let bars = taskbars();
    let Some(&tray) = bars.first() else { return };
    unsafe {
        let mut abd = appbar_data(tray);
        let prev = if let Some(saved) = std::fs::read_to_string(taskbar_state_file()).ok().and_then(|s| s.trim().parse().ok()) {
            saved
        } else {
            let prev = SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32;
            let _ = std::fs::write(taskbar_state_file(), prev.to_string());
            prev
        };
        abd.lParam = LPARAM((prev | ABS_AUTOHIDE) as isize);
        SHAppBarMessage(ABM_SETSTATE, &mut abd);
        for h in bars {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

/// Runs as `macrust.exe --watch <pid>`: waits for the shell process to end by
/// any means (crash, Task Manager, TerminateProcess) and puts the taskbar back
/// if the shell did not. A clean exit deletes the state file first, so this is
/// then a no-op.
pub fn watch(pid: u32) {
    use windows::Win32::System::Threading::{INFINITE, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        let Ok(h) = windows::Win32::System::Threading::OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return };
        WaitForSingleObject(h, INFINITE);
        let _ = CloseHandle(h);
    }
    if taskbar_state_file().exists() {
        restore_taskbar();
    }
}

pub fn spawn_watchdog() {
    if let Ok(exe) = std::env::current_exe() {
        let pid = std::process::id().to_string();
        if let Err(e) = std::process::Command::new(exe).args(["--watch", &pid]).spawn() {
            log(format!("watchdog did not start: {e}"));
        }
    }
}

pub fn taskbar_state_saved() -> bool {
    taskbar_state_file().exists()
}

pub fn restore_taskbar() {
    let Some(prev) = std::fs::read_to_string(taskbar_state_file()).ok().and_then(|s| s.trim().parse::<u32>().ok()) else {
        // Nothing saved: we never hid it, but make sure it is visible.
        for h in taskbars() {
            unsafe {
                let _ = ShowWindow(h, SW_SHOWNA);
            }
        }
        return;
    };
    let bars = taskbars();
    if bars.is_empty() {
        // Explorer is not up yet (autostart) or is restarting: keep the saved
        // state, or the auto-hide we set would become the "previous" one.
        return;
    }
    unsafe {
        if let Some(&tray) = bars.first() {
            let mut abd = appbar_data(tray);
            abd.lParam = LPARAM(prev as isize);
            SHAppBarMessage(ABM_SETSTATE, &mut abd);
        }
        for h in bars {
            let _ = ShowWindow(h, SW_SHOWNA);
        }
    }
    let _ = std::fs::remove_file(taskbar_state_file());
}

// ---------------------------------------------------------------------------
// App bars: the menu bar and the dock reserve their strips of the work area.

pub const WM_APPBAR: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 10;

pub fn appbar_register(hwnd: HWND) {
    let mut abd = appbar_data(hwnd);
    abd.uCallbackMessage = WM_APPBAR;
    unsafe { SHAppBarMessage(ABM_NEW, &mut abd) };
}

pub fn appbar_place(hwnd: HWND, top: bool, screen: &Screen, thickness: i32) {
    let mut abd = appbar_data(hwnd);
    abd.uEdge = if top { ABE_TOP } else { ABE_BOTTOM };
    abd.rc = if top {
        RECT { left: screen.x, top: screen.y, right: screen.x + screen.w, bottom: screen.y + thickness }
    } else {
        let bottom = screen.y + screen.h;
        RECT { left: screen.x, top: bottom - thickness, right: screen.x + screen.w, bottom }
    };
    unsafe {
        SHAppBarMessage(ABM_QUERYPOS, &mut abd);
        if top {
            abd.rc.bottom = abd.rc.top + thickness;
        } else {
            abd.rc.top = abd.rc.bottom - thickness;
        }
        SHAppBarMessage(ABM_SETPOS, &mut abd);
    }
}

pub fn appbar_remove(hwnd: HWND) {
    let mut abd = appbar_data(hwnd);
    unsafe { SHAppBarMessage(ABM_REMOVE, &mut abd) };
}

// ---------------------------------------------------------------------------
// Wallpaper

fn desktop_color() -> [u8; 3] {
    let c = unsafe { GetSysColor(COLOR_BACKGROUND) };
    [(c & 0xff) as u8, ((c >> 8) & 0xff) as u8, ((c >> 16) & 0xff) as u8]
}

/// What the desktop shows, for the diagnostic report: the picture's file
/// type and fit style, never its name.
pub fn wallpaper_kind() -> String {
    let mut buf = [0u16; 1024];
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, Some(buf.as_mut_ptr() as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
            .is_ok()
    };
    let path = from_wide(&buf);
    let bg = desktop_color();
    if !ok || path.is_empty() {
        return format!("solid colour {:?}", bg);
    }
    let ext = std::path::Path::new(&path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "none".into());
    let style = reg_string(HKEY_CURRENT_USER, r"Control Panel\Desktop", "WallpaperStyle").unwrap_or_default();
    let exists = std::path::Path::new(&path).exists();
    format!("picture .{ext}, style {style}, file exists {exists}, background {:?}", bg)
}

/// The desktop picture as it covers a `w` x `h` screen, decoded and scaled by WIC.
pub fn wallpaper(w: u32, h: u32) -> Option<Pixmap> {
    let mut buf = [0u16; 1024];
    unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    let path = from_wide(&buf);
    let bg = desktop_color();
    let mut screen = Pixmap::new(w, h)?;
    screen.fill(macrust_ui::tiny_skia::Color::from_rgba8(bg[0], bg[1], bg[2], 255));
    if path.is_empty() {
        return Some(screen);
    }
    let style: u32 = reg_string(HKEY_CURRENT_USER, r"Control Panel\Desktop", "WallpaperStyle")
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(10);
    let whole = WinRect { x: 0, y: 0, w: w as i32, h: h as i32 };
    match decode_into(&mut screen, whole, &path, style) {
        Ok(()) => Some(screen),
        Err(e) => {
            log(format!("wallpaper '{path}': {e}"));
            None
        }
    }
}

/// The desktop picture of each of `mons`: Windows can give every monitor its
/// own, or spread one over all of them. Slow, and needs COM: for a worker.
pub fn wallpapers(mons: &[Monitor]) -> Vec<Option<Pixmap>> {
    use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper};
    let dw: windows::core::Result<IDesktopWallpaper> = unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) };
    let Ok(dw) = dw.map_err(|e| log(format!("wallpapers: {e}"))) else {
        return mons.iter().map(|m| wallpaper(m.rect.w as u32, m.rect.h as u32)).collect();
    };
    let take = |p: PWSTR| unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    };
    let mut ids = Vec::new();
    for i in 0..unsafe { dw.GetMonitorDevicePathCount() }.unwrap_or(0) {
        let Ok(id) = unsafe { dw.GetMonitorDevicePathAt(i) }.map(take) else { continue };
        // Fails for monitors that are known but not connected.
        if let Ok(r) = unsafe { dw.GetMonitorRECT(PCWSTR(wide(&id).as_ptr())) } {
            ids.push((r, id));
        }
    }
    // DESKTOP_WALLPAPER_POSITION to WallpaperStyle.
    let style = match unsafe { dw.GetPosition() }.map(|p| p.0) {
        Ok(0 | 1) => 0,
        Ok(2) => 2,
        Ok(3) => 6,
        Ok(5) => 22,
        _ => 10,
    };
    let (l, t) = (mons.iter().map(|m| m.rect.x).min().unwrap_or(0), mons.iter().map(|m| m.rect.y).min().unwrap_or(0));
    let r = mons.iter().map(|m| m.rect.x + m.rect.w).max().unwrap_or(0);
    let b = mons.iter().map(|m| m.rect.y + m.rect.h).max().unwrap_or(0);
    let bg = desktop_color();
    mons.iter()
        .map(|m| {
            let (_, id) = ids.iter().find(|(r, _)| (r.left, r.top) == (m.rect.x, m.rect.y))?;
            let path = unsafe { dw.GetWallpaper(PCWSTR(wide(id).as_ptr())) }.map(take).ok()?;
            let mut pm = Pixmap::new(m.rect.w as u32, m.rect.h as u32)?;
            pm.fill(macrust_ui::tiny_skia::Color::from_rgba8(bg[0], bg[1], bg[2], 255));
            if path.is_empty() {
                return Some(pm);
            }
            let canvas = if style == 22 {
                WinRect { x: l - m.rect.x, y: t - m.rect.y, w: r - l, h: b - t }
            } else {
                WinRect { x: 0, y: 0, w: m.rect.w, h: m.rect.h }
            };
            decode_into(&mut pm, canvas, &path, style).map_err(|e| log(format!("wallpaper of a monitor: {e}"))).ok()?;
            Some(pm)
        })
        .zip(mons)
        .map(|(pm, m)| pm.or_else(|| wallpaper(m.rect.w as u32, m.rect.h as u32)))
        .collect()
}

/// Draws the picture fitted to `canvas`, which is relative to `screen` and
/// larger than it only when one picture spans several monitors.
fn decode_into(screen: &mut Pixmap, canvas: WinRect, path: &str, style: u32) -> windows::core::Result<()> {
    let (sw, sh) = (screen.width() as i64, screen.height() as i64);
    let (fw, fh) = (canvas.w as i64, canvas.h as i64);
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let wp = wide(path);
        let dec = factory.CreateDecoderFromFilename(PCWSTR(wp.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let (mut iw, mut ih) = (0u32, 0u32);
        frame.GetSize(&mut iw, &mut ih)?;
        let (iw, ih) = (iw.max(1) as f64, ih.max(1) as f64);
        // WallpaperStyle: 0 center, 2 stretch, 6 fit, 10 fill, 22 span (treated as fill).
        let (tw, th) = match style {
            0 => (iw, ih),
            2 => (fw as f64, fh as f64),
            6 => {
                let k = (fw as f64 / iw).min(fh as f64 / ih);
                (iw * k, ih * k)
            }
            _ => {
                let k = (fw as f64 / iw).max(fh as f64 / ih);
                (iw * k, ih * k)
            }
        };
        let (tw, th) = (tw.round().max(1.0) as i64, th.round().max(1.0) as i64);
        let (ox, oy) = (canvas.x as i64 + (fw - tw) / 2, canvas.y as i64 + (fh - th) / 2);
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&frame, tw as u32, th as u32, WICBitmapInterpolationModeHighQualityCubic)?;
        let conv = factory.CreateFormatConverter()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let (sx, sy) = ((-ox).max(0), (-oy).max(0));
        let (dx, dy) = (ox.max(0), oy.max(0));
        let cw = (tw - sx).min(sw - dx);
        let ch = (th - sy).min(sh - dy);
        if cw <= 0 || ch <= 0 {
            return Ok(());
        }
        let mut px = vec![0u8; (cw * ch * 4) as usize];
        let rect = WICRect { X: sx as i32, Y: sy as i32, Width: cw as i32, Height: ch as i32 };
        conv.CopyPixels(&rect, (cw * 4) as u32, &mut px)?;
        let data = screen.data_mut();
        for row in 0..ch {
            let src = &px[(row * cw * 4) as usize..((row + 1) * cw * 4) as usize];
            let start = (((dy + row) * sw + dx) * 4) as usize;
            let dst = &mut data[start..start + (cw * 4) as usize];
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                // Wallpapers are opaque; PBGRA -> RGBA with alpha forced to 255.
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }
    }
    Ok(())
}

/// Saves `pm` as the desktop picture (the bundled gradient, for `--wallpaper`).
pub fn set_wallpaper(pm: &Pixmap) -> bool {
    let path = data_dir().join("wallpaper.png");
    if pm.save_png(&path).is_err() {
        return false;
    }
    let wp = wide(&path.to_string_lossy());
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wp.as_ptr() as *mut c_void),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .is_ok()
    }
}

pub fn pixmap_from_rgba(w: u32, h: u32, data: Vec<u8>) -> Option<Pixmap> {
    Pixmap::from_vec(data, IntSize::from_wh(w, h)?)
}

/// What is on screen in `r` right now, as an opaque pixmap. Layered windows
/// (ours) are not in it. Used as the backdrop that panels' glass blurs; it
/// stays in memory.
pub fn capture(r: macrust_ui::WinRect) -> Option<Pixmap> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDC, ReleaseDC, SRCCOPY, SelectObject,
    };
    let (w, h) = (r.w.max(1), r.h.max(1));
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let out = match CreateDIBSection(Some(mem), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bmp) if !bits.is_null() => {
                let old = SelectObject(mem, bmp.into());
                let ok = BitBlt(mem, 0, 0, w, h, Some(screen), r.x, r.y, SRCCOPY).is_ok();
                let px = ok.then(|| {
                    let src = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
                    let mut data = Vec::with_capacity(src.len());
                    for p in src.chunks_exact(4) {
                        data.extend_from_slice(&[p[2], p[1], p[0], 255]);
                    }
                    data
                });
                SelectObject(mem, old);
                let _ = DeleteObject(bmp.into());
                px
            }
            _ => None,
        };
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        Pixmap::from_vec(out?, IntSize::from_wh(w as u32, h as u32)?)
    }
}
