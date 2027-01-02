# Exercise actual interruptions only in newly created synthetic instances.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Executable, [ValidateRange(1024,65530)][int]$Port=29851)
$ErrorActionPreference='Stop'
if ($env:ACCOUNT_DESK_QA_DESKTOP -notmatch '^DeskQA-[a-f0-9]{32}$') {
    & (Join-Path $PSScriptRoot 'qa-desktop.ps1') -Entry $PSCommandPath -Options $PSBoundParameters
    return
}
$root=Split-Path -Parent $PSScriptRoot
$program=(Resolve-Path -LiteralPath $Executable).Path
$runner=Join-Path $PSScriptRoot 'disconnect-restart-smoke.mjs'
$envBefore=@{}
foreach ($name in @('WEBVIEW2_USER_DATA_FOLDER','WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS','CODEX_HOME')) {
    $envBefore[$name]=[Environment]::GetEnvironmentVariable($name,'Process')
}
function Start-DisconnectFixture {
    if ([Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners().Port -contains $Port) {
        throw "Isolated test port $Port in use"
    }
    $env:CODEX_HOME=Join-Path $data 'default-codex'
    $env:WEBVIEW2_USER_DATA_FOLDER=Join-Path $run ('view-'+$Port)
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-address=127.0.0.1 --remote-debugging-port=$Port"
    Start-Process -FilePath $program -ArgumentList '--data-dir',('"'+$data+'"') -WindowStyle Hidden -PassThru
}
function Invoke-DisconnectProbe([string]$phase) {
    node $runner $phase $data $Port $stage
    if ($LASTEXITCODE) { throw "Disconnect probe failed in $stage during $phase" }
}
function Stop-DisconnectFixture {
    if ($app -and !$app.HasExited) {
        if ($app.Path -ne $program) { throw 'Only the test child may be stopped' }
        Stop-Process -InputObject $app -Force
        if (!$app.WaitForExit(5000)) { throw 'The synthetic instance did not terminate' }
    }
}
$app=$null
$held=$null
try {
    foreach ($stage in @('before-logout','during-logout','after-cleanup','before-commit')) {
        $run=Join-Path $root ('.qa\desktop-restart-'+[Guid]::NewGuid().ToString('N'))
        $data=Join-Path $run 'data'
        node (Join-Path $PSScriptRoot 'desktop-smoke.mjs') fixture $data CodexSafety
        if ($LASTEXITCODE) { throw 'Cannot create isolated test data' }
        Invoke-DisconnectProbe 'prepare'
        $app=Start-DisconnectFixture
        Invoke-DisconnectProbe 'begin'
        if ($stage -in @('after-cleanup','before-commit')) {
            if ($stage -eq 'before-commit') {
                # Block replacement of this synthetic vault after the intent
                # is durable. The failure must leave a recoverable journal.
                $held=[IO.File]::Open((Join-Path $data 'accounts.vault'), 'Open', 'Read', 'Read')
            }
            [IO.File]::WriteAllText((Join-Path $data 'reply'), '1')
            Invoke-DisconnectProbe 'finish'
        }
        Stop-DisconnectFixture
        if ($held) { $held.Dispose();$held=$null }
        $Port++
        $app=Start-DisconnectFixture
        Invoke-DisconnectProbe 'verify'
        Stop-DisconnectFixture
        Write-Output "PASS $stage with cold restart and no replay"
    }
} finally {
    if ($held) { $held.Dispose() }
    Stop-DisconnectFixture
    foreach ($name in $envBefore.Keys) {
        if ($null -eq $envBefore[$name]) {
            [Environment]::SetEnvironmentVariable($name,[NullString]::Value,'Process')
        } else {
            [Environment]::SetEnvironmentVariable($name,$envBefore[$name],'Process')
        }
    }
}
