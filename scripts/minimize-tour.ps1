# Part of desktop-tour.ps1 -Minimize: windows going into the Dock and coming
# back, filmed frame by frame. Dot-sourced: uses that script's functions.
Add-Type -ReferencedAssemblies System.Drawing.Common, System.Drawing.Primitives, System.Threading, System.Threading.Thread, System.Collections, System.Runtime -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Threading;
public static class Film {
  [DllImport("gdi32.dll")] static extern bool BitBlt(IntPtr d, int x, int y, int w, int h, IntPtr s, int sx, int sy, uint op);
  [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr h);
  [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr h, IntPtr dc);
  [DllImport("user32.dll")] static extern bool SystemParametersInfo(uint a, uint n, ref ANIM v, uint f);
  [StructLayout(LayoutKind.Sequential)] struct ANIM { public uint size; public int on; }
  static List<Bitmap> frames; static List<double> at; static Thread thread; static volatile bool stop;
  static Stopwatch clock;
  public static void Start(int w, int h, int max) {
    frames = new List<Bitmap>(); at = new List<double>(); stop = false;
    for (int i = 0; i < max; i++) frames.Add(new Bitmap(w, h, PixelFormat.Format24bppRgb));
    clock = Stopwatch.StartNew();
    thread = new Thread(() => {
      IntPtr screen = GetDC(IntPtr.Zero);
      foreach (var b in frames) {
        if (stop) break;
        using (var g = Graphics.FromImage(b)) {
          IntPtr dc = g.GetHdc();
          BitBlt(dc, 0, 0, w, h, screen, 0, 0, 0x40CC0020); // SRCCOPY | CAPTUREBLT
          g.ReleaseHdc(dc);
        }
        at.Add(clock.Elapsed.TotalMilliseconds);
        Thread.Sleep(4);
      }
      ReleaseDC(IntPtr.Zero, screen);
    });
    thread.Priority = ThreadPriority.AboveNormal;
    thread.Start();
  }
  public static double Now() { return clock.Elapsed.TotalMilliseconds; }
  public static int Stop(string prefix, double from, ImageCodecInfo codec, EncoderParameters q) {
    stop = true; thread.Join();
    for (int i = 0; i < at.Count; i++)
      if (at[i] >= from - 40) frames[i].Save(string.Format("{0}-{1:0000}.jpg", prefix, Math.Max(0, at[i] - from)), codec, q);
    foreach (var b in frames) b.Dispose();
    return at.Count;
  }
  public static bool Native() {
    var a = new ANIM(); a.size = 8;
    SystemParametersInfo(0x48, 8, ref a, 0);
    return a.on != 0;
  }
}
'@

$Out = (Resolve-Path $Out).Path
function Note([string]$text) { $text | Tee-Object -Append (Join-Path $Out 'minimize.txt') | Out-Host }
# Films the desktop for `ms` after `act`, times counted from the act.
function Film([string]$name, [scriptblock]$act, [int]$ms = 1000) {
  [Film]::Start($W, $H, 90); Start-Sleep -Milliseconds 120
  $t = [Film]::Now(); & $act; Start-Sleep -Milliseconds $ms
  $n = [Film]::Stop((Join-Path $Out $name), $t, $jpeg, $quality)
  Note "$name`: $n frames"
  Start-Sleep -Milliseconds 700
}
function Tap([int]$x, [int]$y) { [Desk]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 40; [Desk]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero) }
function Front { [void](New-Object -ComObject WScript.Shell).AppActivate($note.Id); Start-Sleep 1 }

Note "Windows' minimize animation with macRust running: $([Film]::Native())"
Get-Process regedit, mspaint, notepad -ErrorAction SilentlyContinue | Stop-Process -Force
$file = Join-Path $env:USERPROFILE 'Documents\Packing list.txt'
"Packing list`r`n`r`nTent, sleeping bags, two mats`r`nStove, gas, matches`r`nMap and compass`r`nRain jackets`r`nCoffee`r`n`r`nTrain leaves Friday 18:40, platform 3" | Set-Content $file
$note = Start-Process notepad.exe "`"$file`"" -PassThru; Start-Sleep 3
Front; [Desk]::PlaceFront(300, 140, 900, 620); Start-Sleep 2
Shot 'before'
$dock = $H - 40

Point ([Desk]::DockTile(3)) $dock; Start-Sleep 1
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
Point ([Desk]::DockTile(3)) $dock; Start-Sleep 1
Film 'turn' { Tap; Start-Sleep -Milliseconds 260; Tap } 1200
Shot 'turned'
if (-not ([Desk]::Windows() -match 'foreground: Notepad')) { Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1; Tap; Start-Sleep 2 }
Front; Keys @(0x5B, $UP); Start-Sleep 1
Point ([Desk]::DockTile(3)) $dock; Start-Sleep 1
Film 'max-in' { Tap }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'max-out' { Tap }
Shot 'max-back'

# The other effect, switched while running.
(Get-Content (Join-Path $data 'settings.txt')) -replace '^minimize_effect = .*', 'minimize_effect = scale' | Set-Content (Join-Path $data 'settings.txt')
Start-Process $Exe -ArgumentList '--settings'; Start-Sleep 3
Keys @($DOWN); Shot 'settings-dock'
Keys @($CTRL, 0x57); Start-Sleep 1; Front
[Desk]::PlaceFront(300, 140, 900, 620); Start-Sleep 1

Point ([Desk]::DockTile(3)) $dock; Start-Sleep 1
Film 'scale-in' { Tap }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'scale-out' { Tap }

# The report has the trace of every run: the last item but one of the menu.
Click 20 12; Start-Sleep 1; Keys @($UP); Keys @($UP); Shot 'report-item'; Keys @($ENTER); Start-Sleep 5
Copy-Item (Join-Path $data '*') $Out -Recurse -Force -ErrorAction Continue

# Windows gets its animation back, however macRust ends.
[Desk]::ClearDesk()
Click 20 12; Start-Sleep 1; Keys @($UP); Keys @($ENTER); Start-Sleep 5
Note "after Quit: running $(-not $shell.HasExited), animation $([Film]::Native())"
if (-not $shell.HasExited) { $shell | Stop-Process -Force; Start-Sleep 4 }
$shell = Start-Process $Exe -PassThru; Start-Sleep 8
Note "started again: animation $([Film]::Native())"
$shell | Stop-Process -Force; Start-Sleep 4
Note "after a kill: animation $([Film]::Native())"
