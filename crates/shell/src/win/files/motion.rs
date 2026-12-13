//! Genie for the Finder process only. Pixels come from our own rendered client
//! area. The small click-through surface exists only for the transition; the
//! Finder remains a normal Windows window for placement, Snap and Alt+Tab.

use std::time::Instant;

use macrust_ui::WinRect;
use macrust_ui::genie::{self, Bounds, Dir, Dst, OwnClock, OwnPath, Snapshot};
use macrust_ui::launch::{Anchor, Point};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, ClientToScreen,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetMonitorInfoW,
    HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow, RDW_FRAME,
    RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetClientRect, GetForegroundWindow, GetWindowPlacement,
    IsIconic, SW_HIDE, SW_RESTORE, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SetForegroundWindow,
    ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WINDOWPLACEMENT, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

#[derive(Clone, Copy)]
pub(super) struct Geometry {
    pub client: WinRect,
    pub monitor: WinRect,
    work_area: RECT,
    normal: RECT,
}

impl Geometry {
    /// The invisible resize borders aren't part of the rendered client.
    pub fn measure(hwnd: HWND) -> Option<Self> {
        let mut r = RECT::default();
        let mut o = POINT::default();
        unsafe {
            GetClientRect(hwnd, &mut r).ok()?;
            if !ClientToScreen(hwnd, &mut o).as_bool() {
                return None;
            }
        }
        let (monitor, work_area) = monitor(hwnd)?;
        Some(Self {
            client: WinRect {
                x: o.x,
                y: o.y,
                w: r.right,
                h: r.bottom,
            },
            monitor,
            work_area,
            normal: normal_position(hwnd)?,
        })
    }

    pub fn still_here(self, hwnd: HWND) -> bool {
        let same_position = normal_position(hwnd).is_some_and(|r| r == self.normal);
        same_position && monitor(hwnd) == Some((self.monitor, self.work_area))
    }
}

fn normal_position(hwnd: HWND) -> Option<RECT> {
    let mut p = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut p).ok()? };
    Some(p.rcNormalPosition)
}

fn monitor(hwnd: HWND) -> Option<(WinRect, RECT)> {
    let mut m = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL), &mut m).as_bool() {
            return None;
        }
    }
    let r = m.rcMonitor;
    Some((
        WinRect {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        },
        m.rcWork,
    ))
}

/// For a standalone preview only; the normal route uses the actual Dock art.
pub(super) fn sample_anchor(m: WinRect, scale: f32) -> Anchor {
    let bottom = m.y + m.h;
    Anchor {
        center: Point {
            x: m.x + m.w / 2,
            y: bottom - (52.0 * scale).round() as i32,
        },
        width: (52.0 * scale).round() as i32,
        clip: bottom - (72.0 * scale).round() as i32,
    }
}

struct Layer {
    hwnd: HWND,
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    surface: WinRect,
    painted: Bounds,
    shown: bool,
}

impl Layer {
    fn new(surface: WinRect) -> Option<Self> {
        // A stock window class creates a normal owned-by-this-process HWND.
        // No window procedure subclassing or remote composition is needed.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                surface.x,
                surface.y,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .ok()?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                let _ = DestroyWindow(hwnd);
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: surface.w,
                    biHeight: -surface.h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                let _ = DestroyWindow(hwnd);
                return None;
            };
            let old = SelectObject(dc, bmp.into());
            if old.is_invalid() || bits.is_null() {
                if !old.is_invalid() {
                    let _ = SelectObject(dc, old);
                }
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(dc);
                let _ = DestroyWindow(hwnd);
                return None;
            }
            let bits = bits.cast::<u8>();
            bits.write_bytes(0, surface.w as usize * surface.h as usize * 4);
            Some(Self {
                hwnd,
                dc,
                bmp,
                old,
                bits,
                surface,
                painted: Bounds::default(),
                shown: false,
            })
        }
    }

    fn present(&mut self, snap: &Snapshot, path: OwnPath, phase: f32) -> bool {
        let r = self.surface;
        let (w, h) = (r.w as usize, r.h as usize);
        let px = unsafe { std::slice::from_raw_parts_mut(self.bits, w * h * 4) };
        let mut dst = Dst {
            px,
            w,
            h,
            x: r.x,
            y: r.y,
        };
        genie::clear(&mut dst, self.painted);
        let b = path.draw(snap, phase, &mut dst);
        self.painted = b;
        if b.is_empty() {
            if self.shown {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.shown = false;
            }
            return true;
        }
        // Upload the tight envelope of this frame, not a monitor-sized DIB.
        let dst = POINT {
            x: r.x + b.x0,
            y: r.y + b.y0,
        };
        let src = POINT { x: b.x0, y: b.y0 };
        let size = SIZE {
            cx: b.x1 - b.x0,
            cy: b.y1 - b.y0,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            if UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&dst),
                Some(&size),
                Some(self.dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_err()
            {
                return false;
            }
            if !self.shown {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.shown = true;
            }
        }
        true
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

pub(super) struct Run {
    layer: Layer,
    path: OwnPath,
    snap: Snapshot,
    clock: OwnClock,
    presented: f32,
    foreground: HWND,
}

impl Run {
    pub fn prepare(
        path: OwnPath,
        source: &[u32],
        client: WinRect,
        radius: f32,
        dir: Dir,
        foreground: HWND,
    ) -> Option<Self> {
        let (w, h) = (
            usize::try_from(client.w).ok()?,
            usize::try_from(client.h).ok()?,
        );
        if source.len() != w.checked_mul(h)? {
            return None;
        }
        let mut px = vec![0; source.len() * 4];
        for (dst, &pixel) in px.chunks_exact_mut(4).zip(source) {
            dst.copy_from_slice(&pixel.to_le_bytes());
        }
        genie::round_corners(&mut px, w, h, radius);
        let mut snap = Snapshot::new(px, w, h);
        snap.build_levels_owned();
        let mut layer = Layer::new(path.surface())?;
        let presented = if dir == Dir::Minimize { 0.0 } else { 1.0 };
        if !layer.present(&snap, path, presented) {
            return None;
        }
        if dir == Dir::Minimize && unsafe { DwmFlush() }.is_err() {
            return None;
        }
        Some(Self {
            layer,
            path,
            snap,
            clock: OwnClock::new(Instant::now(), dir),
            presented,
            foreground,
        })
    }

    pub fn retarget(&mut self, dir: Dir) {
        if self.dir() != dir {
            self.clock.retarget(Instant::now(), self.presented, dir);
            self.foreground = unsafe { GetForegroundWindow() };
        }
    }

    pub fn dir(&self) -> Dir {
        self.clock.dir()
    }

    pub fn minimized(&mut self) {
        // The intended minimize can transfer foreground to the next app.
        // Accept that transfer, but don't cover another subsequent switch.
        self.foreground = unsafe { GetForegroundWindow() };
        self.clock = OwnClock::new(Instant::now(), Dir::Minimize);
    }

    /// True while alive. On an upload failure, the caller still performs the
    /// requested native outcome instead of keeping the original hidden.
    pub fn advance(&mut self) -> bool {
        let foreground = unsafe { GetForegroundWindow() };
        if !foreground.is_invalid() && foreground != self.foreground {
            return false;
        }
        let (phase, done) = self.clock.frame(Instant::now());
        if !self.layer.present(&self.snap, self.path, phase) {
            return false;
        }
        self.presented = phase;
        !done
    }

    pub fn show(self, hwnd: HWND) {
        // Hold the last overlay across the synchronous paint and composition.
        show_real(hwnd, self.foreground);
        unsafe {
            let _ = DwmFlush();
        }
    }
}

fn transitions(hwnd: HWND, disabled: bool) {
    let v = i32::from(disabled);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&v as *const i32).cast(),
            size_of::<i32>() as u32,
        );
    }
}

pub(super) fn minimize_real(hwnd: HWND) {
    transitions(hwnd, true);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
    }
    transitions(hwnd, false);
}

pub(super) fn show_real(hwnd: HWND, allowed_foreground: HWND) {
    transitions(hwnd, true);
    unsafe {
        let activate = GetForegroundWindow() == allowed_foreground;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // The non-activating show normally restores a minimized normal window.
        // If Windows leaves it iconic, only a still-current click may activate.
        if activate && IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if activate {
            let _ = SetForegroundWindow(hwnd);
        }
        let _ = RedrawWindow(
            Some(hwnd),
            None,
            None,
            RDW_INVALIDATE | RDW_FRAME | RDW_UPDATENOW,
        );
    }
    transitions(hwnd, false);
}
