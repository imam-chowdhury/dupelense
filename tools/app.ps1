# Launch / stop helpers for testing the packaged app with an isolated data folder.
$script:WS = "C:\Users\ihc\Documents\Clone PictureEcho"
function Start-App([string]$Data, [string]$Trace = "", [string]$ExeArgs = "", [string]$Exe = "$script:WS\dist\DupeLens\dupelens.exe") {
    $psi = New-Object Diagnostics.ProcessStartInfo $Exe, $ExeArgs
    $psi.UseShellExecute = $false
    $psi.Environment["DUPELENS_DATA"] = $Data
    if ($Trace) { $psi.Environment["DUPELENS_TRACE"] = $Trace }
    [Diagnostics.Process]::Start($psi)
}
function Wait-Window($p, [int]$TimeoutSec = 15) {
    $h = [IntPtr]::Zero; $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt $TimeoutSec -and $h -eq [IntPtr]::Zero) { $h = Get-AppWindow $p.Id; Start-Sleep -Milliseconds 10 }
    $h
}
function Stop-App($p) { if ($p -and -not $p.HasExited) { $p.CloseMainWindow() | Out-Null; if (-not $p.WaitForExit(4000)) { $p.Kill() } } }
