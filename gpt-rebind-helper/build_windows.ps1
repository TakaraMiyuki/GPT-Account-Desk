# Build the single-file helper embedded into the Account Desk executable.
# Requirements: Python 3.10+ with PyInstaller and curl_cffi installed.
$ErrorActionPreference = 'Stop'
$helperDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $helperDir
$outputDir = Join-Path $repoRoot 'src-tauri\embedded'
$workDir = Join-Path $env:TEMP 'account-desk-helper-build'
$specDir = Join-Path $env:TEMP 'account-desk-helper-spec'

New-Item -ItemType Directory -Force -Path $outputDir | Out-Null
Push-Location $helperDir
try {
    python -m PyInstaller `
        --noconfirm --clean --onefile `
        --name account-desk-helper `
        --paths $helperDir `
        --distpath $outputDir `
        --workpath $workDir `
        --specpath $specDir `
        helper_entry.py
    if ($LASTEXITCODE -ne 0) { throw "PyInstaller failed with exit code $LASTEXITCODE" }
    $built = Join-Path $outputDir 'account-desk-helper.exe'
    if (-not (Test-Path -LiteralPath $built -PathType Leaf)) { throw "Helper output missing: $built" }
    Write-Output "Built $built"
} finally {
    Pop-Location
}
