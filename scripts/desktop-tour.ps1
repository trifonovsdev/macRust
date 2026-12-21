# Drives a real macRust on a disposable Windows desktop and photographs every
# surface. For CI runners only: it moves the mouse, types and opens programs.
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Out)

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
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  delegate bool EnumProc(IntPtr h, IntPtr p);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr p);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  [StructLayout(LayoutKind.Sequential)] struct R { public int l, t, r, b; }
  static string Name(IntPtr h) {
    var c = new StringBuilder(200); GetClassName(h, c, 200);
    var t = new StringBuilder(200); GetWindowText(h, t, 200);
    R r; GetWindowRect(h, out r);
    return c + " \"" + t + "\" " + r.l + "," + r.t + " " + (r.r - r.l) + "x" + (r.b - r.t);
  }
  public static string Windows() {
    var o = new StringBuilder("foreground: " + Name(GetForegroundWindow()) + "\n");
    EnumWindows((h, p) => { if (IsWindowVisible(h)) o.Append("  " + Name(h) + "\n"); return true; }, IntPtr.Zero);
    return o.ToString();
  }
}
'@

[void][Desk]::SetProcessDPIAware()
Set-DisplayResolution -Width 1920 -Height 1080 -Force -ErrorAction Continue
Start-Sleep 2
$W = [Desk]::GetSystemMetrics(0); $H = [Desk]::GetSystemMetrics(1)
"screen $W x $H"
$script:n = 0

function Shot([string]$name, [int]$wait = 700) {
  Start-Sleep -Milliseconds $wait
  $b = [System.Drawing.Bitmap]::new($W, $H)
  $g = [System.Drawing.Graphics]::FromImage($b)
  $g.CopyFromScreen(0, 0, 0, 0, $b.Size); $g.Dispose()
  $file = '{0:d2}-{1}' -f $script:n++, $name
  $b.Save((Join-Path $Out "$file.png")); $b.Dispose()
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
"version = 8`nauto_update = false" | Set-Content (Join-Path $data 'settings.txt')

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
    Keys @($RIGHT); Keys @($DOWN); Shot 'regedit-edit'
    Keys @($RIGHT); Shot 'regedit-submenu'
    Keys @($ESC)
  }

  foreach ($x in 0.40, 0.5, 0.6) { Point ([int]($W * $x)) ($H - 40); Shot "dock-hover-$x" }
  Click ([int]($W * 0.5)) ($H - 40) -Right; Shot 'dock-menu'
  Keys @($ESC)
  Point ([int]($W / 2)) 400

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
  foreach ($v in 0x32, 0x33, 0x31) { Keys @($CTRL, $v); Shot ('finder-view-{0}' -f ($v - 0x30)) }
}
finally {
  Get-ChildItem $data -File | Copy-Item -Destination $Out -ErrorAction Continue
}
