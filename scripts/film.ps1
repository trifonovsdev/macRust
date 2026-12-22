# Films the desktop frame by frame. Dot-sourced by the tours: uses the functions
# of desktop-tour.ps1 and their own `Note`.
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

$film = [System.Drawing.Imaging.EncoderParameters]::new(1)
$film.Param[0] = [System.Drawing.Imaging.EncoderParameter]::new([System.Drawing.Imaging.Encoder]::Quality, [long]75)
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
