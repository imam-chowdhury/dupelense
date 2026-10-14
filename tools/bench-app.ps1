param(
    [Parameter(Mandatory)][string]$Dir,
    [Parameter(Mandatory)][string]$Label,
    [string]$AppArgs = "",
    [int]$Runs = 3,
    [string]$Exe = "C:\Users\ihc\Documents\Clone PictureEcho\dist\DupeLens\dupelens.exe"
)
# Drives the real app (UI window present) through a scan using its automation flags and samples the
# process every 50 ms for peak private bytes / working set. Prints median/min/max over the runs.
$ws = "C:\Users\ihc\Documents\Clone PictureEcho"
$rows = @()
for ($i = 1; $i -le $Runs; $i++) {
    $data = "$ws\bench\appdata-bench"
    if (Test-Path $data) { Get-ChildItem $data -Recurse -Force | Remove-Item -Force -Recurse -ErrorAction SilentlyContinue }
    $trace = "$ws\bench\app-trace.txt"; Set-Content $trace "" -Encoding utf8
    $psi = New-Object Diagnostics.ProcessStartInfo $Exe, "--scan `"$Dir`" $AppArgs --quit-when-done"
    $psi.UseShellExecute = $false
    $psi.Environment["DUPELENS_DATA"] = $data
    $psi.Environment["DUPELENS_TRACE"] = $trace
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = [Diagnostics.Process]::Start($psi)
    $peakPriv = 0; $peakWs = 0
    while (-not $p.HasExited -and $sw.Elapsed.TotalSeconds -lt 180) {
        try { $p.Refresh(); $peakPriv = [math]::Max($peakPriv, $p.PrivateMemorySize64); $peakWs = [math]::Max($peakWs, $p.WorkingSet64) } catch {}
        Start-Sleep -Milliseconds 50
    }
    if (-not $p.HasExited) { $p.Kill() }
    $t = Get-Content $trace
    $get = { param($k) ($t | Where-Object { $_ -match "`t$k`t" } | Select-Object -First 1) -split "`t" | Select-Object -Last 1 }
    $rows += [pscustomobject]@{
        Run = $i
        ScanMs = [double](& $get "scan_done_ms")
        PeakPrivMiB = [math]::Round($peakPriv / 1MB, 1)
        PeakWsMiB = [math]::Round($peakWs / 1MB, 1)
        LoopIntervals = (& $get "loop_interval_ms_p50_p95_p99_max")
        CancelAckMs = (& $get "cancel_ui_ack_ms")
        CancelStopMs = (& $get "cancel_to_engine_stop_ms")
        TotalMs = [math]::Round($sw.Elapsed.TotalMilliseconds, 0)
    }
}
"[$Label]"
$rows | Format-Table -AutoSize | Out-String -Width 220
$s = ($rows | Where-Object { $_.ScanMs } | ForEach-Object ScanMs | Sort-Object)
if ($s.Count) { "scan time median {0:N0} ms (min {1:N0}, max {2:N0}, n={3}); peak private median {4} MiB; peak WS median {5} MiB" -f $s[[int][math]::Floor(($s.Count - 1) / 2)], $s[0], $s[-1], $s.Count, (($rows | Sort-Object PeakPrivMiB)[[int][math]::Floor(($rows.Count - 1) / 2)].PeakPrivMiB), (($rows | Sort-Object PeakWsMiB)[[int][math]::Floor(($rows.Count - 1) / 2)].PeakWsMiB) }
