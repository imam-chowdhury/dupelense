# Captures screenshots of the REAL running app (PrintWindow) for the docs. ASCII-only on purpose (PowerShell 5.1).
$ws = "C:\Users\ihc\Documents\Clone PictureEcho"
. "$ws\tools\ui.ps1"; . "$ws\tools\uia.ps1"; . "$ws\tools\app.ps1"
$shots = "$ws\screenshots"; New-Item -ItemType Directory -Force $shots | Out-Null
$dots = [string][char]0x2026

function New-Data($name) { $d = "$ws\bench\$name"; if (Test-Path $d) { Get-ChildItem $d -Recurse -Force | Remove-Item -Force -Recurse -ErrorAction SilentlyContinue }; $d }
function Click-Item($root, $prefix) {
    $e = Get-UiaAll $root | Where-Object { $_.Current.ControlType.ProgrammaticName -eq "ControlType.ListItem" -and $_.Current.Name -like "$prefix*" } | Select-Object -First 1
    if (-not $e) { throw "list item not found: $prefix" }
    $e.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke(); Start-Sleep -Milliseconds 900
}

# 1. fresh start + exact duplicates on the demo pictures
$data = New-Data "appdata-shots"
$p = Start-App $data; $h = Wait-Window $p; Set-AppWindow $h 40 40 1240 800; Start-Sleep -Milliseconds 800
Save-Shot $h "$shots\01-scan-page.png"
$root = Get-UiaRoot $p.Id
Invoke-Uia $root "1. Find exact duplicates"; Start-Sleep -Seconds 4
$root = Get-UiaRoot $p.Id
Invoke-Uia $root "Choose files to remove"; Start-Sleep -Milliseconds 700
Click-Item $root "base_02.jpg"
Save-Shot $h "$shots\02-exact-results-selection-compare.png"
Invoke-UiaSafe $root ("Review and remove" + $dots) | Out-Null; Start-Sleep -Milliseconds 800
Save-Shot $h "$shots\03-review-before-action.png"
Invoke-UiaSafe $root "Cancel" | Out-Null; Start-Sleep -Milliseconds 300

# 2. similar pictures
Invoke-Uia $root "Scan"; Start-Sleep -Milliseconds 400
$root = Get-UiaRoot $p.Id
Invoke-Uia $root "2. Review similar pictures"; Start-Sleep -Seconds 5
$root = Get-UiaRoot $p.Id
Click-Item $root "base05_rot90.jpg"
Save-Shot $h "$shots\04-similar-pictures-compare.png"

# 3. recycle some exact duplicates (demo files only), then history and settings
Invoke-Uia $root "Exact duplicates, 9" ; Start-Sleep -Milliseconds 500
$root = Get-UiaRoot $p.Id
Invoke-Uia $root "Choose files to remove"; Start-Sleep -Milliseconds 600
Invoke-UiaSafe $root ("Review and remove" + $dots) | Out-Null; Start-Sleep -Milliseconds 600
Invoke-UiaSafe $root "Confirm" | Out-Null; Start-Sleep -Seconds 3
Save-Shot $h "$shots\05-done-report.png"
$root = Get-UiaRoot $p.Id
Invoke-UiaSafe $root "Close" | Out-Null; Start-Sleep -Milliseconds 300
Invoke-Uia $root "History"; Start-Sleep -Milliseconds 500; Save-Shot $h "$shots\06-history.png"
Invoke-Uia $root "Settings"; Start-Sleep -Milliseconds 500; Save-Shot $h "$shots\07-settings.png"
Invoke-Uia $root "About"; Start-Sleep -Milliseconds 700; Save-Shot $h "$shots\08-about.png"
Stop-App $p

# 4. scan in progress on the 10k dataset (exact + similar)
$data = New-Data "appdata-shots2"
$p = Start-App $data "" "--scan `"$ws\bench\data\ssd-10k`" --similar"
$h = Wait-Window $p; Set-AppWindow $h 40 40 1240 800; Start-Sleep -Milliseconds 2200
Save-Shot $h "$shots\09-scan-in-progress.png"
Stop-App $p

# 5. empty folder tidy-up
$t = "$ws\bench\emptytest2"; if (Test-Path $t) { Get-ChildItem $t -Recurse -Force | Remove-Item -Force -Recurse -ErrorAction SilentlyContinue }
New-Item -ItemType Directory -Force "$t\a\b\c", "$t\keep", "$t\e1" | Out-Null
Copy-Item "$ws\fixtures\demo\A\base_00.jpg" "$t\keep\x.jpg"
$data = New-Data "appdata-shots3"
$p = Start-App $data; $h = Wait-Window $p; Start-Sleep -Milliseconds 800; Stop-App $p; Start-Sleep -Milliseconds 600
python "C:\Users\ihc\AppData\Local\Temp\claude\C--Users-ihc-Documents-Clone-PictureEcho\8984484e-bc0e-4edf-b62e-b56ef44e32bc\scratchpad\seed_settings.py" "$data\index.db" $t | Out-Null
$p = Start-App $data "" "--find-empty"; $h = Wait-Window $p; Set-AppWindow $h 40 40 1240 800
Start-Sleep -Milliseconds 1800
Save-Shot $h "$shots\10-empty-folders.png"
Stop-App $p

# 6. a very large synthetic list
$data = New-Data "appdata-shots4"
$psi = New-Object Diagnostics.ProcessStartInfo "$ws\dist\DupeLens\dupelens.exe"
$psi.UseShellExecute = $false
$psi.Environment["DUPELENS_DATA"] = $data; $psi.Environment["DUPELENS_SYNTHETIC"] = "100000"
$p = [Diagnostics.Process]::Start($psi); $h = Wait-Window $p; Set-AppWindow $h 40 40 1240 800; Start-Sleep -Seconds 2
$root = Get-UiaRoot $p.Id
Invoke-Uia $root "Choose files to remove"; Start-Sleep -Milliseconds 800
Save-Shot $h "$shots\11-100k-groups-list.png"
Stop-App $p
Get-ChildItem $shots | Select-Object Name, Length | Format-Table
