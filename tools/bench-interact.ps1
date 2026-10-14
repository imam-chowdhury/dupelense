param([int]$Groups = 1000, [int]$Reps = 5)
# Drives the real app through UI Automation with a synthetic result list and reads the in-app callback timings.
$ws = "C:\Users\ihc\Documents\Clone PictureEcho"
. "$ws\tools\ui.ps1"; . "$ws\tools\uia.ps1"; . "$ws\tools\app.ps1"
$data = "$ws\bench\appdata-synth2"; if (Test-Path $data) { Get-ChildItem $data -Recurse -Force | Remove-Item -Force -Recurse }
$trace = "$ws\bench\interact-trace.txt"; Set-Content $trace "" -Encoding utf8
$psi = New-Object Diagnostics.ProcessStartInfo "$ws\dist\DupeLens\dupelens.exe"
$psi.UseShellExecute = $false
$psi.Environment["DUPELENS_DATA"] = $data; $psi.Environment["DUPELENS_TRACE"] = $trace; $psi.Environment["DUPELENS_SYNTHETIC"] = "$Groups"
$p = [Diagnostics.Process]::Start($psi)
$h = Wait-Window $p; Set-AppWindow $h 40 40 1240 800; Start-Sleep -Seconds 2
$reviewName = "Review and remove" + [char]0x2026
$root = Get-UiaRoot $p.Id
foreach ($i in 1..$Reps) { Invoke-Uia $root "Choose files to remove"; Start-Sleep -Milliseconds 500; Invoke-Uia $root "Clear"; Start-Sleep -Milliseconds 500 }
Invoke-Uia $root "Choose files to remove"; Start-Sleep -Milliseconds 600
foreach ($i in 1..$Reps) { Invoke-Uia $root $reviewName; Start-Sleep -Milliseconds 900; Invoke-Uia $root "Cancel"; Start-Sleep -Milliseconds 400 }
Invoke-Uia $root "Clear"; Start-Sleep -Milliseconds 500
$root = Get-UiaRoot $p.Id
foreach ($i in 1..$Reps) {
    $c = Get-UiaAll $root | Where-Object { $_.Current.ControlType.ProgrammaticName -eq "ControlType.CheckBox" -and $_.Current.Name -like "Select*" } | Select-Object -First 1
    if ($c) { $ip = $c.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern); $ip.Invoke(); Start-Sleep -Milliseconds 400; $ip.Invoke(); Start-Sleep -Milliseconds 400 }
}
foreach ($pg in "History", "Similar pictures", "Settings", "Scan") { Invoke-Uia $root $pg; Start-Sleep -Milliseconds 400; $root = Get-UiaRoot $p.Id }
Stop-App $p
$lines = Get-Content $trace | Where-Object { $_ -match "callback_" }
$byName = $lines | ForEach-Object { $f = $_ -split "`t"; [pscustomobject]@{ Name = $f[1]; Ms = [double]$f[2] } } | Group-Object Name
"--- {0} groups ({1} rows), {2} repetitions: in-app callback time (ms) ---" -f $Groups, ($Groups * 4), $Reps
foreach ($g in $byName) {
    $s = $g.Group.Ms | Sort-Object
    "{0,-30} median {1,8:N3}  p95 {2,8:N3}  max {3,8:N3}  n={4}" -f $g.Name, $s[[int][math]::Floor(($s.Count - 1) / 2)], $s[[int][math]::Min($s.Count - 1, [math]::Ceiling(($s.Count - 1) * 0.95))], $s[-1], $s.Count
}
