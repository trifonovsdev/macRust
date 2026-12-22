# Part of desktop-tour.ps1 -Minimize: windows going into the Dock and coming
# back, filmed frame by frame. Dot-sourced: uses that script's functions.
Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
public static class Film {
  [DllImport("gdi32.dll")] static extern bool BitBlt(IntPtr d, int x, int y, int w, int h, IntPtr s, int sx, int sy, uint op);
  [DllImport("gdi32.dll")] static extern IntPtr CreateCompatibleDC(IntPtr dc);
  [DllImport("gdi32.dll")] static extern IntPtr SelectObject(IntPtr dc, IntPtr o);
  [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr o);
  [DllImport("gdi32.dll")] static extern bool DeleteDC(IntPtr o);
  [DllImport("gdi32.dll")] static extern IntPtr CreateDIBSection(IntPtr dc, byte[] info, uint use, out IntPtr bits, IntPtr section, uint at);
  [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr h);
  [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr h, IntPtr dc);
  [DllImport("user32.dll")] static extern bool SystemParametersInfo(uint a, uint n, int[] v, uint f);
  static IntPtr[] maps, bits; static double[] at; static int count, w, h; static Thread thread; static volatile bool stop;
  static long zero;
  static byte[] Info() {
    var b = new byte[40];
    BitConverter.GetBytes(40).CopyTo(b, 0); BitConverter.GetBytes(w).CopyTo(b, 4); BitConverter.GetBytes(h).CopyTo(b, 8);
    b[12] = 1; b[14] = 32;
    return b;
  }
  public static double Now() { return (DateTime.UtcNow.Ticks - zero) / 10000.0; }
  public static void Start(int width, int height, int max) {
    w = width; h = height; count = 0; stop = false; zero = DateTime.UtcNow.Ticks;
    maps = new IntPtr[max]; bits = new IntPtr[max]; at = new double[max];
    for (int i = 0; i < max; i++) maps[i] = CreateDIBSection(IntPtr.Zero, Info(), 0, out bits[i], IntPtr.Zero, 0);
    thread = new Thread(Loop);
    thread.Priority = ThreadPriority.AboveNormal;
    thread.Start();
  }
  static void Loop() {
    IntPtr screen = GetDC(IntPtr.Zero), dc = CreateCompatibleDC(screen);
    for (; count < maps.Length && !stop; count++) {
      IntPtr old = SelectObject(dc, maps[count]);
      BitBlt(dc, 0, 0, w, h, screen, 0, 0, 0x40CC0020); // SRCCOPY | CAPTUREBLT
      SelectObject(dc, old);
      at[count] = Now();
      Thread.Sleep(4);
    }
    DeleteDC(dc); ReleaseDC(IntPtr.Zero, screen);
  }
  // Bitmaps named by the time since `from`, in ms.
  public static int Stop(string prefix, double from) {
    stop = true; thread.Join();
    int size = w * h * 4; var px = new byte[size]; var head = new byte[14];
    head[0] = 0x42; head[1] = 0x4D; head[10] = 54;
    BitConverter.GetBytes(54 + size).CopyTo(head, 2);
    for (int i = 0; i < maps.Length; i++) {
      if (i < count && at[i] >= from - 40) {
        Marshal.Copy(bits[i], px, 0, size);
        using (var f = File.Create(prefix + "-" + ((int)Math.Max(0, at[i] - from)).ToString("0000") + ".bmp")) {
          f.Write(head, 0, 14); f.Write(Info(), 0, 40); f.Write(px, 0, size);
        }
      }
      DeleteObject(maps[i]);
    }
    return count;
  }
  [DllImport("user32.dll", EntryPoint = "SystemParametersInfo")] static extern bool Set(uint a, uint n, IntPtr v, uint f);
  // A server has all motion off; a PC has it on.
  public static void MotionOn() { Set(0x1043, 0, (IntPtr)1, 0); SystemParametersInfo(0x49, 8, new int[] { 8, 1 }, 0); }
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out int v, int n);
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  public static string State(IntPtr h) { int c; DwmGetWindowAttribute(h, 14, out c, 4); return "cloaked " + c + ", minimized " + IsIconic(h); }
  public static bool Native() { var a = new int[] { 8, 0 }; SystemParametersInfo(0x48, 8, a, 0); return a[1] != 0; }
}
'@

$Out = (Resolve-Path $Out).Path
$film = [System.Drawing.Imaging.EncoderParameters]::new(1)
$film.Param[0] = [System.Drawing.Imaging.EncoderParameter]::new([System.Drawing.Imaging.Encoder]::Quality, [long]75)
function Note([string]$text) { $text | Tee-Object -Append (Join-Path $Out 'minimize.txt') | Out-Host }
# Films the desktop for `ms` after `act`, times counted from the act.
function Film([string]$name, [scriptblock]$act, [int]$ms = 1000) {
  [Film]::Start($W, $H, 90); Start-Sleep -Milliseconds 120
  $t = [Film]::Now(); & $act; Start-Sleep -Milliseconds $ms
  $n = [Film]::Stop((Join-Path $Out $name), $t)
  Get-ChildItem (Join-Path $Out "$name-*.bmp") | ForEach-Object {
    $b = [System.Drawing.Bitmap]::new($_.FullName); $b.Save(($_.FullName -replace 'bmp$', 'jpg'), $jpeg, $film); $b.Dispose()
    Remove-Item $_.FullName
  }
  Note "$name`: $n frames"
  Start-Sleep -Milliseconds 700
}
function Tap([int]$x, [int]$y) { [Desk]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 40; [Desk]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero) }
function Front { [void](New-Object -ComObject WScript.Shell).AppActivate($note.Id); Start-Sleep 1 }

# The tour has started macRust already; it reads the motion settings, and the
# Dock its apps, when it starts.
$shell | Stop-Process -Force; Start-Sleep 3
Get-Process regedit, mspaint, notepad -ErrorAction SilentlyContinue | Stop-Process -Force
[Film]::MotionOn()
Note "Windows' minimize animation before: $([Film]::Native())"
"Notepad|exe|$env:WINDIR\notepad.exe" | Set-Content (Join-Path $data 'dock.txt')
$shell = Start-Process $Exe -PassThru; Start-Sleep 10
Note "with macRust running: $([Film]::Native())"
$file = Join-Path $env:USERPROFILE 'Documents\Packing list.txt'
"Packing list`r`n`r`nTent, sleeping bags, two mats`r`nStove, gas, matches`r`nMap and compass`r`nRain jackets`r`nCoffee`r`n`r`nTrain leaves Friday 18:40, platform 3" | Set-Content $file
$note = Start-Process notepad.exe "`"$file`"" -PassThru; Start-Sleep 3
Front; [Desk]::PlaceFront(300, 140, 900, 620); Start-Sleep 2
Shot 'before'
# The Dock holds Apps, Notepad, Downloads and the Trash.
$dock = $H - 40

Point ([Desk]::DockTile(1)) $dock; Start-Sleep 1
Film 'dock-in' { Tap }
Shot 'in-dock'
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'dock-out' { Tap }
Shot 'back'
Point (1200 - 115) 156; Start-Sleep 1
Film 'button-in' { Tap }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'button-out' { Tap }
Point 700 60; Front
Film 'keys-in' { Keys @(0x5B, $DOWN) }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'keys-out' { Tap }
# Clicked again half way in.
Point ([Desk]::DockTile(1)) $dock; Start-Sleep 1
Film 'turn' { Tap; Start-Sleep -Milliseconds 260; Tap } 1200
Shot 'turned'
if (-not ([Desk]::Windows() -match 'foreground: Notepad')) { Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1; Tap; Start-Sleep 2 }
Front; Keys @(0x5B, $UP); Start-Sleep 1
Point ([Desk]::DockTile(1)) $dock; Start-Sleep 1
Film 'max-in' { Tap }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'max-out' { Tap }
Shot 'max-back'

Keys @(0x5B, $DOWN); Start-Sleep 1

# A browser draws itself on the graphics card.
Start-Process msedge.exe '--no-first-run --new-window about:version' -ErrorAction Continue; Start-Sleep 8
[Desk]::PlaceFront(260, 120, 1200, 760); Start-Sleep 2; Shot 'edge'
Point ([Desk]::DockTile(2)) $dock; Start-Sleep 1
Film 'edge-in' { Tap }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'edge-out' { Tap }
Shot 'edge-back'
Get-Process msedge -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 2

# Our own Finder goes the same way.
Start-Process $Exe -ArgumentList '--files'; Start-Sleep 5
[Desk]::PlaceFront(260, 120, 1300, 800); Start-Sleep 1
Keys @(0x5B, $DOWN); Start-Sleep 2; Shot 'finder-in-dock'
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'finder-out' { Tap }
Shot 'finder-back'; [Desk]::CloseFinders(); Start-Sleep 1

# The report has the trace of every run: the last item but one of the menu.
Click 20 12; Start-Sleep 1; Keys @($UP); Keys @($UP); Shot 'report-item'; Keys @($ENTER); Start-Sleep 5
Copy-Item (Join-Path $data '*') $Out -Recurse -Force -ErrorAction Continue

# Windows gets its animation back, however macRust ends.
[Desk]::ClearDesk()
Click 20 12; Start-Sleep 1; Keys @($UP); Keys @($ENTER); Start-Sleep 5
Note "after Quit: running $(-not $shell.HasExited), animation $([Film]::Native())"
if (-not $shell.HasExited) { $shell | Stop-Process -Force; Start-Sleep 4 }

# Minimized before macRust started: there is no picture of it.
# More than once: whether the program has drawn itself in time is a race.
$note.Refresh(); $pad = $note.MainWindowHandle
foreach ($name in 'old-out', 'old-again', 'old-third') {
  if ($name -ne 'old-out') { $shell | Stop-Process -Force; Start-Sleep 3 }
  Front; [Desk]::PlaceFront(300, 140, 900, 620); Start-Sleep 1
  [void][Film]::ShowWindow($pad, 6); Start-Sleep 1
  $shell = Start-Process $Exe -PassThru; Start-Sleep 8; Shot "$name-in-dock"
  Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
  Film $name { Tap }
  Note "back: $([Film]::State($pad))"
  Click 20 12; Start-Sleep 1; Keys @($UP); Keys @($UP); Keys @($ENTER); Start-Sleep 4
  Copy-Item (Join-Path $data 'report/events.txt') (Join-Path $Out "$name-events.txt") -ErrorAction Continue
}
# Killed while the window is behind its cloak.
[Desk]::CloseFinders(); Front
Point ([Desk]::DockTile(1)) $dock; Start-Sleep 1; Tap; Start-Sleep 2
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1; Tap; Start-Sleep -Milliseconds 150
Note "in the air: $([Film]::State($pad))"
$shell | Stop-Process -Force; Start-Sleep 4
Note "after a kill in the air: $([Film]::State($pad))"
Copy-Item (Join-Path $data 'log.txt') (Join-Path $Out 'old-log.txt') -ErrorAction Continue
"version = 9`nauto_update = false`nminimize_effect = scale" | Set-Content (Join-Path $data 'settings.txt')
$shell = Start-Process $Exe -PassThru; Start-Sleep 8
Note "started again: animation $([Film]::Native())"
Front; Point ([Desk]::DockTile(1)) $dock; Start-Sleep 1
Film 'scale-in' { Tap }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'scale-out' { Tap }
Click 20 12; Start-Sleep 1; Keys @($UP); Keys @($UP); Keys @($ENTER); Start-Sleep 5
Copy-Item (Join-Path $data 'report/events.txt') (Join-Path $Out 'scale-events.txt') -ErrorAction Continue
$shell | Stop-Process -Force; Start-Sleep 4
Note "after a kill: animation $([Film]::Native())"
