# Dock fullscreen visibility

A fullscreen notification is a cue to sample Windows again, not a visibility
command. The Dock monitor comes from its actual layout rectangle (the layout
currently places Dock and menu bar on the primary display); a fullscreen
window solely on a different display does not suppress either bar.

The shell requires a live, visible, non-minimized foreground window and uses
the visible DWM frame, not the invisible resize margins from GetWindowRect.
Maximized windows with a standard caption are not fullscreen. An app with a real borderless
video or game can still cover the screen. Ordinary owned windows are eligible;
an owned tool without APPWINDOW must last longer (320 ms instead of 150 ms).
An already-hidden Dock stays behind a fullscreen owner when a small owned
tool on that display takes focus. Reappearance after loss of fullscreen needs
100 ms of confirmation so a focus handoff doesn't blink the Dock.
No executable-name exceptions or new WinEvent hooks are used.

Telegram Desktop upstream has separate normal, maximized and fullscreen
viewer modes. It also reapplies native state when Qt changes the window
handle on transitions. This suggests two plausible inputs to the old
misclassification: DWM resize frames and stale/short-lived window state.
Neither the installed Telegram version nor its actual HWND flags on the
reporter's desktop has been observed. Persistent, real Telegram fullscreen
should intentionally keep hiding the Dock like any other fullscreen video.

## Verification

- Portable policy and placement: `cargo test --locked -p macrust fullscreen_logic`.
  Includes maximized frames, one-physical-pixel DPI rounding, negative
  monitor origins, brief opens/closes, HWND replacement, real fullscreen
  switches, terminal reappearance and sustained owned video.
- Native classifier: in a disposable GitHub-hosted Windows x64 desktop run
  `cargo test --locked -p macrust detect_real_bounds_of_windowed_viewer_owned_tool_and_borderless_video -- --ignored --nocapture`.
  It creates only its own synthetic HWNDs, checks actual DWM geometry,
  visibility, minimize and ownership styles, and never starts the shell
  or changes settings. It is not a Telegram/DWM visual playback test.
- On a disposable interactive desktop, open/close a Telegram photo and video
  in windowed and maximized mode, then deliberately switch the player or
  browser to real fullscreen. Repeat rapidly, switch focus between two
  fullscreen apps, and try fullscreen on a different monitor. Confirm that
  no lingering Dock obscures real fullscreen, no dock flicker occurs while
  opening a windowed viewer, and the Dock returns once on leaving fullscreen.

API references: [ABN_FULLSCREENAPP](https://learn.microsoft.com/en-us/windows/win32/shell/abn-fullscreenapp),
[GetWindowRect](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowrect),
[MonitorFromRect](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-monitorfromrect),
[extended window styles](https://learn.microsoft.com/en-us/windows/win32/winmsg/extended-window-styles),
and [Telegram Desktop viewer source](https://github.com/telegramdesktop/tdesktop/blob/dev/Telegram/SourceFiles/media/view/media_view_overlay_widget.cpp).
