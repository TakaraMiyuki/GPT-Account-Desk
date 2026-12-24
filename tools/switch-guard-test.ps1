# Run the task guard with synthetic controls only. Never load UI Automation or
# run the script's entry point, which operates on the actual desktop window.
$ErrorActionPreference = 'Stop'
$path = (Resolve-Path (Join-Path $PSScriptRoot '../src-tauri/src/desktop_switch.ps1')).Path
$tokens = $null
$parseErrors = $null
$text = [IO.File]::ReadAllText($path, [Text.Encoding]::UTF8)
$ast = [System.Management.Automation.Language.Parser]::ParseInput($text, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count) { throw $parseErrors[0] }
$definition = $ast.Find({ param($n)
    $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Assert-NoVisibleTask'
}, $false)
if (!$definition) { throw 'Task guard missing' }
$guard = $definition.Body.GetScriptBlock()
function Get-CodexPage { if ($visible) { 'mock' } }
function Find-Controls { foreach ($label in $labels) { @{Current = @{Name = $label}} } }
function Send-Step([string]$step) { throw $step }
function Test-Guard([bool]$visible, [string[]]$labels, [string]$expected) {
    $outcome = 'unknown'
    try { & $guard } catch { $outcome = $_.Exception.Message }
    if ($outcome -cne $expected) { throw "Expected $expected, received $outcome" }
}
Test-Guard $false @() 'window'
Test-Guard $true @() 'unknown'
Test-Guard $true @('Stop sharing', '停止播放', '任务记录') 'unknown'
foreach ($label in @('Stop', ' Stop generating ', 'Stop response (Esc)', 'Interrupt turn', '停止生成', '停止任务（Esc）', '中斷任務')) {
    Test-Guard $true @('unrelated', $label) 'active-task'
}
Write-Output '10 simulated task-guard cases passed'
