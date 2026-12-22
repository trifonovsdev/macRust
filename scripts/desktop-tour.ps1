# Drives a real macRust on a disposable Windows desktop and photographs every
# surface. For CI runners only: it moves the mouse, types and opens programs.
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Out, [switch]$TwoMonitors, [switch]$Minimize, [switch]$Placement)

$ErrorActionPreference = 'Stop'
if (-not $env:GITHUB_ACTIONS) { throw 'This script takes over the desktop; run it on a CI runner.' }
New-Item -ItemType Directory -Force -Path $Out | Out-Null

Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class Desk {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int d, UIntPtr e);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint f, UIntPtr e);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern int GetGuiResources(IntPtr process, int flags);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  delegate bool EnumProc(IntPtr h, IntPtr p);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr p);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hh, bool repaint);
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr p, IntPtr after, string c, string t);
  [StructLayout(LayoutKind.Sequential)] struct R { public int l, t, r, b; }
  static string Name(IntPtr h) {
    var c = new StringBuilder(200); GetClassName(h, c, 200);
    var t = new StringBuilder(200); GetWindowText(h, t, 200);
    R r; GetWindowRect(h, out r);
    return c + " \"" + t + "\" " + r.l + "," + r.t + " " + (r.r - r.l) + "x" + (r.b - r.t);
  }
  public static void PlaceFront(int x, int y, int w, int h) { MoveWindow(GetForegroundWindow(), x, y, w, h, true); }
  // The runner lives in that console: a stray Ctrl+W or Alt+F4 there ends the
  // job. It and the desktop icons are not part of the pictures either.
  public static void ClearDesk() {
    EnumWindows((h, p) => {
      var c = new StringBuilder(200); GetClassName(h, c, 200);
      if (c.ToString() == "CASCADIA_HOSTING_WINDOW_CLASS" || c.ToString() == "ConsoleWindowClass") ShowWindow(h, 0);
      if (c.ToString() == "#32770") ShowWindow(h, 0);
      var icons = FindWindowEx(h, IntPtr.Zero, "SHELLDLL_DefView", null);
      if (icons != IntPtr.Zero) ShowWindow(FindWindowEx(icons, IntPtr.Zero, "SysListView32", null), 0);
      return true;
    }, IntPtr.Zero);
  }
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static void CloseFinders() {
    EnumWindows((h, p) => {
      var c = new StringBuilder(200); GetClassName(h, c, 200);
      if (c.ToString() == "macRust.Files" && IsWindowVisible(h)) PostMessage(h, 0x10, IntPtr.Zero, IntPtr.Zero);
      return true;
    }, IntPtr.Zero);
  }
  // Centre of the Dock's nth tile; its window is 204 px wider than the slab.
  public static int DockTile(int n) {
    R r; GetWindowRect(FindWindowEx(IntPtr.Zero, IntPtr.Zero, "macRustSurface", "macRust dock"), out r);
    // From the right end for a negative n: -1 is the Trash.
    return n < 0 ? r.r - 237 + (int)(54.8 * (n + 1)) : r.l + 237 + (int)(54.8 * n);
  }
  public static string Windows() {
    var o = new StringBuilder("foreground: " + Name(GetForegroundWindow()) + "\n");
    EnumWindows((h, p) => { if (IsWindowVisible(h)) o.Append("  " + Name(h) + "\n"); return true; }, IntPtr.Zero);
    return o.ToString();
  }
}
'@

[void][Desk]::SetProcessDPIAware()
[Desk]::ClearDesk()
Set-DisplayResolution -Width 1920 -Height 1080 -Force -ErrorAction Continue
Start-Sleep 2
$W = [Desk]::GetSystemMetrics(0); $H = [Desk]::GetSystemMetrics(1)
"screen $W x $H"
$script:n = 0

$jpeg = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object MimeType -eq 'image/jpeg'
$quality = [System.Drawing.Imaging.EncoderParameters]::new(1)
$quality.Param[0] = [System.Drawing.Imaging.EncoderParameter]::new([System.Drawing.Imaging.Encoder]::Quality, [long]92)
function Shot([string]$name, [int]$wait = 700) {
  Start-Sleep -Milliseconds $wait
  # The whole desktop: 76 to 79 are its corner and size over all monitors.
  $x, $y, $cx, $cy = 76, 77, 78, 79 | ForEach-Object { [Desk]::GetSystemMetrics($_) }
  $b = [System.Drawing.Bitmap]::new($cx, $cy)
  $g = [System.Drawing.Graphics]::FromImage($b)
  $g.CopyFromScreen($x, $y, 0, 0, $b.Size); $g.Dispose()
  $file = '{0:d2}-{1}' -f $script:n++, $name
  # The README's pictures stay lossless; the rest are only looked at.
  if ($name -like 'pic-*') { $b.Save((Join-Path $Out "$file.png")) } else { $b.Save((Join-Path $Out "$file.jpg"), $jpeg, $quality) }
  $b.Dispose()
  "## $file`n$([Desk]::Windows())" | Add-Content (Join-Path $Out 'windows.txt')
  if (-not (Get-Process -Id $shell.Id -ErrorAction SilentlyContinue)) { throw "macRust is gone at $file" }
}
function Point([int]$x, [int]$y) { [void][Desk]::SetCursorPos($x, $y); [Desk]::mouse_event(1, 1, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 60 }
function Click([int]$x, [int]$y, [switch]$Right) {
  Point $x $y
  $d, $u = if ($Right) { 8, 16 } else { 2, 4 }
  [Desk]::mouse_event($d, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 60
  [Desk]::mouse_event($u, 0, 0, 0, [UIntPtr]::Zero)
}
function Down([byte]$k) { [Desk]::keybd_event($k, 0, 0, [UIntPtr]::Zero) }
function Up([byte]$k) { [Desk]::keybd_event($k, 0, 2, [UIntPtr]::Zero) }
# The last key is tapped while the ones before it are held.
function Keys([byte[]]$ks) {
  $mods = @($ks | Select-Object -SkipLast 1)
  $mods | ForEach-Object { Down $_ }
  Down $ks[-1]; Start-Sleep -Milliseconds 40; Up $ks[-1]
  $mods | ForEach-Object { Up $_ }
}
$ESC = 0x1B; $LEFT = 0x25; $UP = 0x26; $RIGHT = 0x27; $DOWN = 0x28; $ALT = 0x12; $CTRL = 0x11; $TAB = 9; $ENTER = 13

# A test must not update itself.
$data = Join-Path $env:APPDATA 'macRust'
New-Item -ItemType Directory -Force -Path $data | Out-Null
"version = 9`nauto_update = false" | Set-Content (Join-Path $data 'settings.txt')

# Something for the Downloads stack and Finder to show.
$dl = Join-Path $env:USERPROFILE 'Downloads'
New-Item -ItemType Directory -Force -Path $dl, "$dl\Photos" | Out-Null
'one', 'two', 'three' | ForEach-Object { $_ | Set-Content "$dl\$_.txt" }
Copy-Item "$env:WINDIR\Web\Wallpaper\Windows\*.jpg" $dl -ErrorAction Continue

# Win32 menus (charmap has none, so the registry editor and the event viewer).
Start-Process regedit.exe
Start-Process mspaint.exe -ErrorAction Continue
Start-Process notepad.exe
Start-Sleep 5
$shell = Start-Process $Exe -PassThru
Start-Sleep 10
Shot 'start'
$title = 60

try {
  if ($TwoMonitors) { . (Join-Path $PSScriptRoot 'two-monitors.ps1'); return }
  if ($Minimize) { . (Join-Path $PSScriptRoot 'minimize-tour.ps1'); return }
  if ($Placement) { . (Join-Path $PSScriptRoot 'placement-tour.ps1'); return }

  # Menus of the active app, one after another from the keyboard.
  Click ([int]($W / 2)) 300
  Click $title 12; Shot 'menu-app'
  1..4 | ForEach-Object { Keys @($RIGHT); Shot "menu-right-$_" }
  Keys @($LEFT); Shot 'menu-left'
  Keys @($ESC); Shot 'menu-closed'
  Click 20 12; Shot 'menu-logo'
  Keys @($ESC)

  $regedit = Get-Process regedit -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($regedit) {
    [void](New-Object -ComObject WScript.Shell).AppActivate($regedit.Id); Start-Sleep 1
    Shot 'regedit-active'
    Click $title 12; Keys @($RIGHT); Shot 'regedit-file'
    Keys @($RIGHT); Start-Sleep 1; Keys @($DOWN); Shot 'regedit-edit'
    Keys @($RIGHT); Shot 'regedit-submenu'
    Keys @($ESC)
  }

  foreach ($x in 0.40, 0.5, 0.6) { Point ([int]($W * $x)) ($H - 40); Shot "dock-hover-$x" }
  Click ([int]($W * 0.5)) ($H - 40) -Right; Shot 'dock-menu'
  Keys @($ESC)
  Point ([int]($W / 2)) 400

  # Eight apps plus Apps (second, after Finder), the separator, Downloads and
  # the Trash, 55 px each. $i counts the tiles without Apps.
  $tile = { param($i) [int]($W / 2 - 287 + 54.8 * ($i + $(if ($i -ge 1) { 1 } else { 0 })) + $(if ($i -gt 7) { 20 } else { 0 })) }
  Click (& $tile 8) ($H - 40); Shot 'stack' 2500
  Click (& $tile 8) ($H - 40); Point ([int]($W / 2)) 400; Shot 'stack-closed'

  Point (& $tile 1) ($H - 40)
  [Desk]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 80
  foreach ($k in 1..20) { Point ([int]((& $tile 1) + 9.5 * $k)) ($H - 40 - 2 * $k) }
  Shot 'dock-drag'
  [Desk]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
  Point ([int]($W / 2)) 400; Shot 'dock-dropped'

  $sep = [int](((& $tile 7) + (& $tile 8)) / 2)
  Click $sep ($H - 40) -Right; Shot 'separator-menu'
  Click ($sep) ($H - 125); Point ([int]($W / 2)) 400; Shot 'dock-hidden' 1500
  Point ([int]($W / 2)) ($H - 1); Shot 'dock-revealed' 1200
  Click $sep ($H - 40) -Right; Start-Sleep -Milliseconds 500; Click ($sep) ($H - 125)
  Point ([int]($W / 2)) 400; Shot 'dock-back' 1200

  Click ($W - 60) 12; Shot 'notification-center' 1200
  Keys @($ESC); Start-Sleep 1

  Keys @($ALT, 0x20); Shot 'search'
  foreach ($c in 'NOTE'.ToCharArray()) { Keys @([byte]$c) }
  Shot 'search-results' 1500
  Keys @($ESC); Start-Sleep 1

  Keys @(0xAF); Shot 'volume' 300

  Down $ALT; Down $TAB; Up $TAB; Shot 'switcher'
  Down $TAB; Up $TAB; Shot 'switcher-next'
  Up $ALT; Shot 'switched'

  Keys @($CTRL, $UP); Shot 'mission-control' 1200
  Keys @($ESC); Shot 'mission-closed'

  Start-Process $Exe -ArgumentList '--files' -ErrorAction Continue
  Start-Sleep 4; Shot 'finder'
  Start-Process $Exe -ArgumentList '--files', "`"$dl`"" -ErrorAction Continue; Start-Sleep 4
  foreach ($v in 0x32, 0x33, 0x31) { Keys @($CTRL, $v); Shot ('finder-view-{0}' -f ($v - 0x30)) }

  # The Finder's own context menus: a file, its submenus, commands that make
  # files, a picture, the empty space, a sidebar place.
  $APPS = 0x5D; $END = 0x23
  [Desk]::PlaceFront(300, 120, 1000, 640); Start-Sleep 1
  Keys @($END); Keys @($APPS); Shot 'context-file' 1200
  Keys @($DOWN); Keys @($DOWN); Keys @($RIGHT); Shot 'context-open-with' 2500
  Keys @($LEFT); Keys @($END); Keys @($RIGHT); Shot 'context-more' 2500
  Keys @($ESC)
  Keys @($APPS); Start-Sleep -Milliseconds 500; Keys @([byte][char]'C'); Shot 'context-typed'; Keys @($ENTER); Shot 'context-compressed' 2500
  Keys @($END); Keys @($ALT, $ENTER); Shot 'context-info' 2500; Keys @($ESC); Start-Sleep 1
  Keys @([byte][char]'I'); Keys @($APPS); Shot 'context-picture' 1000; Keys @($ESC)
  Click 1180 600 -Right; Shot 'context-background' 1000
  Keys @([byte][char]'V'); Keys @($RIGHT); Shot 'context-view'
  Click 1180 640; Shot 'context-dismissed'
  Click 380 270 -Right; Shot 'context-place' 1000; Keys @($ESC)

  # The Show Desktop strip in the top right corner, there and back.
  Point ($W - 1) 1; Shot 'strip-hover'
  Click ($W - 1) 1; Shot 'strip-desktop' 1500
  Click ($W - 1) 1; Shot 'strip-back' 1500

  # What macRust costs while nothing happens: ten still seconds, every process.
  try {
    Point ([int]($W / 2)) 400; Start-Sleep 8
    $name = $shell.ProcessName
    function Switches([int[]]$ids) {
      $sum = @{}; $ids | ForEach-Object { $sum[$_] = [uint64]0 }
      Get-CimInstance Win32_PerfRawData_PerfProc_Thread | Where-Object { $sum.ContainsKey([int]$_.IDProcess) } |
        ForEach-Object { $sum[[int]$_.IDProcess] += $_.ContextSwitchesPersec }
      $sum
    }
    $ids = @((Get-Process $name).Id)
    $cpu = @{}; Get-Process -Id $ids | ForEach-Object { $cpu[$_.Id] = $_.TotalProcessorTime.TotalMilliseconds }
    $before = Switches $ids
    $clock = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep 10
    $after = Switches $ids
    $s = $clock.Elapsed.TotalSeconds
    Get-Process -Id $ids -ErrorAction SilentlyContinue | ForEach-Object {
      $args = (Get-CimInstance Win32_Process -Filter "ProcessId = $($_.Id)").CommandLine
      'pid {0}: cpu {1:n0} ms in {2:n1} s, {3:n0} context switches/s, working set {4:n1} MB, private {5:n1} MB, {6} threads, {7} handles, {8} GDI, {9} USER' -f `
        $_.Id, ($_.TotalProcessorTime.TotalMilliseconds - $cpu[$_.Id]), $s, (($after[$_.Id] - $before[$_.Id]) / $s),
        ($_.WorkingSet64 / 1MB), ($_.PrivateMemorySize64 / 1MB), $_.Threads.Count, $_.HandleCount,
        [Desk]::GetGuiResources($_.Handle, 0), [Desk]::GetGuiResources($_.Handle, 1)
      "  $args"
    } | Set-Content (Join-Path $Out 'idle.txt')
  } catch { "idle sample failed: $_" | Set-Content (Join-Path $Out 'idle.txt') }

  # Minimized windows: one minimized from outside gets a tile next to the
  # Trash; Show Desktop adds none.
  $pad = Get-Process notepad -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($pad) {
    [void](New-Object -ComObject WScript.Shell).AppActivate($pad.Id); Start-Sleep 6
    Keys @(0x5B, $DOWN); Point ([int]($W / 2)) 400; Shot 'dock-minimized' 1500
    Keys @(0x5B, 0x44); Shot 'dock-show-desktop' 1500
    Keys @(0x5B, 0x44); Shot 'dock-desktop-back' 1500
  }

  # Settings: opened twice (one window), every page by keyboard, a change
  # applied live to the running shell and put back.
  Start-Process $Exe -ArgumentList '--settings' -ErrorAction Continue; Start-Sleep 3
  Start-Process $Exe -ArgumentList '--settings' -ErrorAction Continue; Start-Sleep 2
  Shot 'settings-appearance'
  Keys @($DOWN); Shot 'settings-dock'
  # Tab to "Hide the Dock automatically" and flip it with Space.
  1..4 | ForEach-Object { Keys @($TAB) }
  Keys @(0x20); Shot 'settings-dock-autohide' 2000
  Keys @(0x20); Start-Sleep 2; Keys @($ESC)
  foreach ($page in 'menubar', 'corners', 'finder', 'notifications', 'updates', 'about') { Keys @($DOWN); Shot "settings-$page" }
  Keys @($CTRL, 0x57); Start-Sleep 1

  # The Apps window: its Dock item sits where the second tile was.
  Click ([Desk]::DockTile(1)) ($H - 40); Shot 'apps' 2500
  Point ([int]($W / 2)) ([int]($H / 2)); [Desk]::mouse_event(0x800, 0, 0, -600, [UIntPtr]::Zero); Shot 'apps-scrolled' 1200
  foreach ($c in 'PA'.ToCharArray()) { Keys @([byte]$c) }
  Shot 'apps-filter' 1500
  Keys @($ESC); Keys @($DOWN); Shot 'apps-selected'
  Click ([int]($W / 2 - 243)) ([int]($H / 2 - 110)) -Right; Shot 'apps-menu' 1000
  Keys @($ESC); Start-Sleep -Milliseconds 500; Keys @($ESC); Shot 'apps-closed' 1000

  # File names in scripts the bundled font lacks (the files are spelled by
  # code point: this script is plain ASCII).
  $intl = Join-Path $env:USERPROFILE 'Documents\Names'
  New-Item -ItemType Directory -Force -Path $intl | Out-Null
  foreach ($cp in @(@(0x4E2D, 0x6587), @(0x65E5, 0x672C, 0x8A9E, 0x3072, 0x3089), @(0xD55C, 0xAD6D, 0xC5B4), @(0x0E44, 0x0E17, 0x0E22))) {
    'x' | Set-Content (Join-Path $intl ((-join ($cp | ForEach-Object { [char]$_ })) + '.txt'))
  }
  Start-Process $Exe -ArgumentList '--files', "`"$intl`""; Start-Sleep 5; Shot 'finder-scripts' 2000
  Keys @($CTRL, 0x57); Start-Sleep 1

  # Do Not Disturb, switched in the settings file and announced by Settings:
  # the moon in the bar, then the tile in Control Center.
  Start-Process $Exe -ArgumentList '--settings' -ErrorAction Continue; Start-Sleep 3
  1..5 | ForEach-Object { Keys @($DOWN) }
  Keys @($TAB); Keys @($TAB); Keys @(0x20); Shot 'focus-settings' 2000
  Keys @($CTRL, 0x57); Start-Sleep 1
  Shot 'focus-moon'
  (Get-Content (Join-Path $data 'settings.txt')) -replace '^focus = .*', 'focus = false' | Set-Content (Join-Path $data 'settings.txt')

  # Monitors: this runner has one, so there must be one bar and no Dock strip.
  # A changed resolution moves everything to the new edges, and back.
  try {
  Set-DisplayResolution -Width 1600 -Height 900 -Force -ErrorAction Continue; Start-Sleep 4
  Shot 'monitor-1600x900'
  Click (1600 - 60) 12; Shot 'monitor-1600x900-notes'; Keys @($ESC)
  Set-DisplayResolution -Width $W -Height $H -Force -ErrorAction Continue; Start-Sleep 3
  Shot 'monitor-back'
  } catch { "resolution change: $_" }
  $info = Join-Path $env:APPDATA 'macRust\report\info.txt'
  $seen = [Desk]::Windows() -split "`n"
  @(
    "monitors: $([Desk]::GetSystemMetrics(80))"
    if (Test-Path $info) { Get-Content $info | Select-String '^(monitor \d|screen:|work area:|captured output:)' | ForEach-Object Line }
    "bars of other displays: $(@($seen -match 'macRust menu bar \(other display\)').Count)"
    "Dock strips on other displays: $(@($seen -match 'macRust Dock summon').Count)"
  ) | Set-Content (Join-Path $Out 'monitors.txt')

  # A tidy desktop for the pictures in the README.
  [Desk]::CloseFinders(); Start-Sleep 1
  Get-Process regedit, mspaint, notepad -ErrorAction SilentlyContinue | Stop-Process -Force
  [Desk]::ClearDesk(); Start-Sleep 2
  $photos = Join-Path $env:USERPROFILE 'Pictures\Wallpapers'
  New-Item -ItemType Directory -Force -Path $photos | Out-Null
  Get-ChildItem "$env:WINDIR\Web" -Recurse -Filter *.jpg | Copy-Item -Destination $photos -ErrorAction Continue
  $note = Join-Path $env:USERPROFILE 'Documents\Packing list.txt'
  "Packing list`r`n`r`nTent, sleeping bags, two mats`r`nStove, gas, matches`r`nMap and compass`r`nRain jackets`r`nCoffee`r`n`r`nTrain leaves Friday 18:40, platform 3" | Set-Content $note
  Start-Process notepad.exe "`"$note`""; Start-Sleep 2; [Desk]::PlaceFront(1200, 150, 560, 420)
  Shot 'pic-notepad'
  Click $title 12; Start-Sleep 1
  1..4 | ForEach-Object { Keys @($RIGHT); Start-Sleep -Milliseconds 600 }
  Keys @($DOWN); Start-Sleep -Milliseconds 300; Keys @($RIGHT); Shot 'pic-menu'
  Keys @($ESC); Start-Sleep 1
  Start-Process $Exe -ArgumentList '--files', "`"$photos`""; Start-Sleep 5
  [Desk]::PlaceFront(170, 130, 1080, 680); Start-Sleep 1
  Keys @($CTRL, 0x31); Shot 'pic-finder-icons' 3000
  Click 804 344 -Right; Shot 'pic-context' 2000; Keys @($ESC); Start-Sleep 1
  Click ([Desk]::DockTile(1)) ($H - 40); Shot 'pic-apps' 4000; Keys @($ESC); Start-Sleep 1
  Point ([int]($W * 0.44)) ($H - 40); Shot 'pic-desktop' 1200
  Point ([int]($W / 2)) ($H - 160)
  Keys @($CTRL, 0x33); Start-Sleep 1; Keys @($DOWN); Shot 'pic-finder-columns' 3000
  Keys @(0x20); Shot 'pic-quick-look' 2000
  Keys @($ESC); Start-Sleep 1
  Start-Process mspaint.exe; Start-Sleep 3; [Desk]::PlaceFront(620, 330, 1000, 600); Start-Sleep 1
  Keys @($CTRL, $UP); Shot 'pic-mission' 1500
  Keys @($ESC); Start-Sleep 1
  Down $ALT; Down $TAB; Up $TAB; Shot 'pic-switcher'
  Keys @($ESC); Up $ALT; Start-Sleep 1
  Keys @($ALT, 0x20); Start-Sleep 1
  foreach ($c in 'PAINT'.ToCharArray()) { Keys @([byte]$c) }
  Shot 'pic-search' 1500
  Keys @($ESC); Start-Sleep -Milliseconds 300; Keys @($ESC)
  Start-Process $Exe -ArgumentList '--settings' -ErrorAction Continue; Start-Sleep 3; Keys @($DOWN); Shot 'pic-settings' 1500
}
finally {
  Get-ChildItem $data -File | Copy-Item -Destination $Out -ErrorAction Continue
}
