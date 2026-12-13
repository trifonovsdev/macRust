//! Genie for the Finder process only. Pixels come from our own rendered client
//! area. The small click-through surface exists only for the transition; the
//! Finder remains a normal Windows window for placement, Snap and Alt+Tab.

use std::time::{Duration, Instant};

use macrust_ui::WinRect;
use macrust_ui::genie::{Bounds, Dir, Dst, OwnBudget, OwnClock, OwnPath, Snapshot};
use macrust_ui::launch::{Anchor, Point};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, ClientToScreen,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetMonitorInfoW,
    HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow, RDW_FRAME,
    RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetClientRect, GetForegroundWindow, GetWindowPlacement,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE, SW_SHOWMINNOACTIVE,
    SW_SHOWNOACTIVATE, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow,
    WINDOWPLACEMENT, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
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

/// Window-local suppression, applied before the window is exposed and
/// retained until the real paint has reached DWM. Never accepts a window
/// belonging to another process. No system animation setting is changed.
pub(super) struct TransitionFence {
    hwnd: HWND,
    before: i32,
}

fn own_window(hwnd: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid == std::process::id()
}

fn set_transition(hwnd: HWND, v: i32) -> windows::core::Result<()> {
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&v as *const i32).cast(),
            size_of::<i32>() as u32,
        )
    }
}

impl TransitionFence {
    pub fn begin(hwnd: HWND) -> Option<Self> {
        if !own_window(hwnd) {
            return None;
        }
        let mut before = 0i32;
        // The attribute is documented for Set. If a compositor does not
        // serve Get, these are newly created/otherwise default Finder HWNDs.
        unsafe {
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&mut before as *mut i32).cast(),
                size_of::<i32>() as u32,
            );
        }
        set_transition(hwnd, 1).ok()?;
        Some(Self { hwnd, before })
    }

    pub fn wait_for_composition(&self) {
        unsafe {
            let _ = DwmFlush();
        }
    }
}

impl Drop for TransitionFence {
    fn drop(&mut self) {
        if own_window(self.hwnd) {
            let _ = set_transition(self.hwnd, self.before);
        }
    }
}

pub(super) fn show_without_activation(hwnd: HWND, show: bool) -> bool {
    let swp = if show { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
    // Avoid ShowWindow's first-call STARTUPINFO override for a newly
    // created animation surface or a hidden normal client window.
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | swp,
        )
        .is_ok()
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
            // Suppress transitions of the carrier itself. A layered bitmap
            // still belongs to a regular top-level HWND as far as DWM goes.
            if set_transition(hwnd, 1).is_err() {
                let _ = DestroyWindow(hwnd);
                return None;
            }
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

    fn conceal(&mut self) {
        if self.shown {
            show_without_activation(self.hwnd, false);
            self.shown = false;
        }
    }

    fn present(
        &mut self,
        snap: &Snapshot,
        path: OwnPath,
        phase: f32,
    ) -> Option<(Duration, Duration)> {
        let began = Instant::now();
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
        let b = path.draw_layer(snap, phase, &mut dst, self.painted);
        self.painted = b;
        let raster = began.elapsed();
        let upload_start = Instant::now();
        if b.is_empty() {
            self.conceal();
            return Some((raster, upload_start.elapsed()));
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
            UpdateLayeredWindow(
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
            .ok()?;
        }
        if !self.shown && !show_without_activation(self.hwnd, true) {
            return None;
        }
        self.shown = true;
        Some((raster, upload_start.elapsed()))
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
    transition: TransitionFence,
    path: OwnPath,
    snap: Snapshot,
    clock: OwnClock,
    presented: f32,
    foreground: HWND,
    clean_end: bool,
    interval: Duration,
    clock_sample: Instant,
    budget: OwnBudget,
    frames: u32,
    largest_raster: Duration,
    largest_upload: Duration,
    largest_gap: Duration,
    outcome: &'static str,
}

impl Run {
    pub fn prepare(
        path: OwnPath,
        source: &[u32],
        radius: f32,
        dir: Dir,
        foreground: HWND,
        transition: TransitionFence,
        interval: Duration,
    ) -> Option<Self> {
        let (w, h) = path.window_size();
        if source.len() != w.checked_mul(h)? {
            return None;
        }
        let mut snap = Snapshot::from_finder_bgra(source, w, h, radius);
        snap.build_levels_owned();
        let mut layer = Layer::new(path.surface())?;
        let presented = if dir == Dir::Minimize { 0.0 } else { 1.0 };
        layer.present(&snap, path, presented)?;
        if dir == Dir::Minimize && unsafe { DwmFlush() }.is_err() {
            return None;
        }
        let now = Instant::now();
        Some(Self {
            layer,
            transition,
            path,
            snap,
            clock: OwnClock::new(now, dir),
            presented,
            foreground,
            clean_end: false,
            interval,
            clock_sample: now,
            budget: OwnBudget::new(interval),
            frames: 0,
            largest_raster: Duration::ZERO,
            largest_upload: Duration::ZERO,
            largest_gap: Duration::ZERO,
            outcome: "interrupted",
        })
    }

    pub fn retarget(&mut self, dir: Dir) -> bool {
        if self.dir() != dir {
            let now = Instant::now();
            self.clock.retarget(now, self.presented, dir);
            self.clock_sample = now;
            self.budget = OwnBudget::new(self.interval);
            self.foreground = unsafe { GetForegroundWindow() };
            return true;
        }
        false
    }

    pub fn dir(&self) -> Dir {
        self.clock.dir()
    }

    pub fn minimized(&mut self) {
        // The intended minimize can transfer foreground to the next app.
        // Accept that transfer, but don't cover another subsequent switch.
        self.foreground = unsafe { GetForegroundWindow() };
        self.clock_sample = Instant::now();
        self.clock = OwnClock::new(self.clock_sample, Dir::Minimize);
    }

    /// True while alive. On an upload failure, the caller still performs the
    /// requested native outcome instead of keeping the original hidden.
    pub fn advance(&mut self) -> bool {
        let foreground = unsafe { GetForegroundWindow() };
        if !foreground.is_invalid() && foreground != self.foreground {
            self.outcome = "foreground changed";
            return false;
        }
        let now = Instant::now();
        let (phase, done) = self.clock.frame(now);
        let gap = now.duration_since(self.clock_sample);
        self.clock_sample = now;
        let Some((raster, upload)) = self.layer.present(&self.snap, self.path, phase) else {
            self.outcome = "layer update failed";
            return false;
        };
        self.frames += 1;
        self.largest_gap = self.largest_gap.max(gap);
        self.largest_raster = self.largest_raster.max(raster);
        self.largest_upload = self.largest_upload.max(upload);
        self.presented = phase;
        if done {
            self.clean_end = true;
            self.outcome = "complete";
        } else if !self.budget.observe(gap, raster + upload) {
            self.outcome = "frame budget exhausted";
            return false;
        }
        !done
    }

    pub fn show(mut self, hwnd: HWND, paint_serial: impl Fn() -> u64) {
        // On fallback don't hang a partial warp over the normal window.
        if !self.clean_end {
            self.layer.conceal();
        }
        let before = paint_serial();
        show_real(hwnd, self.foreground);
        let painted = paint_serial() != before;
        if !painted
            && unsafe { IsWindowVisible(hwnd) }.as_bool()
            && !unsafe { IsIconic(hwnd) }.as_bool()
        {
            unsafe {
                let _ = RedrawWindow(
                    Some(hwnd),
                    None,
                    None,
                    RDW_FRAME | RDW_INVALIDATE | RDW_UPDATENOW,
                );
            }
        }
        let painted = paint_serial() != before;
        self.transition.wait_for_composition();
        super::trace(format!(
            "finder genie handoff: real paint acknowledged={painted}"
        ));
        // Layer drops before the transition fence; the next native operation
        // on the real Finder uses exactly its previous transition policy.
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if self.frames > 0 {
            let ms = |d: Duration| d.as_secs_f64() * 1000.0;
            super::trace(format!(
                "finder genie {}x{}: {}, {} submitted frames; target {:.1} ms, max gap/raster/upload {:.1}/{:.1}/{:.1} ms",
                self.snap.w,
                self.snap.h,
                self.outcome,
                self.frames,
                ms(self.interval),
                ms(self.largest_gap),
                ms(self.largest_raster),
                ms(self.largest_upload)
            ));
        }
    }
}

pub(super) fn minimize_real(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
    }
}

pub(super) fn show_real(hwnd: HWND, allowed_foreground: HWND) {
    unsafe {
        let activate = GetForegroundWindow() == allowed_foreground;
        if IsIconic(hwnd).as_bool()
            || (!IsWindowVisible(hwnd).as_bool() && !show_without_activation(hwnd, true))
        {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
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
}
