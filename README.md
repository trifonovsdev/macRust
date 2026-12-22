<h1 align="center"><img src="docs/logo.png" alt="" width="96"><br>macRust</h1>

<p align="center">
  A macOS Tahoe desktop for Windows 10 and 11: menu bar, Dock, Mission Control,<br>
  Finder, Control Center, notifications and search, in one 7 MB exe written in Rust.
</p>

<p align="center">
  <a href="https://github.com/trifonovsdev/macRust/releases"><b>Download</b></a> ·
  <a href="#features">Features</a> ·
  <a href="#keys">Keys</a> ·
  <a href="#settings">Settings</a> ·
  <a href="#what-is-missing">What is missing</a> ·
  <a href="README.ru.md">Русский</a>
</p>

<p align="center">
  <a href="docs/film.mp4"><img src="docs/film.webp" alt="The macRust film: menus, Dock, Mission Control, app switcher, Finder, search and Control Center" width="100%"></a><br>
  <sub><a href="docs/film.mp4">Watch with sound</a> (36 seconds). The interface in the film is drawn by macRust's own code.</sub>
</p>

<p align="center">
  <a href="https://github.com/trifonovsdev/macRust/actions/workflows/ci.yml"><img src="https://github.com/trifonovsdev/macRust/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue" alt="MIT or Apache-2.0">
</p>

![macRust on Windows: Finder, Notepad and the magnified Dock](docs/desktop.png)

> [!WARNING]
> **This is a preview.** Every release runs on a real Windows desktop in CI, but few people have used it on their own PCs yet. Try it in a virtual machine first if you can.
> The exe is not code-signed, so SmartScreen will warn you.

## Install

1. Download `macrust.exe` from [Releases](https://github.com/trifonovsdev/macRust/releases) and run it. There is nothing to install.
2. To start it when you sign in, run `macrust.exe --install` once.
3. To quit, open the menu at the left end of the menu bar and choose **Quit macRust**.

macRust hides the Windows taskbar while it runs and puts it back when it quits. If macRust crashes or is ended from Task Manager, a small watchdog process brings the taskbar back. By hand: press Win+R and run `macrust.exe --restore`.

Updates install themselves at the next start. A build that fails to start is rolled back to the previous one. Set `auto_update = false` to turn this off.

## Features

### Menu bar

![The menus of Notepad in the macRust menu bar](docs/menus.png)

- **The front app's own menus.** File, Edit, View and the rest are read from the app's window, with shortcuts, check marks, disabled items and submenus. Apps without a classic Windows menu get Edit and Window menus with commands that work in any app.
- **Tray icons**, redrawn as one-colour menu bar glyphs. Left and right clicks reach the app as they do on the taskbar.
- **Window menu:** minimize, zoom, center, move to a half of the screen, and a list of the app's windows.
- Keyboard layout, battery, a Wi-Fi menu with nearby networks, and a clock.
- An orange dot while an app uses the microphone, a green one while it uses the camera.
- **Show Desktop:** a thin strip at the right end of the bar, where Windows has it. One click hides every window, another brings them back.
- A menu bar on every monitor, at that monitor's scale. The bars of inactive monitors are dimmed.

### Dock

- Tahoe's glass: the slab bends the wallpaper along its rim.
- Magnification, labels, running dots and window lists on right-click.
- The Genie effect pours any program's window into the Dock and back out. Settings has the plain Scale effect too.
- Minimized windows wait next to the Trash, each as a picture of the window with its app's badge. Show Desktop adds none.
- Drag icons to rearrange them. Drag an app out to remove it.
- Drop files on an app to open them, on Downloads to move them there, on the Trash to recycle them.
- Downloads opens as a grid with thumbnails.
- It can hide itself: right-click the separator and choose **Turn Hiding On**.
- With several monitors, push the pointer against the middle of a monitor's bottom edge to bring the Dock there.
- Popular apps get their real macOS icons, downloaded once from the Mac App Store or the app's repository. Other icons are cut to the macOS shape.

### Apps

- The **Apps** item next to Finder opens every installed app in a panel: recently used ones first, then all of them by name, as a grid or a list.
- Type to filter and press <kbd>Enter</kbd> to open the first match. Arrows move across the grid, <kbd>Esc</kbd> or a click outside closes it.
- Right-click an app to open it, keep it in the Dock or show its file.

### Mission Control and the app switcher

![Mission Control with live window thumbnails](docs/mission-control.png)

- <kbd>Ctrl</kbd>+<kbd>↑</kbd> shows every open window, <kbd>Ctrl</kbd>+<kbd>↓</kbd> only the front app's. The thumbnails are live.
- <kbd>Alt</kbd>+<kbd>Tab</kbd> switches between apps, not windows. While it is open, <kbd>Q</kbd> quits the selected app and <kbd>H</kbd> puts it away.
- Hot corners can open Mission Control, show the desktop, lock the PC or open notifications.

### Finder

![Finder in column view](docs/finder.png)

![The right-click menu of a picture in Finder](docs/context-menu.png)

- Icons, list and columns, a preview pane, and Quick Look on <kbd>Space</kbd>.
- **Its own right-click menu**, with Tahoe's order and icons: Open With, Get Info, Rename, Compress, Duplicate, Make Alias, Quick Look, Share. What other programs add to the Windows menu is under **More Actions**, and **Show Windows Menu** opens the original.
- Search in the folder and its subfolders.
- Undo for moves, renames and new folders, duplicate, copy as path, new folder with the selection.
- It opens folders in place of Explorer. Set `file_manager = explorer` to keep Explorer, or run `macrust.exe --files` to use only the Finder, without the rest of the desktop.

### Search

![Search](docs/search.png)

- <kbd>Alt</kbd>+<kbd>Space</kbd> finds apps, Settings pages and files in your personal folders. `vsc` finds Visual Studio Code.
- It does sums: type `(1.5+0.5)^3` and press Enter to copy the result.

### Control Center and notifications

<p>
  <img src="docs/control-center.png" alt="Control Center" width="49%">
  <img src="docs/notifications.png" alt="A notification banner" width="49%">
</p>

- Wi-Fi, Bluetooth, dark mode, screenshot, calculator and lock, the brightness of external monitors and laptop screens, and volume.
- Now Playing for any app that reports media to Windows, with cover art and controls.
- Notifications from every app, grouped by app, with banners and a calendar. Do Not Disturb, in Control Center or Settings, hides banners and keeps collecting notifications; a moon in the menu bar shows it is on. Windows shows its own banners too. To see only macRust's, turn on Do Not Disturb in Windows. On recent Windows 11 builds macRust can also follow that switch (`follow_windows_focus`, off by default).
- The volume keys show a Tahoe indicator under the menu bar.

<sub>The desktop, menu, Mission Control, Finder and search pictures were taken on Windows by <a href="scripts/desktop-tour.ps1">a script</a> that drives the real program. The two panels above come from the film.</sub>

## Keys

| Keys | Action |
|---|---|
| Alt+Space | Search |
| Alt+Tab, Shift+Alt+Tab | Next app, previous app |
| Ctrl+↑, Ctrl+↓ | Mission Control, the front app's windows |
| ← → ↑ ↓, Enter, Esc | Move through an open menu |
| **In search** | |
| Enter, Ctrl+Enter | Open, show in its folder |
| **In Finder** | |
| Ctrl+1, Ctrl+2, Ctrl+3 | Icons, list, columns |
| Space | Quick Look |
| Alt+P | Preview pane |
| Alt+Enter | Get Info |
| Ctrl+D, Ctrl+Z | Duplicate, undo |
| Ctrl+Shift+N, Ctrl+Shift+C | New folder, copy as path |
| Ctrl+Shift+. | Show hidden files |
| Alt+↑, Backspace | Enclosing folder, back |
| Ctrl+, | Settings |

## Settings

Choose **System Settings…** in the menu at the left end of the menu bar, press <kbd>Ctrl</kbd>+<kbd>,</kbd> in Finder or run `macrust.exe --settings`. Changes apply at once.

<p align="center"><img src="docs/settings.png" alt="The Desktop & Dock page of the settings window" width="700"></p>

The window writes `%APPDATA%\macRust\settings.txt`. You can also edit the file by hand and restart macRust.

| Setting | Default | |
|---|---|---|
| `icon_size`, `magnified_size` | `52`, `72` | Dock icon sizes, in points |
| `magnification` | `true` | Magnify Dock icons under the pointer |
| `dock_autohide` | `false` | Hide the Dock until the pointer rests at the bottom edge |
| `minimize_effect` | `genie` | `scale` shrinks windows into the Dock without bending them |
| `minimize_to_app` | `false` | Minimize windows into their app's icon instead of giving each a tile next to the Trash |
| `apps_in_dock` | `true` | The Apps item next to Finder in the Dock |
| `reserve_dock_space` | `true` | Keep maximized windows above the Dock |
| `hide_taskbar` | `true` | Hide the Windows taskbar while macRust runs |
| `appearance` | `auto` | `auto`, `light` or `dark` |
| `tray_icons` | `true` | Show tray icons in the menu bar |
| `show_desktop_button` | `true` | The strip at the right end of the menu bar that shows the desktop |
| `banners` | `true` | Show new notifications as banners |
| `focus` | `false` | Do Not Disturb: keep banners hidden |
| `follow_windows_focus` | `false` | Windows' Do Not Disturb turns it on too |
| `volume_hud` | `true` | Show macRust's indicator for the volume keys |
| `app_switcher` | `true` | Use macRust's Alt+Tab |
| `mission_control_keys` | `true` | Ctrl+↑ and Ctrl+↓ |
| `hot_corner_tl`, `_tr`, `_bl`, `_br` | `none` | `mission`, `app_windows`, `desktop`, `lock` or `notifications` |
| `file_manager` | `macrust` | `explorer` keeps Windows Explorer for folders |
| `window_opening` | `true` | Animate Finder's windows |
| `animate_opening` | `false` | One hop of the Dock icon at launch |
| `auto_update` | `true` | Install updates at the next start |

In the same folder:

- `dock.txt`: the pinned apps.
- `icons\`: your own Dock icons as PNG, named after the program (`chrome.png`).
- `log.txt`: errors. Attach it to a bug report.

| Flag | |
|---|---|
| `--files [path]` | Open only the Finder |
| `--settings` | Open the settings window |
| `--install`, `--uninstall` | Start at sign-in, or stop doing so |
| `--restore` | Bring the taskbar back |
| `--wallpaper` | Set the bundled wallpaper |

## What is missing

The goal is to match macOS 26 Tahoe. Not there yet:

- Mission Control, the app switcher and hot corners on monitors other than the primary one.
- Categories in the Apps window (Windows does not say what kind an app is), and opening it from a key or a hot corner.
- Desktop widgets.
- Signed builds. Updates are checked against a SHA-256 file from the same release, which catches broken downloads but not a compromised account.

Windows also sets some limits. Apps that draw their own menus (browsers, Electron and Store apps) do not expose them, so those apps get the common commands instead.

## Build

```sh
# on Windows
cargo build --release -p macrust

# from Linux, with mingw-w64
rustup target add x86_64-pc-windows-gnu
cargo build --release -p macrust --target x86_64-pc-windows-gnu
```

The interface does not depend on Windows, so you can draw and test it on any system:

```sh
cargo run --release -p macrust-ui --example preview -- out
cargo test -p macrust-ui
```

## How it works

```
crates/ui      drawing, animation and state of every component; no OS code
crates/shell   the Windows side: windows, input, app menus, tray, media, files
film           the film above, drawn with crates/ui
```

- Each component is a layered window with per-pixel alpha, drawn on the CPU with `tiny-skia`. There is no WebView, Electron or .NET.
- The Genie is a Direct3D shader over a picture of the window. Windows' own minimize animation is off while macRust runs and comes back when it quits.
- Frames are drawn only while something moves, in step with the display. At rest the process sleeps.
- App menus are read from the app's `HMENU` on a separate thread, so a hung app cannot freeze the menu bar.
- Mission Control uses the window thumbnails that Windows' compositor already keeps.
- Tray icons arrive through a hidden window that stands in for the taskbar's and passes every call on to Explorer.

Every push to a `qa/` branch starts macRust on a hosted Windows desktop, walks through the menus, Dock, search, switcher, Mission Control and Finder, and saves a screenshot of each step.

## Credits

- Type: [Inter](crates/ui/fonts/Inter-LICENSE.txt), and [Newsreader](film/fonts/OFL.txt) in the film, both under the SIL Open Font License.
- Music in the film: Chopin, Prelude Op. 28 No. 7, from [Musopen's Chopin collection](https://archive.org/details/musopen-chopin) (CC0).
- Inspired by [WinRust](https://github.com/Lemxy/WinRust).

macRust is licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. It is not affiliated with Apple. macOS is a trademark of Apple Inc.
