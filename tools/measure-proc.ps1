param(
    [Parameter(Mandatory)][string]$Exe,
    [string]$ExeArgs = "",
    [hashtable]$Env = @{},
    [int]$Runs = 5,
    [int]$SettleSeconds = 10,
    [int]$IdleWindowSeconds = 5
)
# Measures a release GUI process: time to first visible titled top-level window, private bytes,
# working set, idle CPU %, process-tree totals. Uses Process.Start (Start-Process adds large noise).
if (-not ('WinProbe' -as [type])) {
    Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class WinProbe {
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern int GetWindowTextLength(IntPtr h);
  public static bool HasVisibleWindow(uint target) {
    bool found = false;
    EnumWindows((h, l) => { uint pid; GetWindowThreadProcessId(h, out pid);
      if (pid == target && IsWindowVisible(h) && GetWindowTextLength(h) > 0) { found = true; return false; } return true; }, IntPtr.Zero);
    return found;
  }
}
'@
}
$results = @()
for ($r = 1; $r -le $Runs; $r++) {
    $psi = New-Object Diagnostics.ProcessStartInfo $Exe, $ExeArgs
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    foreach ($k in $Env.Keys) { $psi.Environment[$k] = $Env[$k] }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = [Diagnostics.Process]::Start($psi)
    $ttw = $null
    while ($sw.Elapsed.TotalSeconds -lt 30) {
        if ([WinProbe]::HasVisibleWindow([uint32]$p.Id)) { $ttw = $sw.Elapsed.TotalMilliseconds; break }
        Start-Sleep -Milliseconds 1
    }
    Start-Sleep -Seconds $SettleSeconds
    $p.Refresh()
    $cpu0 = $p.TotalProcessorTime.TotalSeconds
    Start-Sleep -Seconds $IdleWindowSeconds
    $p.Refresh()
    $cpu1 = $p.TotalProcessorTime.TotalSeconds
    $tree = @($p.Id) + (Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)" | ForEach-Object ProcessId)
    $priv = 0; $ws = 0
    foreach ($id in $tree) { $q = Get-Process -Id $id -ErrorAction SilentlyContinue; if ($q) { $priv += $q.PrivateMemorySize64; $ws += $q.WorkingSet64 } }
    $results += [pscustomobject]@{
        Run = $r
        TimeToWindowMs = [math]::Round($ttw, 0)
        PrivateMiB = [math]::Round($priv / 1MB, 1)
        WorkingSetMiB = [math]::Round($ws / 1MB, 1)
        IdleCpuPct = [math]::Round((($cpu1 - $cpu0) / $IdleWindowSeconds) * 100 / [Environment]::ProcessorCount, 3)
        ProcCount = $tree.Count
    }
    Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
    $stdout = $p.StandardOutput.ReadToEnd()
    if ($stdout) { $stdout.Trim() -split "`n" | ForEach-Object { "  stdout: $_" } }
    Start-Sleep -Milliseconds 400
}
$results | Format-Table -AutoSize
$s = $results.TimeToWindowMs | Sort-Object
"TimeToWindow median={0} min={1} max={2} ms" -f $s[[int][math]::Floor(($s.Count-1)/2)], $s[0], $s[-1]
