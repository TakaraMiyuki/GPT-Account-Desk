[CmdletBinding()]
param(
    [string]$Executable = 'src-tauri/target/release/account-desk.exe',
    [ValidateRange(1024,65535)][int]$Port = 19751,
    [switch]$SimulateFailure,
    [ValidateSet('Inherited','Missing','Override','Empty')][string]$ProxyCase
)

$ErrorActionPreference = 'Stop'
if ($env:ACCOUNT_DESK_QA_DESKTOP -notmatch '^DeskQA-[a-f0-9]{32}$') {
    & (Join-Path $PSScriptRoot 'qa-desktop.ps1') -Entry $PSCommandPath -Options $PSBoundParameters
    return
}
$root = Split-Path -Parent $PSScriptRoot
$source = (Resolve-Path -LiteralPath $Executable).Path
$run = Join-Path $root ('.qa\update-' + [guid]::NewGuid().ToString('N'))
$install = Join-Path $run 'old client'
$stage = Join-Path $install '.account-desk-update-smoke'
$data = Join-Path $run 'custom data 汉字'
$clientPath = Join-Path $install 'Existing Account Desk.exe'
$dllSource = Join-Path (Split-Path -Parent $source) 'WebView2Loader.dll'
$endpoint = "http://127.0.0.1:$Port/json/list"
[void][IO.Directory]::CreateDirectory($stage)
Copy-Item -LiteralPath $source -Destination $clientPath
Copy-Item -LiteralPath $dllSource -Destination $install
if (!$SimulateFailure) {
    Copy-Item -LiteralPath $source -Destination (Join-Path $stage 'Account Desk.exe')
}
Copy-Item -LiteralPath $dllSource -Destination $stage
node (Join-Path $PSScriptRoot 'desktop-smoke.mjs') empty-fixture $data
if ($LASTEXITCODE -ne 0) { throw 'Could not prepare the synthetic account vault.' }
$vault = Join-Path $data 'accounts.vault'
$hash = (Get-FileHash -LiteralPath $vault).Hash
$previousBrowserDir = $env:WEBVIEW2_USER_DATA_FOLDER
$previousBrowserArgs = $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
$previousCodexHome = $env:CODEX_HOME
$previousStage = $env:ACCOUNT_DESK_UPDATE_STAGE
$env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $run 'webview'
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$Port --remote-debugging-address=127.0.0.1"
$env:CODEX_HOME = Join-Path $run 'codex'
$env:ACCOUNT_DESK_UPDATE_STAGE = $stage
$helper = $null
$proxyBefore = @{}

try {
    if ($ProxyCase) {
        foreach ($name in 'HTTPS_PROXY','ALL_PROXY','NO_PROXY','HTTP_PROXY') {
            $proxyBefore[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
            if ($ProxyCase -ne 'Inherited') {
                [Environment]::SetEnvironmentVariable($name, [NullString]::Value, 'Process')
            }
        }
        if ($ProxyCase -eq 'Override') {
            $env:HTTPS_PROXY = 'http://127.0.0.1:1'
            $env:NO_PROXY = 'localhost,127.0.0.1'
        } elseif ($ProxyCase -eq 'Empty') {
            [Environment]::SetEnvironmentVariable('HTTPS_PROXY', '', 'Process')
            if ($null -eq [Environment]::GetEnvironmentVariable('HTTPS_PROXY','Process')) { throw 'Empty tests require .NET 9 or newer.' }
        }
    }
    $old = Start-Process -FilePath $clientPath -ArgumentList '--data-dir', ('"' + $data + '"') -WindowStyle Hidden -PassThru
    $ready = $false
    for ($attempt = 0; $attempt -lt 30; $attempt++) {
        if ($old.HasExited) { throw 'The original synthetic client exited early.' }
        try {
            $pages = Invoke-RestMethod -Uri $endpoint -TimeoutSec 1
            $ready = [bool]($pages | Where-Object url -like '*tauri.localhost*')
        } catch {}
        if ($ready) { break }
        Start-Sleep -Milliseconds 200
    }
    if (!$ready) { throw 'The original synthetic client did not start.' }
    $job = @{executable=$clientPath; pid=$old.Id; dataDir=$data} | ConvertTo-Json -Compress
    [IO.File]::WriteAllText((Join-Path $stage 'job.json'), $job)
    $script = [IO.File]::ReadAllText((Join-Path $root 'src-tauri/src/apply-update.ps1'))
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($script))
    $powershell = Join-Path $env:SystemRoot 'System32/WindowsPowerShell/v1.0/powershell.exe'
    $helper = Start-Process -FilePath $powershell -ArgumentList '-NoProfile','-NonInteractive','-EncodedCommand',$encoded -WindowStyle Hidden -PassThru
    Stop-Process -Id $old.Id
    if (!$SimulateFailure) {
        if (!$helper.WaitForExit(25000) -or $helper.ExitCode -ne 0) { throw 'The update helper did not complete.' }
        if (Test-Path -LiteralPath $stage) { throw 'Successful update staging was not cleared.' }
    }
    $recent = $null
    for ($attempt = 0; $attempt -lt 20; $attempt++) {
        $recent = Get-CimInstance Win32_Process -Filter "Name = 'Existing Account Desk.exe'" |
            Where-Object { $_.ExecutablePath -eq $clientPath -and $_.ProcessId -ne $old.Id }
        if ($recent) { break }
        Start-Sleep -Milliseconds 250
    }
    if (!$recent -or !$recent.CommandLine.Contains($data) -or (Get-FileHash -LiteralPath $vault).Hash -ne $hash) {
        throw 'The restarted client did not retain the custom account vault.'
    }
    $ready = $false
    for ($attempt = 0; $attempt -lt 20; $attempt++) {
        try {
            $pages = Invoke-RestMethod -Uri $endpoint -TimeoutSec 1
            $ready = [bool]($pages | Where-Object url -like '*tauri.localhost*')
        } catch {}
        if ($ready) { break }
        Start-Sleep -Milliseconds 250
    }
    if (!$ready) { throw 'The restarted WebView was not found.' }
    if ($ProxyCase) {
        node (Join-Path $PSScriptRoot 'update-proxy-smoke.mjs') $data $Port $ProxyCase
        if ($LASTEXITCODE) { throw 'Proxy verification failed on the replacement client.' }
    }
    if ($SimulateFailure) {
        if ((Get-FileHash -LiteralPath $clientPath).Hash -ne (Get-FileHash -LiteralPath $source).Hash -or
            (Get-FileHash -LiteralPath (Join-Path $install 'WebView2Loader.dll')).Hash -ne (Get-FileHash -LiteralPath $dllSource).Hash) {
            throw 'The update helper did not restore the original program files.'
        }
        Write-Output 'PASS: a failed partial update restores both program files and restarts with the original custom vault.'
    } else {
        Write-Output 'PASS: updater waits for the old process, replaces both program files, and restarts with the original custom vault.'
    }
    Write-Output $run
} finally {
    foreach ($name in $proxyBefore.Keys) {
        if ($null -eq $proxyBefore[$name]) {
            [Environment]::SetEnvironmentVariable($name, [NullString]::Value, 'Process')
        } else {
            [Environment]::SetEnvironmentVariable($name, $proxyBefore[$name], 'Process')
        }
    }
    if ($helper -and !$helper.HasExited) { Stop-Process -Id $helper.Id -Force }
    Get-Process -Name 'Existing Account Desk' -ErrorAction SilentlyContinue |
        Where-Object Path -eq $clientPath | Stop-Process -Force
    $env:WEBVIEW2_USER_DATA_FOLDER = $previousBrowserDir
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $previousBrowserArgs
    $env:CODEX_HOME = $previousCodexHome
    $env:ACCOUNT_DESK_UPDATE_STAGE = $previousStage
}
