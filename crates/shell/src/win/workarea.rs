//! The strips the menu bar and the Dock occupy are kept out of the work area,
//! so maximized windows end under the menu bar and above the Dock.
//!
//! The app-bar route (system::appbar_place) depends on Explorer's app-bar
//! manager, which does not always apply it and never moves windows that were
//! already maximized. So after placing the app bars we read the work area back,
//! set it ourselves when it is wrong, and refit maximized windows to it.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_STYLE, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible, IsZoomed,
    SPI_SETWORKAREA, SPIF_SENDCHANGE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, SystemParametersInfoW, WS_THICKFRAME,
};
use windows::core::BOOL;

use super::util::{data_dir, log};
use crate::monitors_logic::Monitor;
use crate::workarea_logic;

/// The monitor whose top left corner is `x, y`.
fn info(x: i32, y: i32) -> MONITORINFO {
    unsafe {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        mi
    }
}

pub fn current(x: i32, y: i32) -> RECT {
    info(x, y).rcWork
}

fn marker() -> std::path::PathBuf {
    data_dir().join("workarea-forced.txt")
}

fn set(r: &RECT) -> bool {
    unsafe { SystemParametersInfoW(SPI_SETWORKAREA, 0, Some(r as *const RECT as *mut _), SPIF_SENDCHANGE).is_ok() }
}

/// The work area of the monitor at `mon.x, mon.y` without `top` px at the top
/// and `bottom` px at the bottom. Strips other app bars reserve on top of ours are kept.
/// Returns the work area now in effect and whether it had to be changed.
pub fn ensure(at: &Monitor, top: i32, bottom: i32) -> (RECT, bool) {
    let mi = info(at.rect.x, at.rect.y);
    let (mon, mut wa) = (mi.rcMonitor, mi.rcWork);
    let want_top = mon.top + top;
    let want_bottom = mon.bottom - bottom;
    if wa.top >= want_top && wa.bottom <= want_bottom {
        return (wa, false);
    }
    let before = wa;
    wa.top = wa.top.max(want_top);
    wa.bottom = wa.bottom.min(want_bottom);
    if !set(&wa) {
        log("work area: SPI_SETWORKAREA failed");
        return (mi.rcWork, false);
    }
    let old = std::fs::read_to_string(marker()).unwrap_or_default();
    let new = workarea_logic::add(&old, key(at), tuple(&before));
    if new != old {
        let _ = std::fs::write(marker(), new);
    }
    (wa, true)
}

/// What the marker file calls a monitor.
fn key(m: &Monitor) -> &str {
    if m.primary { "" } else { &m.name }
}

fn tuple(r: &RECT) -> workarea_logic::Area {
    (r.left, r.top, r.right, r.bottom)
}

/// Puts back the work areas that were in effect before we changed them, or
/// the whole monitor when that one no longer fits (another resolution). Safe
/// to call from the watchdog after a crash and at every start.
pub fn release() {
    let Ok(saved) = std::fs::read_to_string(marker()) else { return };
    let mut mons = None;
    for line in saved.lines() {
        let name = workarea_logic::name(line);
        let at = if name.is_empty() {
            Some((0, 0))
        } else {
            let mons = mons.get_or_insert_with(super::system::monitors);
            mons.iter().find(|m| m.name == name).map(|m| (m.rect.x, m.rect.y))
        };
        // An unplugged monitor took its work area with it.
        if let Some((x, y)) = at {
            put_back(line, x, y);
        }
    }
    let _ = std::fs::remove_file(marker());
}

/// The same for one monitor: the Dock leaves it.
pub fn release_one(at: &Monitor) {
    let Ok(saved) = std::fs::read_to_string(marker()) else { return };
    let Some(line) = saved.lines().find(|l| workarea_logic::name(l) == key(at)) else { return };
    put_back(line, at.rect.x, at.rect.y);
    let rest = workarea_logic::remove(&saved, key(at));
    let _ = if rest.is_empty() { std::fs::remove_file(marker()) } else { std::fs::write(marker(), rest) };
}

fn put_back(line: &str, x: i32, y: i32) {
    let (l, t, r, b) = workarea_logic::restore(line, tuple(&info(x, y).rcMonitor));
    let _ = set(&RECT { left: l, top: t, right: r, bottom: b });
}

/// Windows moved into the work area: from which frame, how often. A program
/// may keep a frame of its own, and moving it again every few seconds makes it
/// draw itself anew each time, for good.
#[derive(Default)]
pub struct Refits(std::collections::HashMap<isize, (RECT, RECT, u32)>);

impl Refits {
    const TRIES: u32 = 2;

    /// Whether to move the window `h` with frame `at` into `wa` (once more).
    fn worth(&mut self, h: isize, wa: RECT, at: RECT) -> bool {
        let e = self.0.entry(h).or_insert((wa, at, 0));
        if (e.0, e.1) != (wa, at) {
            *e = (wa, at, 0);
        }
        e.2 += 1;
        if e.2 == Self::TRIES + 1 {
            log(format!("work area: a maximized {} window keeps a frame of its own, left as it is", super::tracker::class_name(super::util::hwnd_from_isize(h))));
        }
        e.2 <= Self::TRIES
    }
}

struct Fit<'a> {
    wa: RECT,
    own_pid: u32,
    moved: u32,
    tried: &'a mut Refits,
    /// Windows in an effect: moved later, not under their picture.
    busy: &'a [isize],
}

/// Moves every maximized window on the monitor of `wa` so its visible frame
/// fills `wa`, keeping it maximized. Windows already in place are untouched.
pub fn fit_maximized(wa: RECT, tried: &mut Refits, busy: &[isize]) -> u32 {
    // One in the Dock is still known: it comes back with the same frame, and
    // would be moved again after every return.
    tried.0.retain(|&h, _| {
        let h = super::util::hwnd_from_isize(h);
        unsafe { IsZoomed(h).as_bool() || IsIconic(h).as_bool() }
    });
    let mut fit = Fit { wa, own_pid: std::process::id(), moved: 0, tried, busy };
    unsafe {
        let _ = EnumWindows(Some(fit_one), LPARAM(&mut fit as *mut Fit as isize));
    }
    fit.moved
}

unsafe extern "system" fn fit_one(h: HWND, lp: LPARAM) -> BOOL {
    let fit = unsafe { &mut *(lp.0 as *mut Fit) };
    unsafe {
        if !IsWindowVisible(h).as_bool() || !IsZoomed(h).as_bool() || IsHungAppWindow(h).as_bool() || fit.busy.contains(&super::util::hwnd_to_isize(h)) {
            return BOOL(1);
        }
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        // Borderless "maximized" windows are usually games or fullscreen video.
        if pid == fit.own_pid || GetWindowLongPtrW(h, GWL_STYLE) & WS_THICKFRAME.0 as isize == 0 {
            return BOOL(1);
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4).is_ok() && cloaked != 0 {
            return BOOL(1);
        }
        let mon = MonitorFromPoint(POINT { x: fit.wa.left, y: fit.wa.top }, MONITOR_DEFAULTTOPRIMARY);
        if MonitorFromWindow(h, MONITOR_DEFAULTTOPRIMARY) != mon {
            return BOOL(1);
        }
        let (mut wr, mut fr) = (RECT::default(), RECT::default());
        if GetWindowRect(h, &mut wr).is_err()
            || DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut fr as *mut RECT as *mut _, size_of::<RECT>() as u32)
                .is_err()
        {
            return BOOL(1);
        }
        let wa = fit.wa;
        if fr == wa || !fit.tried.worth(super::util::hwnd_to_isize(h), wa, fr) {
            return BOOL(1);
        }
        // The invisible resize borders stay outside the work area, as Windows
        // places them when it maximizes.
        let (l, t, r, b) = (wr.left + wa.left - fr.left, wr.top + wa.top - fr.top, wr.right + wa.right - fr.right, wr.bottom + wa.bottom - fr.bottom);
        if SetWindowPos(h, None, l, t, r - l, b - t, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS).is_ok() {
            fit.moved += 1;
        }
    }
    BOOL(1)
}
