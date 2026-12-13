# Finder and Dock motion checks

Scope: explicit macRust Dock minimize and restore of a single owned Finder
window, including ordinary Windows maximization. It isn't a system-wide
window animation setting.

| Case | Expected |
| --- | --- |
| Finder, normal window, near its visible Dock on the same display | Existing reversible Genie, from the last painted client |
| Maximized Finder, matching monitor/work area/DPI and eligible pixel/time budgets | Genie with the true square client edges and bottom strip present at rest. The cover sits below the Dock; restoring must preserve both maximization and the unchanged original normal placement |
| Finder bigger than the cover budget, or a stale monitor/work area/anchor, or missing first cover | Correct native window state without attempting a partial/cross-monitor warp. When custom motion was allowed, suppress the duplicate transition only on the owned HWND if DWM accepts the local attribute |
| Reduced motion | No custom warp |
| Third-party app, general motion on and Windows' minimize/restore motion already off, explicit Dock toggle after a measured Dock minimize | An owned DWM thumbnail can play Scale; if the target/geometry is stale, focus moved, or DWM supplies no usable source, don't cover some other window |
| Third-party app, Windows' native minimize/restore motion on, cold app startup, or taskbar/keyboard/window gestures | Windows stays in control. No global setting switch, remote window styling or injection |

Large covers are capped at 2,073,600 source pixels, or 3,686,400 with the
AVX2 raster path, with a separate carrier pixel cap and frame-budget fallback.
These caps are physical pixels, not DPI-independent units. Do not infer frame
rate at 1440p from the presence of the AVX2 backend. The main Dock is on the
primary display; an anchor on a different display is intentionally rejected.

## Verification

- Portable: cargo test --locked --workspace. Tests cover a negative-origin
  monitor, a maximized client behind the Dock at phase zero, clearing at the
  terminal frame, 4K/cross-monitor rejection, resize-buffer cropping and
  byte-for-byte SIMD agreement with the scalar renderer.
- CPU-only: cargo run --locked --release -p macrust-ui --example own_genie
  -- --bench-max. Reports snapshot/mip preparation and raster+clear for
  synthetic FHD/QHD clients. It does not measure Windows, paint latency or DWM.
- Windows: the existing windows_release_candidate test requires its pinned
  candidate/fixture executables in GITHUB ACTIONS runner temp. It checks the
  real Finder process and Dock IPC, maximized -> minimized -> maximized ->
  normal placement, no system motion-setting change, and an eligible warp on
  a runner that actually enables motion. A reduced-motion Windows runner can
  validate placement and fallback, not the visual transition.

After installing a new shell build, close all old Finder windows and reopen
Finder before comparing: a process already running from the old executable
retains its old animation implementation. The updated shell retains the old
Dock command format if that Finder explicitly rejects the new spatial hint.

On an isolated Windows desktop with animations enabled, try a single Finder
window at normal size and maximized. Click its Dock icon twice, with a pause;
repeat with quick taps; while restore is moving, give another app focus.
Compare the original normal placement after toggling maximize back off.
Repeat under mixed DPI, a secondary monitor and reduced motion. For a known
third-party fixture, compare its Dock toggle with native minimize animation
on/off and check that native taskbar/title-bar gestures are still native.
Record the first visible frame, any native duplicate, unintended focus changes,
and submitted/displayed frame times. Do not test by replacing an active desktop.

References: [ShowWindow](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-showwindow),
[GetWindowPlacement](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowplacement),
[local DWM window attributes](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute),
[thumbnail ownership](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/nf-dwmapi-dwmregisterthumbnail).
