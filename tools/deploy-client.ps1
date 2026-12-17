[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Program,
    [Parameter(Mandatory)][string]$ExpectedHash,
    [Parameter(Mandatory)][string]$Client
)

$ErrorActionPreference = 'Stop'
if (![IO.Path]::IsPathFullyQualified($Client)) { throw 'Provide an absolute client path.' }
$destination = Get-Item -LiteralPath $Client
$source = Get-Item -LiteralPath $Program
if ($destination.Name -ne 'Account Desk.exe' -or $destination.FullName -eq $source.FullName -or
    $destination.VersionInfo.ProductName -ne 'Account Desk' -or $source.VersionInfo.ProductName -ne 'Account Desk' -or
    ($destination.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Expected an existing, separate Account Desk installation.'
}
$folder = $destination.DirectoryName
$installedLoader = Join-Path $folder 'WebView2Loader.dll'
$newLoader = Join-Path $source.DirectoryName 'WebView2Loader.dll'
if ((Get-FileHash -LiteralPath $installedLoader).Hash -ne (Get-FileHash -LiteralPath $newLoader).Hash) {
    throw 'WebView2Loader changed. Update the executable and loader together with the client closed.'
}
$previousHash = (Get-FileHash -LiteralPath $destination.FullName).Hash
if ($previousHash -eq $ExpectedHash) {
    Write-Output "Client already matches the tested build: $Client"
    return
}

# Never terminate an active client or change its vault. A running instance
# can finish its current work using the original image until it restarts.
$backup = Join-Path $folder ('backup-before-local-' + (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + $previousHash.Substring(0,8))
[void](New-Item -ItemType Directory -Path $backup)
$old = Join-Path $backup $destination.Name
$staged = Join-Path $backup 'candidate.exe'
Copy-Item -LiteralPath $source.FullName -Destination $staged
if ((Get-FileHash -LiteralPath $staged).Hash -ne $ExpectedHash) { throw 'Build changed during verification.' }
Copy-Item -LiteralPath $installedLoader -Destination $backup
$running = Get-Process -Name 'Account Desk' -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -eq $destination.FullName }
[IO.File]::Move($destination.FullName, $old)
try {
    if ((Get-FileHash -LiteralPath $old).Hash -ne $previousHash) { throw 'Installed client changed during deployment.' }
    [IO.File]::Move($staged, $destination.FullName)
} catch {
    if (![IO.File]::Exists($destination.FullName)) { [IO.File]::Move($old, $destination.FullName) }
    throw
}
Write-Output "Installed $ExpectedHash at $Client"
Write-Output "Previous executable and loader: $backup"
if ($running) { Write-Warning 'Restart the existing Account Desk instance to load this build.' }
