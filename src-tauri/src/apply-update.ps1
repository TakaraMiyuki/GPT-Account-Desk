$ErrorActionPreference = 'Stop'
$stage = $env:ACCOUNT_DESK_UPDATE_STAGE
$env:ACCOUNT_DESK_UPDATE_STAGE = $null
$jobFile = Join-Path $stage 'job.json'
$job = [IO.File]::ReadAllText($jobFile) | ConvertFrom-Json
$exe = [IO.Path]::GetFullPath($job.executable)
$root = [IO.Path]::GetDirectoryName($exe)
$dll = Join-Path $root 'WebView2Loader.dll'
$nextExe = Join-Path $stage 'Account Desk.exe'
$nextDll = Join-Path $stage 'WebView2Loader.dll'
$previousExe = Join-Path $stage 'previous.exe'
$previousDll = Join-Path $stage 'previous.dll'
$parentClosed = $false
$installedExe = $false
$installedDll = $false

function Start-Client {
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $exe
    $start.WorkingDirectory = $root
    $start.UseShellExecute = $false
    if ($job.dataDir) {
        $path = [string]$job.dataDir
        $trailing = $path.Length - $path.TrimEnd([char]92).Length
        $start.Arguments = '--data-dir "' + $path + ('\' * $trailing) + '"'
    }
    [Diagnostics.Process]::Start($start)
}

try {
    $parent = Get-Process -Id $job.pid -ErrorAction SilentlyContinue
    if ($parent -and !$parent.WaitForExit(45000)) { throw 'The application did not close in time.' }
    $parentClosed = $true
    [IO.File]::Move($exe, $previousExe)
    [IO.File]::Move($dll, $previousDll)
    [IO.File]::Move($nextDll, $dll)
    $installedDll = $true
    [IO.File]::Move($nextExe, $exe)
    $installedExe = $true
    $client = Start-Client
    if (!$client -or $client.WaitForExit(3000)) { throw 'The new version did not stay running.' }
} catch {
    $recovered = $false
    if ($parentClosed) {
        try {
            if ($installedExe) { [IO.File]::Delete($exe) }
            if ($installedDll) { [IO.File]::Delete($dll) }
            if ([IO.File]::Exists($previousDll)) { [IO.File]::Move($previousDll, $dll) }
            if ([IO.File]::Exists($previousExe)) { [IO.File]::Move($previousExe, $exe) }
            [void](Start-Client)
            $recovered = $true
        } catch {}
    }
    $message = if ($recovered) { '更新失败，已恢复并重新打开旧版本。' }
        elseif (!$parentClosed) { '账号簿未及时退出，请关闭客户端后重试更新。' }
        else { "更新失败，可在以下目录找回旧版程序文件：$stage" }
    Add-Type -AssemblyName System.Windows.Forms
    [void][Windows.Forms.MessageBox]::Show($message, 'Account Desk')
    exit 1
}

foreach ($path in @($previousExe, $previousDll, $jobFile)) {
    try { [IO.File]::Delete($path) } catch {}
}
try { [IO.Directory]::Delete($stage) } catch {}
