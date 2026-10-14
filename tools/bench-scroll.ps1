param(
    [int]$Groups = 100000,
    [int]$ScrollSeconds = 8,
    [int]$Runs = 3,
    [string]$Exe = "C:\Users\ihc\Documents\Clone PictureEcho\dist\DupeLens\dupelens.exe"
)
# Loads a synthetic result list (Groups x 3 files + a header each) into the real app, scrolls it programmatically at
# ~3600 px/s, and records event-loop interval statistics plus peak memory. Rows are virtualized and generated lazily.
$ws = "C:\Users\ihc\Documents\Clone PictureEcho"
for ($i = 1; $i -le $Runs; $i++) {
    $data = "$ws\bench\appdata-synth"
    if (Test-Path $data) { Get-ChildItem $data -Recurse -Force | Remove-Item -Force -Recurse -ErrorAction SilentlyContinue }
    $trace = "$ws\bench\scroll-trace.txt"; Set-Content $trace "" -Encoding utf8
    $psi = New-Object Diagnostics.ProcessStartInfo $Exe, ""
    $psi.UseShellExecute = $false
    $psi.Environment["DUPELENS_DATA"] = $data
    $psi.Environment["DUPELENS_TRACE"] = $trace
    $psi.Environment["DUPELENS_SYNTHETIC"] = "$Groups"
    $psi.Environment["DUPELENS_AUTOSCROLL"] = "$ScrollSeconds"
    $psi.Environment["DUPELENS_AUTOQUIT"] = "1"
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = [Diagnostics.Process]::Start($psi)
    $peakPriv = 0; $peakWs = 0
    while (-not $p.HasExited -and $sw.Elapsed.TotalSeconds -lt 120) {
        try { $p.Refresh(); $peakPriv = [math]::Max($peakPriv, $p.PrivateMemorySize64); $peakWs = [math]::Max($peakWs, $p.WorkingSet64) } catch {}
        Start-Sleep -Milliseconds 50
    }
    if (-not $p.HasExited) { $p.Kill() }
    $t = Get-Content $trace
    $loop = ($t | Where-Object { $_ -match "scroll_loop_interval" } | Select-Object -First 1) -split "`t" | Select-Object -Last 1
    "run {0}: groups={1} rows={2} peak private {3:N1} MiB, peak WS {4:N1} MiB, 16ms-scroll loop intervals p50/p95/p99/max = {5}" -f $i, $Groups, ($Groups * 4), ($peakPriv / 1MB), ($peakWs / 1MB), $loop
}
