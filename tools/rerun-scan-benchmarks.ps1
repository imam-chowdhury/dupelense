# Re-runs the engine matrix (02) and app scans (04) on a quiet system; used after the first final run overlapped
# with post-build antivirus scanning.
$ws = "C:\Users\ihc\Documents\Clone PictureEcho"
$out = "$ws\bench\final"
Get-Process dupelens -ErrorAction SilentlyContinue | Stop-Process -Force
function Log($f, $text) { Add-Content -Path "$out\$f" -Value $text -Encoding utf8 }
$hw = "Host: " + (Get-CimInstance Win32_Processor).Name + ", " + [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory/1GB,1) + " GiB RAM, " + (Get-CimInstance Win32_OperatingSystem).Caption
$bg = [math]::Round(((Get-Counter '\Processor(_Total)\% Processor Time' -SampleInterval 2 -MaxSamples 3).CounterSamples | Measure-Object CookedValue -Average).Average, 1)
Set-Content "$out\02-engine-matrix.txt" "$hw`nBackground CPU load from other applications before the run: $bg %. Files were written earlier; the OS file cache is warm (cold-disk numbers not measured)." -Encoding utf8
$cases = @(
  @{ d = "$ws\bench\data\ssd-10k"; l = "SSD (Samsung 980 NVMe) 10k files / 563 MB, exact only, auto io"; e = "" },
  @{ d = "$ws\bench\data\ssd-10k"; l = "SSD 10k files, exact + similar (rotation invariant, threshold 6)"; e = "--similar" },
  @{ d = "D:\DupeLensBench\hdd-10k"; l = "HDD (Toshiba DT01ACA100) 10k files, exact only, auto io (1 thread)"; e = "" },
  @{ d = "D:\DupeLensBench\hdd-10k"; l = "HDD 10k files, exact only, forced 4 threads"; e = "--io 4" }
)
foreach ($c in $cases) { & "$ws\tools\bench-engine.ps1" -Dir $c.d -Label $c.l -Extra $c.e -Runs 5 | ForEach-Object { Log "02-engine-matrix.txt" "$_" } }
Set-Content "$out\04-app-scans.txt" "$hw`nBackground CPU load before the run: $bg %" -Encoding utf8
& "$ws\tools\bench-app.ps1" -Dir "$ws\bench\data\ssd-10k" -Label "App: SSD 10k exact" -Runs 5 | ForEach-Object { Log "04-app-scans.txt" "$_" }
& "$ws\tools\bench-app.ps1" -Dir "$ws\bench\data\ssd-10k" -Label "App: SSD 10k exact + similar" -AppArgs "--similar" -Runs 5 | ForEach-Object { Log "04-app-scans.txt" "$_" }
& "$ws\tools\bench-app.ps1" -Dir "$ws\bench\data\ssd-10k" -Label "App: SSD 10k exact + similar, cancel 1500 ms after start" -AppArgs "--similar --cancel-after-ms 1500" -Runs 7 | ForEach-Object { Log "04-app-scans.txt" "$_" }
& "$ws\tools\bench-app.ps1" -Dir "D:\DupeLensBench\hdd-10k" -Label "App: HDD 10k exact (auto io)" -Runs 5 | ForEach-Object { Log "04-app-scans.txt" "$_" }
Add-Content "$out\00-environment.txt" "Scan benchmarks re-run on a quiet system: $(Get-Date -Format o)"
