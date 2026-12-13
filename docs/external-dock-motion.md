# External Dock transitions: narrow, explicitly chosen paths

In the macRust logo menu, **Dock window transitions…** shows the Finder's
separate motion, the choice for other apps, the current Windows policy and
the first-launch limitation. Existing profiles still default to **Scale for
open windows**, not the experimental **Genie**. Selecting one changes only
the separate macRust preference. No Windows settings are changed.

Windows' **Animate windows when minimizing and maximizing** must already
be off, and the general **Animation effects** setting must be on. These
are separate options. See [Microsoft's Visual Effects instructions](https://support.microsoft.com/en-gb/windows/experience/performance-optimization/tips-to-improve-pc-performance-in-windows)
and the [location of the individual option](https://support.microsoft.com/en-us/topic/screen-flickers-when-you-close-a-window-in-windows-8-1-or-windows-server-2012-r2-46b03614-ec21-234f-e86f-002473a3dc97).
Leave both as-is if you prefer the Windows transition; macRust never
toggles them to make a run eligible.

| Path | Behavior |
|---|---|
| Finder minimize/restore | Existing owned-window path, unchanged |
| Dock minimize of an existing external window | Trial Genie can place a complete cover before macRust requests native minimize, only for the ordinary, foreground, unobscured window and one primary-monitor path |
| Dock restore from the tile or its window list | Trial Genie needs a recent matching visible-frame verification from the minimize and an unchanged window, monitor, work area, DPI and DWM source. A quick reversal starts from the last submitted phase; a repeat restore is not duplicated |
| Windows title bar, shortcut, or taskbar minimize | Separate opt-in. The existing passive out-of-context WinEvent can only stage a cover if the notification is fresh, the source is still foreground/visible, there was recent input, and setup finishes before Windows hides it. No listener delays a gesture or sends a second minimize |
| Windows-triggered restore | Native. A queued notification can't keep the real window hidden while a preview expands. Cancel any remaining minimize cover instead |
| First launch of an arbitrary application | Native. That application's window lifecycle isn't ours |

The prototype gives DWM up to 64 clipped thumbnails of the same source
and changes their rectangles on macRust's own overlay. At rest the strips
tile the measured window; during the motion their widths form a funnel.
It is an approximation, not the Finder's continuous pixel warp. There is
at most one such warp at a time; large, off-display, elevated/protected,
cloaked, unreadable, late or too-expensive candidates fall back.
[Windows documents that Display Affinity reads require layering and composition](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowdisplayaffinity);
an unreadable affinity means some entirely ordinary windows will also be
skipped. The compositor path does not change external DWM styles. The few in-memory
colour sentinels verify the first full visible cover after the minimize
against its unobscured foreground source; they are discarded, never
written or logged. A cached DWM icon, changed source geometry, failed
composition call, or a mismatch removes the overlay. A recent validation
holds identity and dimensions, not a copy of the window. Later, the public
API can detect compositor failures and size changes, but cannot prove that
every same-size frame remains valid. Where DWM or protection checks cannot
confirm a source, macRust chooses the normal Windows operation.

[AnimateWindow](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-animatewindow)
requires the owning thread. [The DWM transition attribute](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute)
is documented for Set, not for recovering and safely restoring another
app's prior value. [DWM thumbnails](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/nf-dwmapi-dwmregisterthumbnail)
control the destination copy, never the source's native transition.
[Out-of-context events](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook)
are notifications, not a compositor interception point.

## Verify the experiment before release

The isolated Windows-only ignored test below watches actual synthetic pixels
from a *separate* normal-window process: before and after the real minimize,
during a deformation and a quick reversal, and before returning to the
original placement. It asserts independent DWM handles were released and
Windows motion settings were unchanged. It
does not exercise another app's content, or assume passing a synthetic
window will make a normal third-party app eligible. It
rejects ordinary desktops and requires a disposable interactive hosted
Windows runner. Do not infer native visual results from portable geometry
tests, cross-compilation, or the presence of a WinEvent.

    cargo test --locked -p macrust native_dwm_strip_pixels_survive_minimize -- --ignored --nocapture --test-threads=1

Separately, on a disposable visible Windows desktop where the individual
native effect is already off, exercise the actual Dock tile and its window
list, with normal/expanded foreground windows, and with an elevated or
protected test window. Repeat with mixed DPI, off-primary geometry, reduced
motion, quick minimize/reverse/restore clicks and a deliberate focus switch.
Enable passive observation independently; compare mouse/keyboard minimize
against Windows restore and cold launch. Trace evidence says when a queued
event was skipped; only the captured outputs can show whether a user saw
one transition, a partial frame or a flash. If DWM doesn't preserve or
render multiple strips of a valid source, do not ship this trial on that
Windows configuration.
