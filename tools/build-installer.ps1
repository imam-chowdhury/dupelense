# Builds the DupeLens installer end to end and tests it (silent install -> run -> upgrade -> uninstall).
# Output: dist\DupeLens-Setup-<version>.exe (+ SHA-256). ASCII only (PowerShell 5.1).
param([switch]$SkipBuild, [switch]$SkipTest)
$ErrorActionPreference = "Stop"
$ws = "C:\Users\ihc\Documents\Clone PictureEcho"
# build output folder (D:\DupeLens-build, see src\.cargo\config.toml)
Push-Location "C:\Users\ihc\Documents\Clone PictureEcho\src"; $target = ((& "$env:USERPROFILE\.cargo\bin\cargo.exe" metadata --format-version 1 --no-deps) | ConvertFrom-Json).target_directory; Pop-Location
$env:Path = "$env:USERPROFILE\.cargo\bin;" + $env:Path
$iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
if (-not (Test-Path $iscc)) { $iscc = "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" }
$ver = ((Select-String -Path "$ws\src\Cargo.toml" -Pattern '^version = "([^"]+)"').Matches[0].Groups[1].Value)
"version $ver"
if (-not $SkipBuild) {
    Push-Location "$ws\src"; cargo build --release -p dupelens-app; Pop-Location
}
$stage = "$ws\dist\DupeLens-$ver"
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item "$target\release\dupelens.exe" "$stage\dupelens.exe" -Force
# the shipped demo must not contain paths over 260 characters (Setup and the Explorer zip extractor cannot create them)
robocopy "$ws\dist\DupeLens\demo-pristine" "$stage\demo-pristine" /MIR /XD L /NFL /NDL /NJH /NJS /NP | Out-Null
$long = Get-ChildItem "$stage\demo-pristine" -Recurse -File | Where-Object { $_.FullName.Length - $stage.Length -gt 120 }
if ($long) { throw "demo contains very long paths: $($long[0].FullName)" }
# the vendor-only key tool and any key material must never be part of what is shipped
$bad = Get-ChildItem $stage -Recurse -File | Where-Object { $_.Name -match "keygen|private|\.key$|issued\.csv" }
if ($bad) { throw "refusing to package vendor-only file: $($bad[0].FullName)" }
foreach ($f in "LICENSE.txt", "THIRD_PARTY_NOTICES.txt") { if (-not (Test-Path "$stage\$f")) { Copy-Item "$ws\dist\DupeLens\$f" $stage -Force } }
if (-not (Test-Path "$stage\README.txt")) { Copy-Item "$ws\dist\DupeLens\README.txt" $stage -Force }
& $iscc "/DMyVersion=$ver" "/DStageDir=$stage" "/DOutDir=$ws\dist" "$ws\installer\DupeLens.iss" | Select-Object -Last 6
if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }
$setup = "$ws\dist\DupeLens-Setup-$ver.exe"
$h = (Get-FileHash $setup -Algorithm SHA256).Hash
Set-Content "$setup.sha256" "$h  $(Split-Path $setup -Leaf)" -Encoding ascii
"setup: $setup  MiB: " + [math]::Round((Get-Item $setup).Length / 1MB, 2) + "  sha256: $h"
if ($SkipTest) { return }

# ---- verification: isolated per-user install into a temp dir (never touches a real installation's folder) ----
$dir = "$env:TEMP\DupeLensInstallTest"
$log = "$env:TEMP\dupelens-setup-test.log"
$key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F2C8E3A-5B1D-4C77-9E0A-D0FE1E5B2A41}_is1"
if (Test-Path $key) { throw "a DupeLens installation is already registered for this user; run the test on a clean profile or uninstall it first" }
$r = @()
$p = Start-Process $setup -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER", "/DIR=`"$dir`"", "/LOG=`"$log`"" -Wait -PassThru
$r += "install exit code: $($p.ExitCode)"
$r += "exe installed: " + (Test-Path "$dir\dupelens.exe")
$r += "demo files installed: " + (Get-ChildItem "$dir\demo-pristine" -Recurse -File -ErrorAction SilentlyContinue | Measure-Object).Count
$r += "notices+license+readme: " + ((Test-Path "$dir\THIRD_PARTY_NOTICES.txt") -and (Test-Path "$dir\LICENSE.txt") -and (Test-Path "$dir\README.txt"))
$r += "uninstall entry registered: " + (Test-Path $key)
if (Test-Path $key) {
    $e = Get-ItemProperty $key
    $r += "  DisplayName=$($e.DisplayName) DisplayVersion=$($e.DisplayVersion) Publisher=$($e.Publisher)"
    $r += "  InstallLocation=$($e.InstallLocation)"
}
$sm = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\DupeLens.lnk"
$r += "start menu shortcut: " + (Test-Path $sm)
$r += "exe SHA-256 matches build: " + ((Get-FileHash "$dir\dupelens.exe").Hash -eq (Get-FileHash "$stage\dupelens.exe").Hash)
# the installed program starts and works (isolated data folder), then closes
$psi = New-Object Diagnostics.ProcessStartInfo "$dir\dupelens.exe"
$psi.UseShellExecute = $false
$psi.Environment["DUPELENS_DATA"] = "$env:TEMP\DupeLensInstallTestData"
$app = [Diagnostics.Process]::Start($psi)
Start-Sleep -Seconds 3
$r += "installed app running: " + (-not $app.HasExited)
$app.CloseMainWindow() | Out-Null; if (-not $app.WaitForExit(5000)) { $app.Kill() }
# upgrade over the existing install keeps working and does not duplicate the uninstall entry
$p = Start-Process $setup -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER", "/DIR=`"$dir`"" -Wait -PassThru
$r += "re-install (upgrade) exit code: $($p.ExitCode)"
# uninstall
$unins = (Get-ChildItem $dir -Filter "unins*.exe" | Select-Object -First 1).FullName
$r += "uninstaller present: " + [bool]$unins
$p = Start-Process $unins -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART" -Wait -PassThru
$r += "uninstall exit code: $($p.ExitCode)"
Start-Sleep -Seconds 2
$r += "program files removed: " + (-not (Test-Path "$dir\dupelens.exe"))
$r += "uninstall entry removed: " + (-not (Test-Path $key))
$r += "start menu shortcut removed: " + (-not (Test-Path $sm))
$r | ForEach-Object { $_ }
$r | Set-Content "$ws\bench\final\10-installer-test.txt" -Encoding utf8
