# UI Automation helpers: drive and inspect the running app through its accessibility tree.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$script:AE = [System.Windows.Automation.AutomationElement]
$script:TS = [System.Windows.Automation.TreeScope]

function Get-UiaRoot([int]$ProcId) {
    $cond = New-Object System.Windows.Automation.PropertyCondition ($AE::ProcessIdProperty), $ProcId
    $AE::RootElement.FindFirst($TS::Children, $cond)
}
function Get-UiaAll($root) { $root.FindAll($TS::Descendants, [System.Windows.Automation.Condition]::TrueCondition) }
function Dump-Uia($root, [int]$Max = 80) {
    $n = 0
    foreach ($e in (Get-UiaAll $root)) {
        $c = $e.Current
        if ($c.Name -or $c.ControlType.ProgrammaticName -match 'Button|CheckBox|ListItem|Edit|ComboBox|Slider') {
            "{0,-28} {1,-45} enabled={2} rect={3}" -f $c.ControlType.ProgrammaticName.Replace('ControlType.', ''), $c.Name, $c.IsEnabled, $c.BoundingRectangle
            if (++$n -ge $Max) { break }
        }
    }
}
function Find-Uia($root, [string]$Name, [string]$Type = '') {
    $cond = New-Object System.Windows.Automation.PropertyCondition ($AE::NameProperty), $Name
    $found = $root.FindAll($TS::Descendants, $cond)
    foreach ($e in $found) {
        if ($Type -eq '' -or $e.Current.ControlType.ProgrammaticName -eq "ControlType.$Type") { return $e }
    }
    return $null
}
function Invoke-Uia($root, [string]$Name, [string]$Type = '') {
    $e = Find-Uia $root $Name $Type
    if (-not $e) { throw "UIA element not found: '$Name' ($Type)" }
    $pat = $null
    if ($e.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pat)) { $pat.Invoke(); Start-Sleep -Milliseconds 300; return }
    if ($e.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$pat)) { $pat.Toggle(); Start-Sleep -Milliseconds 300; return }
    if ($e.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pat)) { $pat.Select(); Start-Sleep -Milliseconds 300; return }
    if ($e.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$pat)) { if ($pat.Current.ExpandCollapseState -eq "Collapsed") { $pat.Expand() } else { $pat.Collapse() }; Start-Sleep -Milliseconds 300; return }
    throw "UIA element '$Name' supports no invoke/toggle/select pattern"
}

# Invoke in a helper process with a timeout: some invokes close the element that received them, and the
# synchronous UIA reply can be lost. The action itself still runs; the caller just must not hang.
function Invoke-UiaSafe($root, [string]$Name, [int]$TimeoutMs = 10000) {
    $procId = $root.Current.ProcessId
    $f = [IO.Path]::GetTempFileName()
    [IO.File]::WriteAllText($f, (@{ pid = $procId; name = $Name } | ConvertTo-Json), (New-Object Text.UTF8Encoding($true)))
    $hp = Start-Process powershell -ArgumentList "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"C:\Users\ihc\Documents\Clone PictureEcho\tools\uia-invoke.ps1`"", "-ArgsFile", "`"$f`"" -PassThru -WindowStyle Hidden
    if (-not $hp.WaitForExit($TimeoutMs)) { $hp.Kill(); Start-Sleep -Milliseconds 300; return "timeout (action sent)" }
    Start-Sleep -Milliseconds 300
    if ($hp.ExitCode -ne 0) { throw "UIA invoke '$Name' failed with code $($hp.ExitCode)" }
    "ok"
}
