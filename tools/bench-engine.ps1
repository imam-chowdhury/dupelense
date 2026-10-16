param(
    [Parameter(Mandatory)][string]$Dir,
    [string]$Label,
    [string]$Extra = "",
    [int]$Runs = 5,
    [string]$IndexPath = "C:\Users\ihc\Documents\Clone PictureEcho\bench\bench-index.db"
)
# Runs the headless engine benchmark repeatedly and prints median / min / max for first scan and cached rescan.
# build output folder (D:\DupeLens-build, see src\.cargo\config.toml)
Push-Location "C:\Users\ihc\Documents\Clone PictureEcho\src"; $target = ((& "$env:USERPROFILE\.cargo\bin\cargo.exe" metadata --format-version 1 --no-deps) | ConvertFrom-Json).target_directory; Pop-Location
$bench = "$target\release\examples\bench.exe"
$first = @(); $cached = @(); $meta = ""
for ($i = 1; $i -le $Runs; $i++) {
    $args2 = @($Dir, "--runs", "1", "--db", $IndexPath) + ($Extra -split " " | Where-Object { $_ })
    $o = & $bench @args2 2>&1 | ForEach-Object { "$_" }
    if ($i -eq 1) { $meta = ($o | Where-Object { $_ -match '^#' }) + " | " + (($o | Where-Object { $_ -match '^first_scan' }) -split "`t" | Select-Object -Skip 3 | Select-Object -First 5) -join " " }
    $first += [double](((($o | Where-Object { $_ -match '^first_scan' }) -split "`t")[2]) -replace 's', '')
    $cached += [double](((($o | Where-Object { $_ -match '^cached_rescan' }) -split "`t")[2]) -replace 's', '')
}
function Stat($v) { $s = $v | Sort-Object; "median {0:N3} s (min {1:N3}, max {2:N3}, n={3})" -f $s[[int][math]::Floor(($s.Count - 1) / 2)], $s[0], $s[-1], $s.Count }
"[$Label]"
$meta
"  first scan   : " + (Stat $first)
"  cached rescan: " + (Stat $cached)
