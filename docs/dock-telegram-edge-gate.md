# Telegram Dock reveal: lab candidate, not an update yet

The [ordinary Telegram viewer][viewer] defaults to a screen-filling native Qt
window. The [video fullscreen button][toggle] changes content and controls
inside the same window. It does not expose a distinct OS state for macRust to
detect. The first proposed fix would keep the topmost Dock over Telegram's
bottom-center player controls, so this version does not use it.

For a matching **screen-filling** Telegram viewer only, Dock and menu bar stay
out of the way at rest. Move the pointer to the center of the very bottom edge
and wait about 300 ms to deliberately expose the Dock. It appears higher up,
above a conservative lower-control band; move up to it, then away to dismiss.
The bar stays hidden. This only provides normal Dock icon clicks, not context
menus in the temporary position. Nothing on the PC or in Telegram is
reconfigured. On smaller/high-DPI displays without safe room, or unrecognized
viewer titles, no Dock is forced into view. This is intentionally not an
always-visible Dock in Telegram fullscreen. A Telegram window that is not
covering the monitor needs no special handling. Other fullscreen windows keep
their existing behavior.

The native identity is an official-name `Telegram.exe` Qt HWND with an exact
viewer title in English, Russian, Ukrainian, or German. Custom/unknown locales,
a renamed client, or changed upstream behavior may fail closed; this is a field
check, not universal compatibility. No foreground control, input hook, or
forced topmost change is added to the application. The short cursor poll exists
only while the confirmed viewer is foreground.

## Required interactive release gate

Use a **disposable real Windows desktop**, no owner profile or personal Telegram
account. An official Telegram client can use the dedicated [test DC][testdc]
before creating a test-only identity. Stop if offered access to an existing
account; work only with new, generated media in your own test Saved Messages.
An upstream Debug build with its [test harness][harness] is another route;
the standard production build does not include that harness.

1. With the same Telegram, DPI and monitor layout, A/B public test.4 SHA256
   `54d9b1574811e8d61e99c8bdb591cca6cfc7e0ebe8c3cf86c34b17d1e0d953f6`
   against the exact MSVC candidate. Start each normally, never over a personal
   installation, and Quit it normally before the next run.
2. Open an ordinary photo, an ordinary video, and the video fullscreen
   control, including with the viewer in its default screen-sized and restored
   window states. Confirm controls and focus remain usable with and without a
   deliberate Dock reveal; check play/pause, seek, fullscreen toggle, and close.
   The Dock should not pop up merely on opening media, should respond at the
   center bottom edge, allow use, dismiss on leaving and never block the lower
   controls or top caption buttons. Inspect actual visibility/Z-order.
3. Repeat with quick opens/closes, Alt+Tab, different DPI and a second display.
   Confirm real browser/player fullscreen outside Telegram still hides Dock
   and restores it on exit, with no reveal at the edge.
4. Unknown locale, failed reveal, blocked controls, a lost focus, or a
   window that Win32 marks visible but the viewer physically covers is not
   a pass. Do not tag/publish unless this live gate passes on the exact build.

The hosted workflow launches two actual official old macRust binaries to apply
a verified, **already downloaded** candidate at startup. It tests actual
Search/Quit/Finder and a synthetic HWND fixture with OS cursor/geometry/hit
testing on the disposable runner. It does not verify Telegram itself, mixed
DPI, visual parity, or a not-yet-published network download.

## Release and rollback after the gate

The workflow artifact is explicitly LAB ONLY. Verify its commit, GitHub run
and PE version, EXE SHA256 and exact `macrust.exe.sha256`. Only the root release
operator can stage those two files, as a non-latest prerelease with a tag at
that exact verified commit, and publish after checking the field gate. First
verify anonymously that the published assets match and that current updater
selects the tag. Never overwrite a released version with different bytes.

If users have installed a bad prerelease, removing/withdrawing its assets
stops new downloads but does not downgrade them. Safe rollback for already
updated users: a new higher prerelease number built from the known-good
product tree, with the same exact-build/checksum/upgrade gates. A user who
chooses a manual rollback can exit macRust, verify the official previous
asset and replace only the launcher binary; process and settings are not
changed by this package.

[viewer]: https://github.com/telegramdesktop/tdesktop/blob/v7.5.3/Telegram/SourceFiles/media/view/media_view_overlay_widget.cpp#L5301-L5318
[toggle]: https://github.com/telegramdesktop/tdesktop/blob/v7.5.3/Telegram/SourceFiles/media/view/media_view_overlay_widget.cpp#L6426-L6452
[testdc]: https://github.com/telegramdesktop/tdesktop/wiki/Cheat-Codes
[harness]: https://github.com/telegramdesktop/tdesktop/blob/v7.5.3/Telegram/SourceFiles/test/docs/launch.md
