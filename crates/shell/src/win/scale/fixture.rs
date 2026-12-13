//! Native, visual thumbnail check against a small synthetic window from a
//! separate process. Never run on an ordinary desktop or change its settings.

use std::{
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmFlush, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetStockObject,
    HBRUSH, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetClientRect, GetMessageW,
    GetWindowThreadProcessId, HWND_TOPMOST, IsWindowVisible, MSG, PostMessageW, PostQuitMessage,
    RegisterClassExW, SW_SHOW, ShowWindow, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_PAINT,
    WNDCLASSEXW, WS_CAPTION, WS_EX_APPWINDOW, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::*;

const CLASS: PCWSTR = w!("macRust.DwmStripFixture");
const CHILD: &str = "win::scale::fixture::native_synthetic_source_process";

fn hosted() {
    for (key, value) in [
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("RUNNER_OS", "Windows"),
        ("RUNNER_ARCH", "X64"),
    ] {
        assert_eq!(
            std::env::var(key).as_deref(),
            Ok(value),
            "disposable hosted Windows only"
        );
    }
}

fn wait<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(ok) = f() {
            return ok;
        }
        assert!(Instant::now() < end, "native synthetic DWM proof timed out");
        thread::sleep(Duration::from_millis(16));
    }
}

unsafe extern "system" fn paint(h: HWND, m: u32, x: WPARAM, y: LPARAM) -> LRESULT {
    match m {
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let mut r = RECT::default();
            if GetClientRect(h, &mut r).is_ok() {
                let height = r.bottom;
                for (i, c) in [0x00aa_3222, 0x0022_c96a, 0x006a_2290]
                    .into_iter()
                    .enumerate()
                {
                    let i = i as i32;
                    let row = RECT {
                        top: i * height / 3,
                        bottom: (i + 1) * height / 3,
                        ..r
                    };
                    let brush = CreateSolidBrush(COLORREF(c));
                    FillRect(dc, &row, brush);
                    let _ = DeleteObject(brush.into());
                }
            }
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        },
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, m, x, y) },
    }
}

#[test]
#[ignore = "only spawned by the isolated Windows thumbnail fixture"]
fn native_synthetic_source_process() {
    hosted();
    let name = std::env::var("MACRUST_SYNTHETIC_DWM_SOURCE").expect("parent fixture name");
    assert!(name.starts_with("macRust DWM fixture ") && name.len() < 80);
    let name = HSTRING::from(name);
    unsafe {
        let inst = GetModuleHandleW(PCWSTR::null()).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(paint),
            hInstance: inst.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        assert_ne!(RegisterClassExW(&wc), 0);
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            CLASS,
            &name,
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            35,
            60,
            318,
            236,
            None,
            None,
            Some(inst.into()),
            None,
        )
        .unwrap();
        // Only this synthetic source, from the process that owns it. This
        // avoids native motion during the test without changing Windows.
        let on = 1i32;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&on as *const i32).cast(),
            4,
        )
        .unwrap();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Owned black backing behind the deformed copy. If the test overlay
/// displays nothing, the sentinel sees black, never an unrelated app.
struct Backing(HWND);

impl Backing {
    fn new(left: i32, width: i32, height: i32) -> Self {
        let class = w!("macRust.DwmStripFixtureBacking");
        unsafe {
            let inst = GetModuleHandleW(PCWSTR::null()).unwrap();
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(overlay_proc),
                hInstance: inst.into(),
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                lpszClassName: class,
                ..Default::default()
            };
            assert_ne!(RegisterClassExW(&wc), 0);
            let h = Self(
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    class,
                    w!("macRust DWM fixture backing"),
                    WS_POPUP,
                    left,
                    16,
                    width,
                    height - 16,
                    None,
                    None,
                    Some(inst.into()),
                    None,
                )
                .unwrap(),
            );
            SetWindowPos(
                h.0,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            )
            .unwrap();
            assert!(
                RedrawWindow(
                    Some(h.0),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_ERASENOW | RDW_UPDATENOW
                )
                .as_bool()
            );
            DwmFlush().unwrap();
            h
        }
    }
}

impl Drop for Backing {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

struct ChildFixture(Child);

impl Drop for ChildFixture {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[test]
#[ignore = "interactive disposable Windows DWM: compares synthetic colours before/after real minimize"]
fn native_dwm_strip_pixels_survive_minimize() {
    hosted();
    let suffix = unsafe { GetTickCount() };
    let name = format!("macRust DWM fixture {}-{suffix}", std::process::id());
    let mut child = ChildFixture(
        Command::new(std::env::current_exe().unwrap())
            .args([CHILD, "--exact", "--ignored", "--nocapture"])
            .env("MACRUST_SYNTHETIC_DWM_SOURCE", &name)
            .spawn()
            .unwrap(),
    );
    let title = HSTRING::from(name);
    let hwnd = wait(|| unsafe {
        let h = FindWindowW(CLASS, &title).ok()?;
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        (pid == child.0.id() && IsWindowVisible(h).as_bool()).then_some(h)
    });
    let screen = super::super::system::primary_screen();
    let before = (
        super::super::system::animation_effects_enabled(),
        genie::spi_min_animate(),
    );
    let r = winops::frame_rect(hwnd).unwrap();
    let allowed_by_production = source_allowed(hwnd, Target::new(hwnd).unwrap());
    let mid = |x, y| POINT {
        x: r.x + x * r.w / 6,
        y: r.y + y * r.h / 6,
    };
    let samples = [
        mid(1, 1),
        mid(3, 1),
        mid(5, 1),
        mid(1, 3),
        mid(3, 3),
        mid(5, 3),
        mid(1, 5),
        mid(3, 5),
        mid(5, 5),
    ];
    let known = wait(|| {
        Signature::read(&samples, Some(hwnd)).filter(|c| {
            dock_warp::colour_distance(c[1], c[4]) > 50
                && dock_warp::colour_distance(c[4], c[7]) > 50
        })
    });
    let dx = r.w + 50;
    assert!(r.x + dx + r.w < screen.w);
    let left = r.x + dx - 10;
    let backing = Backing::new(left, screen.w - left, screen.h);
    let mut stage = Overlay::new(screen.w, screen.h, 16).unwrap();
    let primary = Thumb(unsafe { DwmRegisterThumbnail(stage.hwnd, hwnd) }.unwrap());
    let dims = unsafe { DwmQueryThumbnailSourceSize(primary.0) }.unwrap();
    let crop_borders = winops::borders(hwnd);
    let borders = if (dims.cx, dims.cy) == (r.w, r.h) {
        (0, 0, 0, 0)
    } else {
        crop_borders
    };
    let crop = scale::crop((dims.cx, dims.cy), (r.w, r.h), Some(borders));
    assert!(crop.measured);
    let p = Path {
        win: Rect {
            x: (r.x + dx) as f32,
            y: r.y as f32,
            w: r.w as f32,
            h: r.h as f32,
        },
        icon: Rect {
            x: (r.x + dx + r.w / 2 - 20) as f32,
            y: (screen.h - 54) as f32,
            w: 40.0,
            h: 40.0,
        },
    };
    let warp = Warp::new(p, screen.h - 68, (screen.w, screen.h), stage.top).unwrap();
    let mut ids = Vec::new();
    for _ in 0..warp.count() {
        let id = unsafe { DwmRegisterThumbnail(stage.hwnd, hwnd) }.unwrap();
        assert_ne!(id, primary.0, "DWM returned a shared link");
        assert!(
            !ids.iter().any(|t: &Thumb| t.0 == id),
            "DWM returned duplicate strip link"
        );
        ids.push(Thumb(id));
    }
    let mut run = Run {
        hwnd,
        target: Target::new(hwnd).unwrap(),
        stamp: Placement::read(hwnd).unwrap(),
        thumb: primary,
        bands: Some(BandCover {
            warp,
            thumbs: ids,
            first_signature: None,
            start_phase: 0.0,
            phase: 0.0,
            verified: false,
            budget_misses: 0,
        }),
        trigger: Trigger::Dock,
        observed_foreground: None,
        dir: Dir::Minimize,
        path: p,
        src: (dims.cx, dims.cy),
        crop,
        visible: true,
        pace: None,
        waiting: None,
        via: "synthetic verification",
        activate_from: None,
        shown_at: None,
        last_frame: None,
        seen: 0,
        latency_ms: 0.0,
        last_step: 0,
        worst_gap: 0,
        early_at_start: 0,
        failed: false,
    };
    let mapped = samples.map(|p| POINT {
        x: p.x + dx,
        y: p.y,
    });
    run.place(&stage, 0.0);
    assert!(!run.failed && stage.show(HWND_TOPMOST));
    unsafe {
        DwmFlush().unwrap();
    }
    let same = |pts: &[POINT; 9]| {
        Signature::read_where(pts, |p| {
            let h = unsafe { GetAncestor(WindowFromPoint(p), GA_ROOT) };
            h == backing.0 || h == stage.hwnd
        })
        .is_some_and(|got| dock_warp::matching_samples(known, got))
    };
    wait(|| same(&mapped).then_some(()));
    winops::minimize(hwnd);
    wait(|| winops::is_minimized(hwnd).then_some(()));
    // Keep verifying in subsequent compositions, not only an old buffer.
    for _ in 0..3 {
        thread::sleep(Duration::from_millis(17));
        unsafe {
            DwmFlush().unwrap();
        }
        run.refresh_source();
        assert!(
            !run.failed && same(&mapped),
            "minimize emptied or substituted DWM surface"
        );
    }
    run.place(&stage, 0.44);
    assert!(!run.failed);
    unsafe {
        DwmFlush().unwrap();
    }
    let planned = run.bands.as_ref().unwrap();
    let warp = planned.warp;
    let handles: Vec<_> = planned
        .thumbs
        .iter()
        .map(|t| t.0)
        .chain([run.thumb.0])
        .collect();
    let slot = edges(run.src_rect());
    let project = |phase| {
        std::array::from_fn(|i| {
            let from = samples[i];
            let sy = slot.t + from.y - r.y;
            let strip = (0..warp.count())
                .filter_map(|j| warp.strip(phase, slot, j))
                .find(|s| (s.source.t..s.source.b).contains(&sy))
                .expect("synthetic sample stays above lip");
            POINT {
                x: strip.destination.l + ((from.x - r.x) * strip.destination.w() / r.w),
                y: strip.destination.t + sy - strip.source.t,
            }
        })
    };
    let deformed = project(0.44);
    wait(|| same(&deformed).then_some(()));
    let band_count = warp.count();
    run.dir = Dir::Restore;
    let bands = run.bands.as_mut().unwrap();
    bands.start_phase = bands.phase;
    assert_eq!(run.progress(0.0), (0.44, false));
    let (reversed, done) = run.progress(0.05);
    assert!(!done && reversed < 0.44);
    run.place(&stage, reversed);
    unsafe {
        DwmFlush().unwrap();
    }
    let returning = project(reversed);
    wait(|| same(&returning).then_some(()));
    run.place(&stage, 0.0);
    assert!(!run.failed && winops::is_minimized(hwnd));
    unsafe {
        DwmFlush().unwrap();
    }
    wait(|| same(&mapped).then_some(()));
    winops::restore(hwnd);
    wait(|| (!winops::is_minimized(hwnd) && winops::frame_rect(hwnd) == Some(r)).then_some(()));
    unsafe {
        DwmFlush().unwrap();
    }
    drop(run);
    unsafe {
        DwmFlush().unwrap();
    }
    assert!(
        handles
            .into_iter()
            .all(|id| unsafe { DwmQueryThumbnailSourceSize(id) }.is_err()),
        "DWM still recognizes an ended strip registration"
    );
    drop(stage);
    drop(backing);
    unsafe {
        DwmFlush().unwrap();
    }
    assert_eq!(
        (
            super::super::system::animation_effects_enabled(),
            genie::spi_min_animate()
        ),
        before
    );
    assert!(!winops::is_minimized(hwnd));
    println!(
        "Actual DWM pixels matched the separate synthetic source at rest, after minimize, through deformation and reversal; {band_count} independent registrations released, normal placement unchanged"
    );
    println!(
        "Plain synthetic source independently passed production protection checks: {allowed_by_production}"
    );
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        assert_eq!(pid, child.0.id());
        PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
    }
    let exit = wait(|| child.0.try_wait().unwrap());
    assert!(exit.success());
}
