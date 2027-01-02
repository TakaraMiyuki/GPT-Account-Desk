# Use mock process records and fake UI controls. No default desktop operations.
$ErrorActionPreference = 'Stop'
$source = Get-Content -LiteralPath (Join-Path $PSScriptRoot '../src-tauri/src/desktop_runtime.ps1') -Raw -Encoding UTF8
$tokens = $null
$issues = $null
$ast = [Management.Automation.Language.Parser]::ParseInput($source,[ref]$tokens,[ref]$issues)
if ($issues.Count) { throw $issues[0] }
# Load the same Windows argument parser as the client, without enumerating
# processes or executing the desktop script.
$interop = $ast.Find({param($a) $a -is [Management.Automation.Language.CommandAst] -and $a.GetCommandName() -eq 'Add-Type'},$true)
if (!('DeskRuntime' -as [type])) { & ([scriptblock]::Create($interop.Extent.Text)) }
function Read-FunctionBody([string]$name) {
    $fn=$ast.Find({param($a) $a -is [Management.Automation.Language.FunctionDefinitionAst] -and $a.Name -eq $name},$true)
    if (!$fn) {throw "Function missing: $name"}
    [scriptblock]::Create($fn.Extent.Text + [Environment]::NewLine + $name + ' @args')
}
$profileCheck=Read-FunctionBody 'Test-DesktopProfile'
$native='D:\mock user\Roaming\Codex\web\Codex'
$isolated='D:\mock\desktop-local\instances\00000000-0000-0000-0000-000000000001\window'
$script:selections=0
function Assert-Selection([string]$line,[string]$data,[bool]$expected) {
    $profile=if ($data) { @{isolated=$data} } else { @{native=$native} }
    if ((& $profileCheck $line $profile) -ne $expected) {throw "Incorrect selection for $line"}
    $script:selections++
}

Assert-Selection 'ChatGPT.exe' '' $true
Assert-Selection '"C:\Store Apps\ChatGPT.exe" type=click&tag=37' '' $true
Assert-Selection 'ChatGPT.exe type=click&tag=37' $isolated $false
Assert-Selection 'chatgpt-desktop.exe' '' $true
Assert-Selection "chatgpt-desktop.exe ""--user-data-dir=$native""" '' $true
Assert-Selection "ChatGPT.exe --user-data-dir=""$native"" --another" '' $true
Assert-Selection "ChatGPT.exe --user-data-dir ""$native""" '' $true
Assert-Selection "chatgpt-desktop.exe ""--user-data-dir=$native""" $isolated $false
Assert-Selection "ChatGPT.exe --type=renderer ""--user-data-dir=$native""" '' $false
Assert-Selection "ChatGPT.exe --type=utility --user-data-dir=$isolated" $isolated $false
Assert-Selection "ChatGPT.exe ""--user-data-dir=$isolated""" $isolated $true
Assert-Selection "ChatGPT.exe ""--user-data-dir=$isolated""" ($isolated.Replace('1\window','2\window')) $false
Assert-Selection 'ChatGPT.exe "--user-data-dir=D:\mock\desktop-local\instances\00000000-0000-0000-0000-000000000001\window"' '' $false
Assert-Selection 'ChatGPT.exe "--user-data-dir=D:\dir with space\profile 2"' 'D:\dir with space\profile 2' $true
Assert-Selection 'ChatGPT.exe --user-data-dir="D:\dir with space\profile 3" --extra' 'D:\dir with space\profile 3' $true
Assert-Selection 'ChatGPT.exe --user-data-dir=D:\dir\p6 --extra' 'D:\dir\p6' $true
Assert-Selection 'ChatGPT.exe --user-data-dir=D:\dir\p6 --extra' 'D:\dir\p' $false
foreach ($line in @(
    'ChatGPT.exe --user-data-dir=D:\other',
    'ChatGPT.exe --user-data-dir=""',
    'ChatGPT.exe --user-data-dir',
    "ChatGPT.exe ""--user-data-dir=$native.bak""",
    "ChatGPT.exe ""--user-data-dir=$native"" --user-data-dir=$isolated",
    'ChatGPT.exe --user-data-dir=D:\mock\desktop-local\instances\9999\window'
)) {
    try {
        & $profileCheck $line @{native=$native}
        throw "Unsafe profile was not protected: $line"
    } catch { if ($_.Exception.Message -ne 'unknown profile') {throw} }
    $script:selections++
}
Write-Output "$selections simulated profile selections passed"

# A child may precede its parent in the snapshot. Ignore sibling instances
# and lookalike installation paths, even when their executable names match.
$workerIds=Read-FunctionBody 'Get-DesktopWorkerIds'
$image='C:\fake\app\ChatGPT.exe'
$owner=@{Id=123}
$rows=@(
    @{ProcessId=3;ParentProcessId=2;ExecutablePath='C:\fake\app\resources\codex.exe'}
    @{ProcessId=4;ParentProcessId=123;ExecutablePath='C:\fake\app-old\ChatGPT.exe'}
    @{ProcessId=6;ParentProcessId=999;ExecutablePath=$image}
    @{ProcessId=2;ParentProcessId=123;ExecutablePath=$image}
)
if ((@(& $workerIds $owner $rows) -join ',') -ne '2,3') {throw 'Worker ownership mismatch'}
try {
    & $workerIds $owner @(@{ProcessId=5;ParentProcessId=123;ExecutablePath=$null})
    throw 'Unknown worker path was not protected'
} catch { if ($_.Exception.Message -ne 'unknown worker path') {throw} }

# Only the decision logic is executed. Never call the installed client.
$mockSource=$source.Substring($source.IndexOf('function Get-SelectedRuntime'))
$mockSource=$mockSource.Replace('[void][DeskRuntime]::SetForegroundWindow($desktop.MainWindowHandle)','')
if ($mockSource -match 'DeskRuntime|Get-Process|Add-Type|SendKeys|Start-Process') {throw 'Missing process interception'}
$fixture={
    param($script,$mode,$operation,$requestedPid)
    $ErrorActionPreference='Stop'
    $image='C:\fake\ChatGPT.exe'
    $target=@{operation=$operation;pid=$requestedPid;profile=@{native='D:\mock\Codex\web\Codex'}}
    if ($mode -like 'instance*') {$target.profile=@{isolated='D:\mock\window'}}
    $global:isVisible=$mode -notin 'empty','instance-empty'
    $global:scan=0
    function Test-DesktopPackage($proc) {return $proc.Id -eq 123 -and $mode -notlike '*legacy'}
    function Find-DesktopRuntime {
        $global:scan++
        if ($global:scan -gt 1) {
            if ($mode -eq 'scan-error') { throw 'inaccessible' }
            if ($mode -eq 'respawn' -and $global:scan -gt 5) {return [pscustomobject]@{Id=456}}
            if ($mode -eq 'handover' -and $global:scan -gt 2) {return [pscustomobject]@{Id=456}}
            if ($mode -eq 'slow-exit' -and $global:scan -ge 4) {$global:isVisible=$false}
        }
        if ($global:isVisible) {
            $item=[pscustomobject]@{Id=123;MainWindowHandle=[IntPtr]123;HasExited=$false}
            if ($mode -eq 'hidden') {$item.MainWindowHandle=[IntPtr]::Zero}
            $item|Add-Member ScriptMethod Refresh {}
            $item
            if ($mode -eq 'duplicate' -or ($mode -eq 'handoff' -and $global:scan -eq 1)) {$item}
        }
    }
    function Restore-DesktopWindow($proc) {return $false}
    function Get-DesktopWorkers($owner) {
        if ($mode -eq 'worker-stuck') { [pscustomobject]@{HasExited=$false} }
        if ($mode -eq 'worker-error') { throw 'unavailable' }
        if ($mode -eq 'worker-slow') {
            $child = [pscustomobject]@{}
            $child | Add-Member ScriptProperty HasExited { $global:scan -ge 7 }
            $child
        }
    }
    function Start-Sleep { param($Milliseconds) }
    function Request-DesktopExit($proc) {
        $global:isVisible=($mode -in 'tray','slow-exit','stuck')
        if ($mode -eq 'exit-race') { throw 'already gone' }
        return $mode -notin 'tray','slow-exit','late-exit'
    }
    function Send-Step([string]$step) { Write-Output $step }
    function Assert-NoVisibleTask { if ($mode -eq 'busy') { Send-Step 'active-task'; exit } }
    function Wait-For($seconds,$action) { & $action }
    $result = & ([scriptblock]::Create($script))
    if ($mode -eq 'worker-slow' -and $global:scan -lt 17) { throw 'Did not wait for worker exit and settling time' }
    if (!$operation -and $result -is [pscustomobject] -and $result.Id) {"browser:$($result.Id)"} else {$result}
}
$script:scenarios=0
function Assert-Scenario([string]$mode,[string]$operation,[string]$expected,[int]$requestedPid=123) {
    $ps=[PowerShell]::Create()
    try {
        $null=$ps.AddScript($fixture.ToString()).AddArgument($mockSource).AddArgument($mode).AddArgument($operation).AddArgument($requestedPid)
        $result = $ps.Invoke() -join ','
        if ($ps.HadErrors -or $result -ne $expected) { throw "Failed $mode $operation expected $expected got $result $($ps.Streams.Error)" }
        $script:scenarios++
    } finally { $ps.Dispose() }
}
Assert-Scenario empty probe closed
Assert-Scenario normal probe 'open:123'
Assert-Scenario busy stop active-task
Assert-Scenario normal stop changed 321
Assert-Scenario normal stop closed
Assert-Scenario respawn stop changed
Assert-Scenario worker-stuck stop still-running
Assert-Scenario worker-slow stop closed
Assert-Scenario worker-error stop unknown
Assert-Scenario tray stop still-running
Assert-Scenario stuck stop still-running
Assert-Scenario late-exit stop closed
Assert-Scenario slow-exit stop closed
Assert-Scenario exit-race stop closed
Assert-Scenario scan-error stop unknown
Assert-Scenario handover stop changed
Assert-Scenario instance launch opened
Assert-Scenario empty launch 'start:C:\fake\ChatGPT.exe'
Assert-Scenario instance probe running
Assert-Scenario instance inspect 'open:123'
Assert-Scenario hidden probe hidden
Assert-Scenario duplicate probe ambiguous
Assert-Scenario duplicate stop ambiguous
Assert-Scenario duplicate launch ambiguous
Assert-Scenario duplicate ready ambiguous
Assert-Scenario handoff probe 'open:123'
Assert-Scenario normal '' 'browser:123'
Assert-Scenario handoff '' 'browser:123'
Assert-Scenario duplicate '' ambiguous
Assert-Scenario instance '' window
Assert-Scenario empty '' window
Assert-Scenario hidden '' window
Assert-Scenario normal ready opened
Assert-Scenario instance-empty launch 'start:C:\fake\ChatGPT.exe'
Assert-Scenario instance ready opened
Assert-Scenario legacy ready unpackaged
Assert-Scenario legacy launch unpackaged
Assert-Scenario instance-legacy ready unpackaged
# A legacy process must remain visible for the usual task checks and clean exit.
Assert-Scenario legacy probe 'open:123'
Assert-Scenario legacy stop closed
Write-Output "$scenarios simulated lifecycle scenarios passed"
