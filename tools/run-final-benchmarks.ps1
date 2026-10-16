# Runs the full verification + benchmark suite against the shipped binary and writes results to bench\final\.
$ws = "C:\Users\ihc\Documents\Clone PictureEcho"
# build output folder (D:\DupeLens-build, see src\.cargo\config.toml)
Push-Location "C:\Users\ihc\Documents\Clone PictureEcho\src"; $target = ((& "$env:USERPROFILE\.cargo\bin\cargo.exe" metadata --format-version 1 --no-deps) | ConvertFrom-Json).target_directory; Pop-Location
$env:Path = "$env:USERPROFILE\.cargo\bin;" + $env:Path
$out = "$ws\bench\final"; New-Item -ItemType Directory -Force $out | Out-Null
Get-Process dupelens -ErrorAction SilentlyContinue | Stop-Process -Force
function Log($f, $text) { Add-Content -Path "$out\$f" -Value $text -Encoding utf8 }
function Reset($f) { Set-Content -Path "$out\$f" -Value "" -Encoding utf8 }
$hw = "Host: " + (Get-CimInstance Win32_Processor).Name + ", " + [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory/1GB,1) + " GiB RAM, " + (Get-CimInstance Win32_OperatingSystem).Caption + " " + (Get-CimInstance Win32_OperatingSystem).Version
Set-Content "$out\00-environment.txt" "$hw`nRust: $(rustc --version)`ncargo: $(cargo --version)`nStarted: $(Get-Date -Format o)" -Encoding utf8

# 1. tests (release)
Set-Location "$ws\src"
cargo test --release --workspace 2>&1 | ForEach-Object { "$_" } | Set-Content "$out\01-cargo-test.txt" -Encoding utf8

# 2. engine matrix
Reset "02-engine-matrix.txt"; Log "02-engine-matrix.txt" $hw
$cases = @(
  @{ d = "$ws\bench\data\ssd-10k"; l = "SSD (Samsung 980 NVMe) 10k files / 563 MB, exact only, auto io"; e = "" },
  @{ d = "$ws\bench\data\ssd-10k"; l = "SSD 10k files, exact + similar (rotation invariant, threshold 6)"; e = "--similar" },
  @{ d = "D:\DupeLensBench\hdd-10k"; l = "HDD (Toshiba DT01ACA100) 10k files, exact only, auto io (1 thread)"; e = "" },
  @{ d = "D:\DupeLensBench\hdd-10k"; l = "HDD 10k files, exact only, forced 4 threads"; e = "--io 4" }
)
foreach ($c in $cases) { & "$ws\tools\bench-engine.ps1" -Dir $c.d -Label $c.l -Extra $c.e -Runs 5 | ForEach-Object { Log "02-engine-matrix.txt" "$_" } }

# 3. similarity quality
Reset "03-similarity-quality.txt"
foreach ($t in 4, 6, 8) { & "$target\release\examples\quality.exe" "$ws\bench\data\ssd-10k" --threshold $t | ForEach-Object { Log "03-similarity-quality.txt" "$_" } }
& "$target\release\examples\quality.exe" "$ws\bench\data\ssd-10k" --threshold 6 --no-rotation | ForEach-Object { Log "03-similarity-quality.txt" "(no rotation invariance) $_" }

# 4. app-level scans
Reset "04-app-scans.txt"
& "$ws\tools\bench-app.ps1" -Dir "$ws\bench\data\ssd-10k" -Label "App: SSD 10k exact" -Runs 5 | ForEach-Object { Log "04-app-scans.txt" "$_" }
& "$ws\tools\bench-app.ps1" -Dir "$ws\bench\data\ssd-10k" -Label "App: SSD 10k exact + similar" -AppArgs "--similar" -Runs 5 | ForEach-Object { Log "04-app-scans.txt" "$_" }
& "$ws\tools\bench-app.ps1" -Dir "$ws\bench\data\ssd-10k" -Label "App: SSD 10k exact + similar, cancel 1500 ms after start" -AppArgs "--similar --cancel-after-ms 1500" -Runs 7 | ForEach-Object { Log "04-app-scans.txt" "$_" }
& "$ws\tools\bench-app.ps1" -Dir "D:\DupeLensBench\hdd-10k" -Label "App: HDD 10k exact (auto io)" -Runs 5 | ForEach-Object { Log "04-app-scans.txt" "$_" }

# 5. startup and idle
Reset "05-startup-idle.txt"
$env:DUPELENS_DATA = "$ws\bench\appdata-idle"
Log "05-startup-idle.txt" "=== empty app ==="
& "$ws\tools\measure-proc.ps1" -Exe "$ws\dist\DupeLens\dupelens.exe" -Runs 7 -SettleSeconds 10 -IdleWindowSeconds 5 | ForEach-Object { Log "05-startup-idle.txt" "$_" }
$env:DUPELENS_DATA = "$ws\bench\appdata-bench"
Log "05-startup-idle.txt" "=== app with the previous session's results restored ==="
& "$ws\tools\measure-proc.ps1" -Exe "$ws\dist\DupeLens\dupelens.exe" -Runs 5 -SettleSeconds 10 -IdleWindowSeconds 5 | ForEach-Object { Log "05-startup-idle.txt" "$_" }
$env:DUPELENS_DATA = $null

# 6. scroll and interaction
Reset "06-scroll.txt"
& "$ws\tools\bench-scroll.ps1" -Groups 100000 -ScrollSeconds 8 -Runs 3 | ForEach-Object { Log "06-scroll.txt" "$_" }
& "$ws\tools\bench-scroll.ps1" -Groups 1000 -ScrollSeconds 8 -Runs 3 | ForEach-Object { Log "06-scroll.txt" "$_" }
Reset "07-interaction.txt"
foreach ($g in @(@(1000, 8), @(10000, 6), @(100000, 5))) { & "$ws\tools\bench-interact.ps1" -Groups $g[0] -Reps $g[1] | ForEach-Object { Log "07-interaction.txt" "$_" } }
Add-Content "$out\00-environment.txt" "Finished: $(Get-Date -Format o)"
