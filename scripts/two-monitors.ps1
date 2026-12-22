# Part of desktop-tour.ps1 -TwoMonitors: a second, virtual monitor and
# everything macRust does with it. Dot-sourced: uses that script's functions.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class Mon {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct DEVMODE {
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName;
    public ushort dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra;
    public uint dmFields; public int x, y; public uint dmDisplayOrientation, dmDisplayFixedOutput;
    public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName;
    public ushort dmLogPixels; public uint dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency;
    public uint a, b, c, d, e, f, g, h;
  }
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct DEVICE {
    public int cb;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string name;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string text;
    public uint flags;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string id;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string key;
  }
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplayDevices(string d, uint i, ref DEVICE dd, uint f);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplaySettingsEx(string d, int mode, ref DEVMODE m, uint f);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int ChangeDisplaySettingsEx(string d, ref DEVMODE m, IntPtr h, uint f, IntPtr p);
  public static string List() {
    var o = new StringBuilder();
    for (uint i = 0; ; i++) {
      var dd = new DEVICE(); dd.cb = Marshal.SizeOf(dd);
      if (!EnumDisplayDevices(null, i, ref dd, 0)) break;
      var m = new DEVMODE(); m.dmSize = (ushort)Marshal.SizeOf(m);
      bool on = EnumDisplaySettingsEx(dd.name, -1, ref m, 0);
      o.AppendFormat("{0} {1} flags {2:x} {3}\n", dd.name, dd.text, dd.flags, on ? m.x + "," + m.y + " " + m.dmPelsWidth + "x" + m.dmPelsHeight : "off");
    }
    return o.ToString();
  }
  // Position and size of the attached display that is not the primary.
  public static string Place(int x, int y, uint w, uint h) {
    for (uint i = 0; ; i++) {
      var dd = new DEVICE(); dd.cb = Marshal.SizeOf(dd);
      if (!EnumDisplayDevices(null, i, ref dd, 0)) return "no second display";
      if ((dd.flags & 1) == 0 || (dd.flags & 4) != 0) continue;
      var m = new DEVMODE(); m.dmSize = (ushort)Marshal.SizeOf(m);
      EnumDisplaySettingsEx(dd.name, -1, ref m, 0);
      m.x = x; m.y = y; m.dmPelsWidth = w; m.dmPelsHeight = h; m.dmFields = 0x20 | 0x80000 | 0x100000;
      return dd.name + ": " + ChangeDisplaySettingsEx(dd.name, ref m, IntPtr.Zero, 1, IntPtr.Zero);
    }
  }
}
'@

$Out = (Resolve-Path $Out).Path # The driver's tools below run in their own folder.
function Note([string]$text) { $text | Tee-Object -Append (Join-Path $Out 'monitors.txt') | Out-Host }
# Pushes the pointer down past the edge it is at, as a hand would.
function Push([int]$x, [int]$y) {
  Point $x ($y - 40)
  1..60 | ForEach-Object { [Desk]::mouse_event(1, 0, 12, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 12 }
  Start-Sleep 1
}

# A signed virtual display driver, on this throwaway machine only.
$zip = Join-Path $env:RUNNER_TEMP 'usbmmidd.zip'
Invoke-WebRequest 'https://www.amyuni.com/downloads/usbmmidd_v2.zip' -MaximumRetryCount 5 -RetryIntervalSec 10 -ConnectionTimeoutSeconds 20 -OutFile $zip
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne '629b51e9944762bae73948171c65d09a79595cf4c771a82ebc003fbba5b24f51') { throw 'The display driver download is not the expected file.' }
Expand-Archive $zip $env:RUNNER_TEMP -Force
Push-Location (Join-Path $env:RUNNER_TEMP 'usbmmidd_v2')
Note (./deviceinstaller64.exe install usbmmidd.inf usbmmidd | Out-String)
Note (./deviceinstaller64.exe enableidd 1 | Out-String)
Pop-Location
Start-Sleep 5
try { DisplaySwitch.exe /extend } catch { Note "extend: $_" }
Start-Sleep 5
Note ([Mon]::List())
Note "place: $([Mon]::Place($W, 0, 1600, 900))"; Start-Sleep 5
Note ([Mon]::List())
if ([Desk]::GetSystemMetrics(80) -lt 2) { throw 'No second monitor came up.' }
Shot 'two-start' 2000

# The second monitor at $X, $Y; its size is 1600 x 900.
function Round([string]$tag, [int]$X, [int]$Y) {
  $note = Start-Process notepad.exe -PassThru; Start-Sleep 3
  [Desk]::PlaceFront($X + 300, $Y + 200, 700, 420); Shot "$tag-window" 1500
  Click ($X + 1600 - 70) ($Y + 12); Shot "$tag-notes" 1500; Keys @($ESC); Start-Sleep 1
  Click ($X + 60) ($Y + 12); Shot "$tag-menu" 1200; Keys @($ESC); Start-Sleep 1
  Push ($X + 800) ($Y + 899); Shot "$tag-dock" 2000
  Point ($X + 800) ($Y + 860); Shot "$tag-dock-hover" 1200
  Click ($X + 800) ($Y + 860) -Right; Shot "$tag-dock-menu" 1200; Keys @($ESC); Start-Sleep 1
  Click ($X + 650) ($Y + 400)
  Keys @(0x5B, 0x26); Shot "$tag-maximized" 2000
  # Something that covers the second monitor only.
  $cover = "Add-Type -AssemblyName System.Windows.Forms; `$f = New-Object Windows.Forms.Form; `$f.FormBorderStyle = 'None'; `$f.StartPosition = 'Manual'; `$f.BackColor = 'DarkGreen'; `$f.Bounds = [Drawing.Rectangle]::new($X, $Y, 1600, 900); `$f.Add_Shown({ `$f.Activate() }); [void]`$f.ShowDialog()"
  $film = Start-Process powershell.exe -ArgumentList '-NoProfile', '-WindowStyle', 'Hidden', '-EncodedCommand', ([Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($cover))) -PassThru
  Start-Sleep 6; Shot "$tag-covered" 1500
  Click 900 300; Shot "$tag-covered-other-active" 1500
  $film | Stop-Process -Force; Start-Sleep 2
  Push ([int]($W / 2)) ($H - 1); Shot "$tag-dock-back" 2000
  $note | Stop-Process -Force -ErrorAction Continue
}
Round 'right' $W 0
Note "place: $([Mon]::Place(-1600, -200, 1600, 900))"; Start-Sleep 5
Note ([Mon]::List()); Shot 'two-left-start' 2000
Round 'left' -1600 -200

# The monitor with the Dock is unplugged.
Push -800 699; Shot 'unplug-before' 2000
Push-Location (Join-Path $env:RUNNER_TEMP 'usbmmidd_v2'); ./deviceinstaller64.exe enableidd 0 | Out-Null; Pop-Location
Start-Sleep 6; Shot 'unplug-after' 1500
Note ([Mon]::List())
