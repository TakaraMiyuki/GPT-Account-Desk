# Use mock process records and fake UI controls. No default desktop operations.
$ErrorActionPreference = 'Stop'
$source = Get-Content -LiteralPath (Join-Path $PSScriptRoot '../src-tauri/src/desktop_runtime.ps1') -Raw -Encoding UTF8
$tokens = $null
$issues = $null
$ast = [Management.Automation.Language.Parser]::ParseInput($source,[ref]$tokens,[ref]$issues)
if ($issues.Count) { throw $issues[0] }
function Read-FunctionBody([string]$name) {
    $fn=$ast.Find({param($a) $a -is [Management.Automation.Language.FunctionDefinitionAst] -and $a.Name -eq $name},$true)
    if (!$fn) {throw "Function missing: $name"}
    [scriptblock]::Create($fn.Extent.Text + [Environment]::NewLine + 'Test-DesktopProfile @args')
}
$profileCheck=Read-FunctionBody 'Test-DesktopProfile'
function Assert-Selection([string]$line,[string]$data,[bool]$expected) {
    if ((& $profileCheck $line $data) -ne $expected) {throw "Incorrect selection for $line"}
}

Assert-Selection 'ChatGPT.exe' '' $true
Assert-Selection 'ChatGPT.exe "--user-data-dir=D:\mock\desktop-local\instances\00000000-0000-0000-0000-000000000001\window"' '' $false
Assert-Selection 'ChatGPT.exe "--user-data-dir=D:\dir with space\profile 2"' 'D:\dir with space\profile 2' $true
Assert-Selection 'ChatGPT.exe --user-data-dir="D:\dir with space\profile 3" --extra' 'D:\dir with space\profile 3' $true
Assert-Selection 'ChatGPT.exe --user-data-dir=D:\dir\p6 --extra' 'D:\dir\p6' $true
Assert-Selection 'ChatGPT.exe --user-data-dir=D:\dir\p6 --extra' 'D:\dir\p' $false
try {
    & $profileCheck 'ChatGPT.exe --user-data-dir=D:\other' ''
    throw 'External profile was not protected'
} catch { if ($_.Exception.Message -ne 'unknown profile') {throw} }
Write-Output '7 simulated profile selections passed'

# Only the decision logic is executed. Never call the installed client.
$mockSource=$source.Substring($source.IndexOf('function Get-SelectedRuntime'))
$mockSource=$mockSource.Replace('[void][DeskRuntime]::SetForegroundWindow($desktop.MainWindowHandle)','')
if ($mockSource -match 'DeskRuntime|Get-Process|Add-Type|SendKeys|Start-Process') {throw 'Missing process interception'}
$fixture={
    param($script,$mode,$operation,$requestedPid)
    $ErrorActionPreference='Stop'
    $image='C:\fake\ChatGPT.exe'
    $target=@{operation=$operation;pid=$requestedPid;data=$null}
    if ($mode -like 'instance*') {$target.data='D:\mock\window'}
    $global:isVisible=$mode -notin 'empty','instance-empty'
    function Test-DesktopPackage($proc) {return $proc.Id -eq 123 -and $mode -notlike '*legacy'}
    function Find-DesktopRuntime {
        if ($global:isVisible) {
            $item=[pscustomobject]@{Id=123;MainWindowHandle=[IntPtr]123;HasExited=$false}
            if ($mode -eq 'hidden') {$item.MainWindowHandle=[IntPtr]::Zero}
            $item|Add-Member ScriptMethod Refresh {}
            $item
            if ($mode -eq 'duplicate') {$item}
        }
    }
    function Restore-DesktopWindow($proc) {return $false}
    function Request-DesktopExit($proc) {$global:isVisible=($mode -eq 'tray');return !$global:isVisible}
    function Send-Step([string]$step) { Write-Output $step }
    function Assert-NoVisibleTask { if ($mode -eq 'busy') { Send-Step 'active-task'; exit } }
    function Wait-For($seconds,$action) { & $action }
    & ([scriptblock]::Create($script))
}
function Assert-Scenario([string]$mode,[string]$operation,[string]$expected,[int]$requestedPid=123) {
    $ps=[PowerShell]::Create()
    try {
        $null=$ps.AddScript($fixture.ToString()).AddArgument($mockSource).AddArgument($mode).AddArgument($operation).AddArgument($requestedPid)
        $result = $ps.Invoke() -join ','
        if ($ps.HadErrors -or $result -ne $expected) { throw "Failed $mode $operation expected $expected got $result $($ps.Streams.Error)" }
    } finally { $ps.Dispose() }
}
Assert-Scenario empty probe closed
Assert-Scenario normal probe 'open:123'
Assert-Scenario busy stop active-task
Assert-Scenario normal stop changed 321
Assert-Scenario normal stop closed
Assert-Scenario tray stop tray
Assert-Scenario instance launch opened
Assert-Scenario empty launch 'start:C:\fake\ChatGPT.exe'
Assert-Scenario instance probe running
Assert-Scenario instance inspect 'open:123'
Assert-Scenario hidden probe hidden
Assert-Scenario duplicate probe ambiguous
Assert-Scenario normal ready opened
Assert-Scenario instance-empty launch 'start:C:\fake\ChatGPT.exe'
Assert-Scenario instance ready opened
Assert-Scenario legacy ready unpackaged
Assert-Scenario legacy launch unpackaged
Assert-Scenario instance-legacy ready unpackaged
# A legacy process must remain visible for the usual task checks and clean exit.
Assert-Scenario legacy probe 'open:123'
Assert-Scenario legacy stop closed
Write-Output '20 simulated lifecycle scenarios passed'
