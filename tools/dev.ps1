[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('Setup','Check','Dev','Build','Smoke','Status')]
    [string]$Task,
    [ValidateRange(1024,65535)]
    [int]$Port = 1420,
    [switch]$Release,
    [switch]$SkipClipboard,
    [string]$ReviewedDelta,
    [switch]$SkipDeploy
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

function Assert-Exit([string]$Step) {
    if ($LASTEXITCODE -ne 0) {
        throw "$Step failed (exit code $LASTEXITCODE)."
    }
}
# WebView2 may keep its debug socket briefly after the window exits.
# Team also uses the next port for its loopback server.
function Get-ScenarioPort([int]$BasePort, [string]$ScenarioName) {
    $offset = switch ($ScenarioName) {
        'Team' { 0 }
        'CodexSafety' { 2 }
        'Fingerprint' { 3 }
        'Editor' { 4 }
        'Update' { 5 }
        'Compact' { 6 }
        'Cluster' { 7 }
    }
    if ($BasePort -gt 65528) { return (65528 + $offset) }
    return ($BasePort + $offset)
}
function Initialize-Node {
    $version = node -p 'process.versions.node'
    Assert-Exit 'Node version check'
    if ([version]$version -lt [version]'24.20.0') {
        throw "Node.js 24.20 or newer is required for the test fixture. Found $version."
    }
    if (!(Test-Path -LiteralPath 'node_modules/.bin/tauri.cmd' -PathType Leaf)) {
        npm.cmd ci
        Assert-Exit 'npm ci'
    }
}

$scenarios = @('Team','CodexSafety','Fingerprint','Update','Editor','Compact','Cluster')
function Invoke-ClientAcceptance([string]$Executable,[int]$BasePort,[bool]$Skip) {
    $hash = (Get-FileHash -LiteralPath $Executable).Hash
    if ($BasePort -eq 1420) { $BasePort = 19746 }
    foreach ($scenario in $scenarios) {
        $testPort = Get-ScenarioPort $BasePort $scenario
        $lines = & ./tools/desktop-smoke.ps1 -Executable $Executable -Scenario $scenario -Port $testPort -SkipClipboard:$Skip
        $lines
        if ($lines -notcontains "PASS: running executable SHA-256 $hash" -or
            (Get-FileHash -LiteralPath $Executable).Hash -ne $hash) {
            throw "Unexpected executable during $scenario"
        }
    }
}

Push-Location $root
$deliveryLock = $null
try {
    $localClient = Join-Path $root '.env.client.local.json'
    if ($Task -eq 'Status') {
        $config = Get-Content -LiteralPath $localClient -Raw -Encoding UTF8 | ConvertFrom-Json
        node ./tools/client-delivery.mjs status $config.executable
        Assert-Exit 'Client status'
        $processes = Get-Process -Name 'Account Desk' -ErrorAction SilentlyContinue
        $processes |
            Where-Object { $_.Path -eq $config.executable } |
            Select-Object Id,StartTime,Responding,MainWindowTitle
        Write-Output 'The hash above identifies the installed file. Check the running build in Settings > Application Update.'
        return
    }
    if ($Task -eq 'Setup') {
        npm.cmd ci
        Assert-Exit 'npm ci'
    }
    Initialize-Node
    . ./tools/rust-env.ps1
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'src-tauri\target' }
    $program = Join-Path $target 'release\account-desk.exe'

    switch ($Task) {
        'Setup' {
            $compiler = rustc -vV
            Assert-Exit 'Rust toolchain check'
            $compiler[0]
            $target = ($compiler | Where-Object { $_ -like 'host: *' }) -replace '^host: ', ''
            if (!$target) { throw 'Could not determine the Rust host target.' }
            cargo fetch --manifest-path src-tauri/Cargo.toml --target $target --locked
            Assert-Exit 'Cargo dependency fetch'
        }
        'Check' {
            node --check ./tools/desktop-smoke.mjs
            Assert-Exit 'Desktop smoke script syntax'
            npm.cmd run build
            Assert-Exit 'Frontend build'
            cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
            Assert-Exit 'Rust formatting'
            cargo test --manifest-path src-tauri/Cargo.toml --release --features tauri/custom-protocol --locked
            Assert-Exit 'Rust tests'
        }
        'Dev' {
            $data = Join-Path $root ".qa\dev-$Port"
            $webview = $env:WEBVIEW2_USER_DATA_FOLDER
            $previousCodexHome = $env:CODEX_HOME
            $env:CODEX_HOME = Join-Path $data 'default-codex'
            $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $data 'webview'
            try {
                [void][IO.Directory]::CreateDirectory($data)
                $config = Join-Path $data 'tauri.dev.json'
                $override = @{build=@{
                    devUrl="http://127.0.0.1:$Port";
                    beforeDevCommand="npm run dev -- --port $Port"
                }}
                [IO.File]::WriteAllText($config, ($override | ConvertTo-Json -Compress))
                $tauriArgs = @('run','tauri','--','dev','--config',$config)
                if ($Release) { $tauriArgs += '--release' }
                npm.cmd @tauriArgs -- -- --data-dir $data
                Assert-Exit 'Tauri dev'
            } finally {
                $env:CODEX_HOME = $previousCodexHome
                $env:WEBVIEW2_USER_DATA_FOLDER = $webview
            }
        }
        'Build' {
            $deploy = !$SkipDeploy -and (Test-Path -LiteralPath $localClient -PathType Leaf)
            if ($deploy) {
                $config = Get-Content -LiteralPath $localClient -Raw -Encoding UTF8 | ConvertFrom-Json
                . ./tools/client-lock.ps1
                $deliveryLock = Enter-ClientDelivery $config.executable
                $installed = (Get-FileHash -LiteralPath $config.executable).Hash
                node ./tools/client-delivery.mjs begin $config.executable $ReviewedDelta
                Assert-Exit 'Shared client baseline'
            }
            npm.cmd run tauri -- build --no-bundle
            Assert-Exit 'Tauri release build'
            node ./tools/verify-icon.mjs $program
            Assert-Exit 'Windows icon verification'
            if ($deploy) {
                $hash = (Get-FileHash -LiteralPath $program).Hash
                $candidate = Join-Path $root ('.qa/client-delivery/build-' + [guid]::NewGuid().ToString('N'))
                [void][IO.Directory]::CreateDirectory($candidate)
                Copy-Item -LiteralPath $program,(Join-Path (Split-Path $program) 'WebView2Loader.dll') -Destination $candidate
                $tested = Join-Path $candidate 'account-desk.exe'
                if ((Get-FileHash -LiteralPath $tested).Hash -ne $hash) { throw 'Build changed during staging.' }
                Invoke-ClientAcceptance $tested $Port $true | Tee-Object -FilePath (Join-Path $candidate 'acceptance.log')
                node ./tools/client-delivery.mjs verify $config.executable $hash
                Assert-Exit 'Source and installation verification'
                ./tools/deploy-client.ps1 -Program $tested -ExpectedHash $hash -Client $config.executable -PreviousBuild $installed -DeliveryLock $deliveryLock
                node ./tools/client-delivery.mjs record $config.executable ($scenarios -join ',')
                Assert-Exit 'Delivery receipt'
            }
        }
        'Smoke' {
            Invoke-ClientAcceptance $program $Port $SkipClipboard.IsPresent
        }
    }
} finally {
    if ($deliveryLock) { $deliveryLock.Dispose() }
    Pop-Location
}
