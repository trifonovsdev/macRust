# Part of desktop-tour.ps1 -Placement: real programs go into the Dock and back
# by every route, maximized, snapped and plain, and must come back as they
# were. Dot-sourced: uses that script's functions.
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
public static class Place {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int l, t, r, b; }
  [StructLayout(LayoutKind.Sequential)] struct Msg { public IntPtr h; public uint m; public IntPtr w, l; public uint t; public int x, y; }
  delegate void Hook(IntPtr hook, uint ev, IntPtr h, int obj, int child, uint thread, uint time);
  delegate bool EnumProc(IntPtr h, IntPtr p);
  [DllImport("user32.dll")] static extern IntPtr SetWinEventHook(uint a, uint b, IntPtr mod, Hook f, uint pid, uint tid, uint flags);
  [DllImport("user32.dll")] static extern int GetMessage(out Msg m, IntPtr h, uint a, uint b);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, uint f);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsWindowArranged(IntPtr h);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr p);
  [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, uint c);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hh, bool p);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out int v, int n);
  static List<string> log = new List<string>(); static DateTime zero; static Hook keep;
  static string Class(IntPtr h) { var s = new StringBuilder(100); GetClassName(h, s, 100); return s.ToString(); }
  static string Rect(IntPtr h) { R r; GetWindowRect(h, out r); return r.l + "," + r.t + " " + (r.r - r.l) + "x" + (r.b - r.t); }
  static void Seen(IntPtr hook, uint ev, IntPtr h, int obj, int child, uint thread, uint time) {
    if (h == IntPtr.Zero || obj != 0 || child != 0 || GetAncestor(h, 2) != h) return;
    string what = ev == 3 ? "front" : ev == 0x16 ? "minimize" : ev == 0x17 ? "restore" : ev == 0x800B ? "move" : ev == 0x8017 ? "cloak" : ev == 0x8018 ? "uncloak" : ev == 0x8002 ? "show" : ev == 0x8003 ? "hide" : null;
    if (what == null) return;
    var c = Class(h);
    if ((ev == 0x800B || ev == 0x8002) && (!IsWindowVisible(h) || c == "macRustSurface")) return;
    lock (log) log.Add(string.Format("{0,6:0} {1,-8} {2} {3} {4}", (DateTime.UtcNow - zero).TotalMilliseconds, what, c, Rect(h), IsIconic(h) ? "minimized" : IsZoomed(h) ? "maximized" : ""));
  }
  public static void Watch() {
    var t = new Thread(() => {
      keep = Seen;
      SetWinEventHook(3, 3, IntPtr.Zero, keep, 0, 0, 0); SetWinEventHook(0x16, 0x17, IntPtr.Zero, keep, 0, 0, 0);
      SetWinEventHook(0x8002, 0x8018, IntPtr.Zero, keep, 0, 0, 0);
      Msg m; while (GetMessage(out m, IntPtr.Zero, 0, 0) > 0) { }
    });
    t.IsBackground = true; t.Start();
  }
  public static void Begin() { lock (log) { log.Clear(); zero = DateTime.UtcNow; } }
  public static string[] End() { lock (log) return log.ToArray(); }
  // The biggest ordinary window of these processes.
  public static IntPtr Main(uint[] pids) {
    IntPtr best = IntPtr.Zero; long size = 0;
    EnumWindows((h, p) => {
      uint pid; GetWindowThreadProcessId(h, out pid);
      if (Array.IndexOf(pids, pid) < 0 || !IsWindowVisible(h) || GetWindow(h, 4) != IntPtr.Zero) return true;
      R r; GetWindowRect(h, out r); long a = (long)(r.r - r.l) * (r.b - r.t);
      if (a > size) { size = a; best = h; }
      return true;
    }, IntPtr.Zero);
    return best;
  }
  public static string State(IntPtr h) {
    int c; DwmGetWindowAttribute(h, 14, out c, 4);
    return (IsIconic(h) ? "minimized" : IsZoomed(h) ? "maximized" : IsWindowArranged(h) ? "snapped" : "plain") + " " + Rect(h) + (c != 0 ? " cloaked" : "");
  }
  public static void Move(IntPtr h, int x, int y, int w, int hh) { MoveWindow(h, x, y, w, hh, true); }
  public static void Put(IntPtr h, string state) {
    ShowWindow(h, 9); Thread.Sleep(300); if (IsZoomed(h)) { ShowWindow(h, 9); Thread.Sleep(300); }
    MoveWindow(h, 413, 157, 1010, 640, true); Thread.Sleep(300);
    SetForegroundWindow(h);
    if (state == "maximized") ShowWindow(h, 3);
    Thread.Sleep(500);
  }
}
'@

. (Join-Path $PSScriptRoot 'film.ps1')

$Out = (Resolve-Path $Out).Path
$shell | Stop-Process -Force; Start-Sleep 2
Get-Process regedit, mspaint, notepad -ErrorAction SilentlyContinue | Stop-Process -Force
[Place]::Watch(); [Film]::MotionOn()
$log = Join-Path $Out 'placement.txt'; $all = Join-Path $Out 'moves.txt'
function Say([string]$t) { $t | Tee-Object -Append $log | Out-Host }
function Note([string]$t) { Say $t }
$tmp = $env:RUNNER_TEMP
function Fetch([string]$url, [string]$to) {
  try { Invoke-WebRequest $url -MaximumRetryCount 3 -RetryIntervalSec 5 -OutFile "$tmp\$to.zip"; Expand-Archive "$tmp\$to.zip" "$tmp\$to" -Force; $true } catch { Say "no $to`: $_"; $false }
}
$ProgressPreference = 'SilentlyContinue'
# One program for each run: they do not disturb each other then.
$only = $env:PLACEMENT_APP; $apps = @()
if ($only -eq 'notepad') { $apps += @{ name = 'notepad'; exe = "$env:WINDIR\System32\notepad.exe"; args = @() } }
$edge = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
if ($only -eq 'msedge') { $apps += @{ name = 'msedge'; exe = $edge; args = @('--no-first-run', '--new-window', "--user-data-dir=$tmp\edge", 'about:blank') } }
if ($only -eq 'Telegram' -and (Fetch 'https://telegram.org/dl/desktop/win64_portable' 'telegram')) { $apps += @{ name = 'Telegram'; exe = "$tmp\telegram\Telegram\Telegram.exe"; args = @() } }
if ($only -eq 'Code' -and (Fetch 'https://update.code.visualstudio.com/latest/win32-x64-archive/stable' 'vscode')) { $apps += @{ name = 'Code'; exe = "$tmp\vscode\Code.exe"; args = @('--disable-workspace-trust', '--skip-welcome', "--user-data-dir=$tmp\code") } }

# Comes back in its normal size and somewhere else, as Telegram did once.
@'
using System; using System.Drawing; using System.Windows.Forms;
class Drops : Form {
  bool away; FormWindowState was;
  Drops() { Text = "Drops"; BackColor = Color.SteelBlue; Font = new Font("Segoe UI", 40); Controls.Add(new Label { Text = "Drops", AutoSize = true, ForeColor = Color.White, Left = 40, Top = 40 }); }
  protected override void OnResize(EventArgs e) {
    base.OnResize(e);
    if (WindowState == FormWindowState.Minimized) { away = true; return; }
    if (away) { away = false; BeginInvoke((Action)(() => { WindowState = FormWindowState.Normal; Bounds = new Rectangle(90, 80, 720, 517); })); }
  }
  [STAThread] static void Main() { Application.Run(new Drops()); }
}
'@ | Set-Content "$tmp\Drops.cs"
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe "/out:$tmp\Drops.exe" "$tmp\Drops.cs" | Out-Host
if ($only -eq 'Drops') { $apps += @{ name = 'Drops'; exe = "$tmp\Drops.exe"; args = @() } }

$dock = $H - 40; $bad = 0; $ran = 0
function Snap { foreach ($n in 1..3) { Keys @(0x5B, $LEFT); Start-Sleep 1; Keys @($ESC); Start-Sleep -Milliseconds 500; if ([Place]::State($win) -like 'snapped*') { return } } }
function Tap { [Desk]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 40; [Desk]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero) }
# Something maximized behind it all: nothing there may move.
$behind = Start-Process regedit.exe -PassThru
Start-Sleep 2; $behind.Refresh(); [Place]::Put($behind.MainWindowHandle, 'maximized')

foreach ($app in $apps) {
  "$($app.name)|exe|$($app.exe)" | Set-Content (Join-Path $data 'dock.txt')
  $argv = @{}; if ($app.args.Count) { $argv.ArgumentList = $app.args }
  Start-Process $app.exe @argv
  foreach ($n in 1..30) {
    Start-Sleep 2
    $win = [Place]::Main([uint32[]]@((Get-Process $app.name -ErrorAction SilentlyContinue).Id))
    if ($win -ne [IntPtr]::Zero) { break }
  }
  Start-Sleep 5
  $shell = Start-Process $Exe -PassThru; Start-Sleep 7
  $win = [Place]::Main([uint32[]]@((Get-Process $app.name -ErrorAction SilentlyContinue).Id))
  Say "== $($app.name): $([Place]::State($win))"
  if ($win -eq [IntPtr]::Zero) { $bad++; Shot "$($app.name)-missing"; continue }
  # Where Drops was before a minimize behind our back is only a guess, and a
  # half of the screen it has given up itself is not taken back.
  $drops = $app.name -eq 'Drops'
  foreach ($state in 'maximized', 'plain', 'snapped') {
    if ($drops -and $state -eq 'snapped') { continue }
    [Place]::Put($win, $state)
    if ($state -eq 'snapped') { Snap }
    Start-Sleep 1
    Shot "$($app.name)-$state" 0
    foreach ($route in 'tile', 'icon', 'system', 'late', 'twice', 'turn', 'switcher') {
      if ($drops -and $state -eq 'plain' -and $route -in 'system', 'late') { continue }
      if ($route -eq 'late') {
        # In front in one place, then put into another just before it goes.
        [Place]::Put($win, 'plain'); Start-Sleep 2
        if ($state -eq 'maximized') { [void][Film]::ShowWindow($win, 3) } elseif ($state -eq 'snapped') { Keys @(0x5B, $LEFT) } else { [Place]::Move($win, 700, 90, 800, 700) }
        Start-Sleep -Milliseconds 400
      }
      $before = [Place]::State($win)
      $icon = [Desk]::DockTile(1)
      [Place]::Begin()
      if ($route -in 'system', 'late') { [void][Place]::PostMessage($win, 0x112, [IntPtr]0xF020, [IntPtr]::Zero) } else { Point $icon $dock; Tap }
      if ($route -eq 'turn') { Start-Sleep -Milliseconds 200 } else { Start-Sleep -Milliseconds 1300 }
      $mid = [Place]::State($win)
      switch ($route) {
        'tile' { Point ([Desk]::DockTile(-2)) $dock; Tap }
        'twice' { Point ([Desk]::DockTile(1)) $dock; Tap; Start-Sleep -Milliseconds 110; Tap }
        'switcher' { Keys @($ALT, $TAB) }
        default { Point ([Desk]::DockTile(1)) $dock; Tap }
      }
      Start-Sleep -Milliseconds 1900
      $after = [Place]::State($win); $ran++
      # Two clicks may put it away again.
      if ($route -eq 'twice' -and $after -like 'minimized*') { Point ([Desk]::DockTile(1)) $dock; Tap; Start-Sleep -Milliseconds 1500; $after = [Place]::State($win) }
      $front = [Place]::GetForegroundWindow() -eq $win
      $ok = $before -eq $after -and $front
      if (-not $ok) { $bad++ }
      Say "$(if ($ok) { 'ok ' } else { 'BAD' }) $($app.name) $state $route`: $before -> $mid -> $after$(if (-not $front) { ', not in front' })"
      "#### $($app.name) $state $route $(if (-not $ok) { 'BAD' })`n" + ([Place]::End() -join "`n") | Add-Content $all
      if (-not $ok) { Shot "$($app.name)-$state-$route-bad" 0; [Place]::Put($win, $state); if ($state -eq 'snapped') { Snap } }
    }
    if ($state -eq 'maximized' -or $drops) {
      Point ([Desk]::DockTile(1)) $dock; Start-Sleep 1
      Film "$($app.name)-$state-in" { Tap } 900
      Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
      Film "$($app.name)-$state-out" { Tap } 1500
    }
  }
  Point 200 300
  Click 20 12; Start-Sleep 1; Keys @($UP); Keys @($UP); Keys @($ENTER); Start-Sleep 4
  Copy-Item (Join-Path $data 'report/events.txt') (Join-Path $Out "$($app.name)-events.txt") -ErrorAction Continue
  Copy-Item (Join-Path $data 'log.txt') (Join-Path $Out "$($app.name)-log.txt") -ErrorAction Continue
  [Desk]::CloseFinders()
  $shell | Stop-Process -Force; Start-Sleep 3
  Get-Process $app.name -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
}
Say "$bad of $ran came back changed"
if ($bad -or -not $ran) { throw "$bad of $ran came back changed" }
