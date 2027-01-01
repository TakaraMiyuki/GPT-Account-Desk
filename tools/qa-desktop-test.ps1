[CmdletBinding()]
param([switch]$Probe, [switch]$Fail, [string]$Message)

$ErrorActionPreference = 'Stop'
if (!('DeskQa.Desktop' -as [type])) {
    Add-Type -Path (Join-Path $PSScriptRoot 'qa-desktop.cs')
}
if ($Probe) {
    if ($Fail) { throw 'intentional smoke failure' }
    [DeskQa.Desktop]::Name()
    $env:ACCOUNT_DESK_QA_DESKTOP
    $Message
    # A test client may launch more processes after its own startup.
    & pwsh.exe -NoProfile -NonInteractive -Command {
        Add-Type -Path ./tools/qa-desktop.cs
        [DeskQa.Desktop]::Name()
    }
    if ($LASTEXITCODE -ne 0) { throw 'Nested probe failed.' }
    return
}

$runner = Join-Path $PSScriptRoot 'qa-desktop.ps1'
$original = [DeskQa.Desktop]::Name()
$marker = $env:ACCOUNT_DESK_QA_DESKTOP
$messageText = '模拟目录 A''B $()'
$lines = @(& $runner -Entry $PSCommandPath -Options @{Probe=$true; Message=$messageText})
if ($lines.Count -ne 4 -or $lines[0] -eq $original -or $lines[0] -notmatch '^DeskQA-[a-f0-9]{32}$' -or
    $lines[0] -ne $lines[1] -or $lines[0] -ne $lines[3] -or $lines[2] -cne $messageText) {
    throw "Unexpected test desktop or argument round trip: $lines"
}
$failed = $false
try {
    $null = & $runner -Entry $PSCommandPath -Options @{Probe=$true; Fail=$true}
} catch {
    if ($_.Exception.Message -notlike 'Desktop regression failed*') { throw }
    $failed = $true
}
if (!$failed -or $marker -ne $env:ACCOUNT_DESK_QA_DESKTOP -or $original -ne [DeskQa.Desktop]::Name()) {
    throw 'Test failure was swallowed or parent environment changed.'
}
Write-Output 'PASS: private desktop, nested process, parameters, error propagation and parent isolation.'
