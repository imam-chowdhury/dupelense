param([string]$ArgsFile)
# Helper: invoke one UI Automation element in its own process so a lost reply can be timed out by the caller.
. "C:\Users\ihc\Documents\Clone PictureEcho\tools\uia.ps1"
$a = Get-Content $ArgsFile -Raw -Encoding UTF8 | ConvertFrom-Json
$root = Get-UiaRoot ([int]$a.pid)
if (-not $root) { exit 3 }
$e = Find-Uia $root $a.name
if (-not $e) { exit 2 }
$pat = $null
if ($e.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pat)) { $pat.Invoke(); exit 0 }
if ($e.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$pat)) { $pat.Toggle(); exit 0 }
exit 4
