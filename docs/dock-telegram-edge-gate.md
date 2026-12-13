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
   a pass. Keep general rollout blocked unless this live gate passes on the
   exact build.

The hosted workflow launches two actual official old macRust binaries to apply
a verified, **already downloaded** candidate at startup. Both must pass the
real Search and Quit checks; the Finder/swap and native geometry controls are
also mandatory. The strict edge exercise uses a new test.4 startup upgrade and
a separate synthetic HWND to check OS cursor, geometry and hit testing. It
runs and reports independently: a failure still makes the job red. When every
mandatory check passed, a red feature step may produce a clearly experimental
artifact with its status recorded, not a feature pass. This does not verify
stock Telegram, mixed DPI, visual parity, or the public network download.

## Testing distribution and general rollout

Verify the experimental artifact's exact GitHub commit, native run and PE
version, EXE SHA256 and exact `macrust.exe.sha256`. Keep the artifact private
to the tester or install its checked pair on a disposable test copy through
the app's existing local updater. A draft can stage the exact pair without
being served by the public feed. Neither option is a public auto-update.

A public GitHub pre-release with both updater assets is **not** per-user
opt-in. Existing clients include pre-releases, download them on the scheduled
check, and with default `auto_update = true` install an already downloaded
update at the next startup without a menu click. GitHub's non-latest flag
does not change that. Treat a public pre-release as a general rollout, not a
private QA channel. After the field gate and approval, use a non-latest
pre-release tag at the exact verified commit and check assets and old-client
feed anonymously. Never overwrite a released version with different bytes.

## Manual rollback to the pinned test.4

1. Close the Telegram viewer if needed, then Quit macRust through its logo
   menu and verify that the process exited. Back up the current launcher
   under a name not matching the updater's `macrust.old*.exe` cleanup pattern.
2. While macRust is stopped, back up `%APPDATA%\macRust\settings.txt` and set
   only `auto_update = false`. Move only the staged
   `macrust-0.8.3-test.5.exe` and `macrust-0.8.3-test.5.exe.sha256` files, if
   present, out of `%LOCALAPPDATA%\macRust\update`.
3. Download [official test.4][test4], confirm its EXE SHA256 is
   `54d9b1574811e8d61e99c8bdb591cca6cfc7e0ebe8c3cf86c34b17d1e0d953f6`,
   and copy it over the stopped launcher at the original executable path.
   Do not replace the data folder or change system settings.
4. Launch that verified executable once with `--no-update` and confirm
   About shows `0.8.3-test.4`. The flag is one invocation only. The saved
   setting blocks automatic install, not background download; don't choose
   Install while the experiment remains in the feed.

For future downloads, the release operator can withdraw the exact public
test.5 release from the feed. On a mutable release, return it to draft or
remove the exact checksum asset and verify anonymously that the updater no
longer selects it. GitHub immutable releases may require removing that exact
release rather than editing its assets; check immutability first. Don't touch
other release assets or reuse an immutable release tag. Withdrawal doesn't
clear already downloaded payloads and cannot downgrade installed copies.
A true automatic rollback needs a higher prerelease number built from the
known-good test.4 product tree and tested with the same safety gates.

[viewer]: https://github.com/telegramdesktop/tdesktop/blob/v7.5.3/Telegram/SourceFiles/media/view/media_view_overlay_widget.cpp#L5301-L5318
[toggle]: https://github.com/telegramdesktop/tdesktop/blob/v7.5.3/Telegram/SourceFiles/media/view/media_view_overlay_widget.cpp#L6426-L6452
[testdc]: https://github.com/telegramdesktop/tdesktop/wiki/Cheat-Codes
[harness]: https://github.com/telegramdesktop/tdesktop/blob/v7.5.3/Telegram/SourceFiles/test/docs/launch.md
[test4]: https://github.com/trifonovsdev/macRust/releases/tag/v0.8.3-test.4
