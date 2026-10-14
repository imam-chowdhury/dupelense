# Minimal Win32 UI automation helpers for verifying the real running app (screenshots + mouse/keyboard).
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
if (-not ('UiProbe' -as [type])) {
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class UiProbe {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowTextLength(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hgt, bool repaint);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int data, UIntPtr extra);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(int x, int y);
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint f);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  public static IntPtr FindFor(uint target) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => { uint pid; GetWindowThreadProcessId(h, out pid);
      if (pid == target && IsWindowVisible(h) && GetWindowTextLength(h) > 0) { found = h; return false; } return true; }, IntPtr.Zero);
    return found;
  }
}
'@
}
function Get-AppWindow([int]$ProcId) { [UiProbe]::FindFor([uint32]$ProcId) }
function Set-AppWindow($h, [int]$x = 40, [int]$y = 40, [int]$w = 1240, [int]$hgt = 800) {
    [UiProbe]::ShowWindow($h, 9) | Out-Null
    [UiProbe]::MoveWindow($h, $x, $y, $w, $hgt, $true) | Out-Null
    # keep the test window above everything so synthetic input can only land on it
    [UiProbe]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero); [UiProbe]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
    [UiProbe]::SetWindowPos($h, [IntPtr](-1), $x, $y, $w, $hgt, 0x0040) | Out-Null
    [UiProbe]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Milliseconds 400
}
function Assert-Ours($h, [int]$sx, [int]$sy) {
    $top = [UiProbe]::GetAncestor([UiProbe]::WindowFromPoint($sx, $sy), 2)
    if ($top -ne $h) { throw "Refusing to send input: window under ($sx,$sy) is not the DupeLens window" }
}
function Get-Rect($h) { $r = New-Object UiProbe+RECT; [UiProbe]::GetWindowRect($h, [ref]$r) | Out-Null; $r }
function Save-Shot($h, [string]$path) {
    $r = Get-Rect $h
    $w = $r.Right - $r.Left; $hh = $r.Bottom - $r.Top
    $bmp = New-Object System.Drawing.Bitmap $w, $hh
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    [UiProbe]::PrintWindow($h, $hdc, 2) | Out-Null
    $g.ReleaseHdc($hdc)
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
}
# click at window-relative coordinates (physical pixels)
function Click-At($h, [int]$x, [int]$y) {
    $r = Get-Rect $h
    Assert-Ours $h ($r.Left + $x) ($r.Top + $y)
    [UiProbe]::SetCursorPos($r.Left + $x, $r.Top + $y) | Out-Null
    Start-Sleep -Milliseconds 60
    Assert-Ours $h ($r.Left + $x) ($r.Top + $y)
    [UiProbe]::mouse_event(0x2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 40
    [UiProbe]::mouse_event(0x4, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 250
}
function Scroll-At($h, [int]$x, [int]$y, [int]$delta) {
    $r = Get-Rect $h
    Assert-Ours $h ($r.Left + $x) ($r.Top + $y)
    [UiProbe]::SetCursorPos($r.Left + $x, $r.Top + $y) | Out-Null
    [UiProbe]::mouse_event(0x800, 0, 0, $delta, [UIntPtr]::Zero); Start-Sleep -Milliseconds 120
}
function Send-Keys([string]$keys) { [System.Windows.Forms.SendKeys]::SendWait($keys); Start-Sleep -Milliseconds 200 }
