# Start the entire test process tree on a private Win32 desktop. Hiding the
# launcher alone does not stop Tauri or WebView2 from showing a window later.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Entry,
    [System.Collections.IDictionary]$Options = @{},
    [string]$Node
)
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Desktop tests require Windows.' }
$shell = (Get-Command pwsh.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
if (!('DeskQa.Desktop' -as [type])) {
    Add-Type -Path (Join-Path $PSScriptRoot 'qa-desktop.cs')
}

$name = 'DeskQA-' + [guid]::NewGuid().ToString('N')
$run = Join-Path (Get-Location) ".qa/$name"
[void][IO.Directory]::CreateDirectory($run)
$log = Join-Path $run 'output.log'
$params = @{}
foreach ($key in $Options.Keys) {
    $value = $Options[$key]
    $params[$key] = if ($value -is [switch]) { $value.IsPresent } else { $value }
}
$request = @{
    Entry = (Resolve-Path -LiteralPath $Entry).Path
    Options = $params
    Node = $Node
    Name = $name
    Log = $log
    Native = Join-Path $PSScriptRoot 'qa-desktop.cs'
}
# Serialize parameters as data, including Unicode paths, spaces and switch values.
$json = $request | ConvertTo-Json -Depth 8 -Compress
$payload = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($json))
$child = @'
$ErrorActionPreference = 'Stop'
$r = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('REQUEST_DATA')) | ConvertFrom-Json -AsHashtable
try {
    Add-Type -Path $r.Native
    if ([DeskQa.Desktop]::Name() -ne $r.Name) { throw 'Test desktop mismatch. Refusing to open test windows.' }
    [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
    $env:ACCOUNT_DESK_QA_DESKTOP = $r.Name
    if ($r.Node) {
        & $r.Node $r.Entry *> $r.Log
        exit $LASTEXITCODE
    }
    $options = $r.Options
    & $r.Entry @options *> $r.Log
    if (!$?) { exit 1 }
    exit 0
} catch {
    ($_ | Out-String) | Add-Content -LiteralPath $r.Log -Encoding utf8
    exit 1
}
'@
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($child.Replace('REQUEST_DATA', $payload)))
$code = [DeskQa.Desktop]::Run($name, $shell, (Get-Location).Path, $encoded)
if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -Encoding UTF8 }
if ($code -ne 0) { throw "Desktop regression failed ($code). See $log" }
