[CmdletBinding()]
param(
    [string]$Executable = 'src-tauri/target/release/account-desk.exe',
    [switch]$CheckStoreDiscovery,
    [ValidateRange(1024,65535)]
    [int]$Port = 19746,
    [ValidateSet('Offline','DefaultLogs','LivePrice','LiveRadar','Ranking','Market','Update','UpdateLive','Pool','Compact','Team','TeamLive','CodexSafety','Health','Rebind','Fingerprint','Archive','Editor','Cluster','Performance','PerformanceLarge')]
    [string]$Scenario = 'Team',
    [switch]$SkipClipboard
)

$ErrorActionPreference = 'Stop'
if ($env:ACCOUNT_DESK_QA_DESKTOP -notmatch '^DeskQA-[a-f0-9]{32}$') {
    & (Join-Path $PSScriptRoot 'qa-desktop.ps1') -Entry $PSCommandPath -Options $PSBoundParameters
    return
}
$root = Split-Path -Parent $PSScriptRoot
$program = (Resolve-Path -LiteralPath $Executable).Path
$run = Join-Path $root ('.qa\desktop-' + (New-Guid).ToString('N'))
$data = Join-Path $run 'data'
$endpoint = "http://127.0.0.1:$Port"
$previousBrowserArgs = $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
$previousBrowserDir = $env:WEBVIEW2_USER_DATA_FOLDER
$previousCodexHome = $env:CODEX_HOME
$previousPath = $env:PATH
$previousTeamUrl = $env:TEAM_SERVER_URL
$previousNoProxy = $env:NO_PROXY
$previousMockLog = $env:TEAM_MOCK_LOG
$previousNodeOptions = $env:NODE_OPTIONS
$app = $null
$mock = $null

# Native stderr can start with "#< CLIXML" when a nested Windows
# PowerShell command fails. Preserve the whole Node exception as UTF-8 text.
function Invoke-SmokeNode([string]$Stage, [string[]]$Arguments) {
    [void][IO.Directory]::CreateDirectory($run)
    $stdout = Join-Path $run "$Stage.stdout.log"
    $stderr = Join-Path $run "$Stage.stderr.log"
    # All arguments are Windows paths or single tokens, without trailing slashes.
    $quoted = $Arguments | ForEach-Object { '"' + $_ + '"' }
    $proc = Start-Process -FilePath 'node.exe' -ArgumentList $quoted -WindowStyle Hidden `
        -RedirectStandardOutput $stdout -RedirectStandardError $stderr -Wait -PassThru
    Get-Content -LiteralPath $stdout -Encoding UTF8
    $diagnostic = Get-Content -LiteralPath $stderr -Raw -Encoding UTF8
    if ($proc.ExitCode -ne 0) {
        throw "$Scenario $Stage failed (node exit $($proc.ExitCode)). See $stderr`n$diagnostic"
    }
    if ($diagnostic) { Write-Warning $diagnostic }
}

try {
    try {
        $portOccupied = [bool](Invoke-RestMethod -Uri "$endpoint/json/version" -TimeoutSec 1)
    } catch {
        $portOccupied = $false
    }
    if ($portOccupied) {
        throw "Another WebView2 debug session is using port $Port. Choose a different -Port."
    }

    $fixture = switch ($Scenario) {
        'Compact' { 'fixture' }
        'Offline' { 'fixture' }
        'CodexSafety' { 'fixture' }
        'Health' { 'fixture' }
        'Rebind' { 'fixture' }
        'Fingerprint' { 'fixture' }
        'Editor' { 'fixture' }
        'Archive' { 'fixture' }
        'Team' { 'team-fixture' }
        'TeamLive' { 'team-live-fixture' }
        'Ranking' { 'ranking-fixture' }
        'Pool' { 'pool-fixture' }
        'Cluster' { 'pool-fixture' }
        'Performance' { 'pool-fixture' }
        'PerformanceLarge' { 'pool-fixture' }
        'Market' { 'market-fixture' }
        default { 'empty-fixture' }
    }
    if ($Scenario -eq 'TeamLive') {
        foreach ($name in @('TEAM_SERVER_URL','TEAM_ID','TEAM_TOKEN','TEAM_KEY')) {
            if (![Environment]::GetEnvironmentVariable($name)) { throw "$name is required for TeamLive." }
        }
        $env:NO_PROXY = "127.0.0.1,localhost,$(([uri]$env:TEAM_SERVER_URL).Host)"
    }
    if ($Scenario -eq 'Team') {
        $teamPort = if ($Port -lt 65535) { $Port + 1 } else { 19762 }
        [void][IO.Directory]::CreateDirectory($run)
        $env:TEAM_SERVER_URL = "http://127.0.0.1:$teamPort"
        $env:NO_PROXY = "127.0.0.1,localhost"
        $env:TEAM_MOCK_LOG = Join-Path $run 'team-mock-requests.jsonl'
        $mock = Start-Process -FilePath 'node' -ArgumentList @(('"' + (Join-Path $PSScriptRoot 'team-mock.mjs') + '"'), $teamPort) -WindowStyle Hidden -PassThru
        $mockReady = $false
        for ($attempt = 0; $attempt -lt 30; $attempt++) {
            try {
                $health = Invoke-RestMethod -Uri "http://127.0.0.1:$teamPort/health" -TimeoutSec 1
                if ($health.status -eq 'ok') { $mockReady = $true; break }
            } catch {}
            Start-Sleep -Milliseconds 200
        }
        if (!$mockReady) { throw 'Timed out waiting for the team mock server.' }
    }
    if ($CheckStoreDiscovery) {
        if ($Scenario -ne 'DefaultLogs') { throw 'Use CheckStoreDiscovery with DefaultLogs.' }
        $fixture = 'store-fixture'
    }
    Invoke-SmokeNode 'fixture' @((Join-Path $PSScriptRoot 'desktop-smoke.mjs'), $fixture, $data, $Scenario)

    $env:CODEX_HOME = Join-Path $data 'default-codex'
    if ($Scenario -eq 'DefaultLogs') {
        $sessions = Join-Path $env:CODEX_HOME 'sessions'
        [void][IO.Directory]::CreateDirectory($sessions)
        Copy-Item -LiteralPath (Join-Path $data 'fixture-sessions-atlas/rollout-synthetic-a.jsonl') -Destination $sessions
        if ($CheckStoreDiscovery) {
            $env:PATH = (($previousPath -split ';') | Where-Object {
                $_ -and !(Test-Path -LiteralPath (Join-Path $_ 'codex.exe'))
            }) -join ';'
        }
    }

    $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $run 'webview'
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$Port --remote-debugging-address=127.0.0.1"
    $app = Start-Process -FilePath $program -ArgumentList '--data-dir', ('"' + $data + '"') -WindowStyle Hidden -PassThru
    $env:NODE_OPTIONS = $previousNodeOptions
    $env:PATH = $previousPath
    $connected = $false
    for ($attempt = 0; $attempt -lt 40; $attempt++) {
        if ($app.HasExited) { throw "App exited with code $($app.ExitCode)." }
        try {
            $pages = Invoke-RestMethod -Uri "$endpoint/json/list" -TimeoutSec 1
            if ($pages | Where-Object { $_.url -like '*tauri.localhost*' }) {
                $connected = $true
                break
            }
        } catch {}
        Start-Sleep -Milliseconds 300
    }
    if (!$connected) { throw 'Timed out waiting for the local WebView2 debugger.' }

    $mode = switch ($Scenario) {
        'Compact' { 'compact' }
        'Offline' { 'desktop' }
        'CodexSafety' { 'safety' }
        'Health' { 'health' }
        'Rebind' { 'rebind' }
        'Fingerprint' { 'fingerprint' }
        'Editor' { 'editor' }
        'Archive' { 'archive' }
        'Team' { 'team' }
        'TeamLive' { 'team-live' }
        'DefaultLogs' { 'empty' }
        'LivePrice' { 'live' }
        'LiveRadar' { 'live-radar' }
        'Ranking' { 'ranking' }
        'Pool' { 'pool' }
        'Cluster' { 'cluster' }
        'Performance' { 'performance' }
        'PerformanceLarge' { 'performance-large' }
        'Market' { 'market' }
        'Update' { 'update' }
        'UpdateLive' { 'update-live' }
    }
    if ($CheckStoreDiscovery) { $mode = 'store' }
    $clipboardMode = if ($SkipClipboard) { 'skip-clipboard' } else { 'check-clipboard' }
    Invoke-SmokeNode 'verify' @((Join-Path $PSScriptRoot 'desktop-smoke.mjs'), $mode, $data, $endpoint, $run, $app.Id, $clipboardMode, (Get-FileHash -LiteralPath $program).Hash)
    if ($Scenario -eq 'Cluster') {
        Start-Sleep -Milliseconds 550
        $app.Refresh()
        if ($app.HasExited -or [DeskQa.Desktop]::ClientVisible($app.Id, '账号簿')) { throw 'Client was not hidden in the tray.' }
        $again = Start-Process -FilePath $program -ArgumentList '--data-dir', ('"' + $data + '"') -WindowStyle Hidden -PassThru
        try {
            if (!$again.WaitForExit(8000) -or $again.ExitCode -ne 0) { throw 'Second launch failed.' }
            $wait = [Diagnostics.Stopwatch]::StartNew()
            while (![DeskQa.Desktop]::ClientVisible($app.Id, '账号簿')) {
                if ($app.HasExited -or $wait.ElapsedMilliseconds -gt 5000) { throw 'First instance remained hidden.' }
                Start-Sleep -Milliseconds 100
            }
            Write-Output 'PASS: launching the same isolated vault restores its tray window.'
        } finally {
            if (!$again.HasExited) { [void]$again.CloseMainWindow() }
        }
    }
    Write-Output $run
} finally {
    $env:NODE_OPTIONS = $previousNodeOptions
    if ($null -ne $app -and !$app.HasExited) {
        [void]$app.CloseMainWindow()
        if (!$app.WaitForExit(3000)) { Stop-Process -Id $app.Id -Force }
    }
    if ($null -ne $mock -and !$mock.HasExited) { Stop-Process -Id $mock.Id -Force }
    $env:TEAM_SERVER_URL = $previousTeamUrl
    $env:NO_PROXY = $previousNoProxy
    $env:TEAM_MOCK_LOG = $previousMockLog
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $previousBrowserArgs
    $env:WEBVIEW2_USER_DATA_FOLDER = $previousBrowserDir
    $env:CODEX_HOME = $previousCodexHome
    $env:PATH = $previousPath
}
