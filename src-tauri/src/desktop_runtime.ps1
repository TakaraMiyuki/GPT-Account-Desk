# Invoked from the desktop helper after UI Automation initialization.
# Only act on this user's installed application. Never terminate a process.
$package = Get-AppxPackage -Name OpenAI.Codex | Select-Object -First 1
if (!$package -or $package.PackageFamilyName -ne 'OpenAI.Codex_2p2nqsd0c76g0') { Send-Step 'missing'; exit }
$image = Join-Path $package.InstallLocation 'app\ChatGPT.exe'
if (!(Test-Path -LiteralPath $image -PathType Leaf)) { Send-Step 'missing'; exit }
$session = [Diagnostics.Process]::GetCurrentProcess().SessionId
Add-Type -TypeDefinition @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class DeskRuntime {
    [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint access,bool inherit,int id);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr p);
    [DllImport("shell32.dll", CharSet=CharSet.Unicode, ExactSpelling=true)]
    static extern IntPtr CommandLineToArgvW(string cmd, out int count);
    [DllImport("kernel32.dll")] static extern IntPtr LocalFree(IntPtr ptr);
    public static string[] Split(string cmd) {
        int count;
        IntPtr argv=CommandLineToArgvW(cmd,out count);
        if(argv==IntPtr.Zero) throw new InvalidOperationException("unknown profile");
        try {
            var args=new string[count];
            for(int i=0;i<count;i++)
                args[i]=Marshal.PtrToStringUni(Marshal.ReadIntPtr(argv,i*IntPtr.Size));
            return args;
        } finally { LocalFree(argv); }
    }
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true)]
    static extern int GetPackageFullName(IntPtr process, ref uint length, StringBuilder name);
    public static string PackageName(int id){
        IntPtr proc=OpenProcess(0x1000,false,id);
        if(proc==IntPtr.Zero) return null;
        try {
            uint length=256;
            var name=new StringBuilder((int)length);
            return GetPackageFullName(proc,ref length,name)==0 ? name.ToString() : null;
        } finally { CloseHandle(proc); }
    }
    [DllImport("ntdll.dll")] static extern int NtQueryInformationProcess(IntPtr p,int what,IntPtr buf,int size,out int written);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr win);
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr win,int cmd);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr win,out uint pid);
    [DllImport("user32.dll")] static extern int GetClassName(IntPtr win,StringBuilder s,int size);
    [DllImport("user32.dll")] static extern int GetWindowTextLength(IntPtr win);
    [DllImport("user32.dll")] static extern bool EnumWindows(Visit fn,IntPtr param);
    delegate bool Visit(IntPtr win,IntPtr p);
    public static IntPtr Hidden(int id){
        IntPtr candidate=IntPtr.Zero;int count=0;
        EnumWindows(delegate(IntPtr w, IntPtr arg){
            uint pid;GetWindowThreadProcessId(w,out pid);
            if(pid==id && GetWindowTextLength(w)>0){
                var s=new StringBuilder(80); GetClassName(w,s,80);
                if(s.ToString()=="Chrome_WidgetWin_1"){count++;candidate=w;}
            }
            return true;
        },IntPtr.Zero);
        return count==1 ? candidate:IntPtr.Zero;
    }
    // Query the profile argument of a known desktop image without a WMI scan.
    public static string Args(int id){
        IntPtr proc=OpenProcess(0x1000,false,id);
        if(proc==IntPtr.Zero) return null;
        IntPtr buf=Marshal.AllocHGlobal(131072);
        try{
            int size;
            if(NtQueryInformationProcess(proc,60,buf,131072,out size)!=0 || size<16)return null;
            int length=(ushort)Marshal.ReadInt16(buf);
            IntPtr start=Marshal.ReadIntPtr(buf,IntPtr.Size);
            long offset=start.ToInt64()-buf.ToInt64();
            if(offset<0 || offset+length>size || length%2!=0)return null;
            return Marshal.PtrToStringUni(start,length/2);
        }finally{ Marshal.FreeHGlobal(buf); CloseHandle(proc); }
    }
}
"@
function Find-DesktopRuntime {
    foreach ($proc in ([Diagnostics.Process]::GetProcessesByName('ChatGPT'))) {
        if ($proc.SessionId -ne $session -or $proc.HasExited) {continue}
        if (!$proc.Path) {if ($proc.HasExited) {continue}; throw 'unknown process'}
        if ($proc.Path -ne $image) {
            if ($proc.Path -match '\\OpenAI\.Codex_[^\\]+\\app\\ChatGPT\.exe$') { throw 'client updated' }
            continue
        }
        $line = [DeskRuntime]::Args($proc.Id)
        if (!$line) { if ($proc.HasExited) {continue}; throw 'unknown profile' }
        if ($target.operation -in @('scan-temporary','scan-exclusive')) {
            $kind = Test-DesktopProfile $line $target.profile $target.home
            if ($kind -eq 'other' -and $target.operation -eq 'scan-exclusive') {
                Send-Step 'other-running'; exit
            }
            if ($kind -is [string] -and $kind -ne 'other') { $kind }
            continue
        }
        if (Test-DesktopProfile $line $target.profile) { $proc }
        elseif ($target.operation -in @('launch','ready') -and
            $target.profile.isolated -match '\\desktop-local\\temporary\\' -and
            !([DeskRuntime]::Split($line) -like '--type=*')) {
            Send-Step 'other-running'; exit
        }
    }
}
function Test-DesktopProfile([string]$line,$profile,[string]$temporaryRoot) {
    if (!$line -or [bool]$profile.native -eq [bool]$profile.isolated) {throw 'unknown profile'}
    $argv = [DeskRuntime]::Split($line)
    if ($argv -like '--type=*') {return $false}
    $dir = $null
    for ($i = 1; $i -lt $argv.Length; $i++) {
        $arg = $argv[$i]
        if ($arg -eq '--user-data-dir') {
            $i++
            $value = $argv[$i]
        } elseif ($arg -like '--user-data-dir=*') {
            $value = $arg.Substring('--user-data-dir='.Length)
        } else {continue}
        if ($dir -or !$value -or $value -like '--*') {throw 'unknown profile'}
        $dir = $value
    }
    # Native Windows activations (including notification clicks) have no flag.
    if (!$dir) {return [bool]$profile.native}
    $compare = [StringComparer]::OrdinalIgnoreCase
    if ($temporaryRoot) {
        if ($compare.Equals($dir,$profile.native)) {return $false}
        $pattern = '^' + [regex]::Escape($temporaryRoot) + '\\([0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})\\window$'
        if ($dir -match $pattern) { return $Matches[1] }
        return 'other'
    }
    if ($profile.isolated) {return $compare.Equals($dir,$profile.isolated)}
    if ($compare.Equals($dir,$profile.native)) {return $true}
    if ($dir -notmatch '\\desktop-local\\(?:instances|temporary)\\[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\\window$') {throw 'unknown profile'}
    return $false
}
function Restore-DesktopWindow($proc) {
    $proc.Refresh()
    $win=$proc.MainWindowHandle
    if ($win -eq [IntPtr]::Zero) { $win=[DeskRuntime]::Hidden($proc.Id) }
    if ($win -eq [IntPtr]::Zero) { return $false }
    [void][DeskRuntime]::ShowWindowAsync($win,9)
    [void][DeskRuntime]::SetForegroundWindow($win)
    $null=Wait-For 2 { $proc.Refresh(); $proc.MainWindowHandle -eq $win }
    return $proc.MainWindowHandle -eq $win
}
function Request-DesktopExit($proc) {
    # The desktop Quit action exits the application. WM_CLOSE may leave it in the tray.
    Add-Type -AssemblyName System.Windows.Forms
    if (!(Restore-DesktopWindow $proc)) {return $false}
    $win=$proc.MainWindowHandle
    if ($win -ne [IntPtr]::Zero -and [DeskRuntime]::GetForegroundWindow() -eq $win -and !$proc.HasExited) {
        [Windows.Forms.SendKeys]::SendWait('^q')
        if ($proc.WaitForExit(4500)) {return $true}
    }
    if ($proc.HasExited) {return $true}
    if (!$proc.CloseMainWindow()) {return $false}
    return $proc.WaitForExit(2500)
}
function Test-DesktopPackage($proc) {
    # Check the actual profile owner. An activation process may hand off and exit.
    return [DeskRuntime]::PackageName($proc.Id) -eq $package.PackageFullName
}
# Capture only this owner's Electron and Codex workers before the tree detaches.
# Retain process handles so a recycled PID cannot count as the old worker.
function Get-DesktopWorkers($owner) {
    $rows = @(Get-CimInstance Win32_Process -Filter "SessionId=$session AND (Name='ChatGPT.exe' OR Name='codex.exe')" -Property ProcessId,ParentProcessId,ExecutablePath -ErrorAction Stop)
    $seen = @{}
    $seen[[int]$owner.Id] = $true
    $appDir = (Split-Path -Parent $image) + '\'
    do {
        $added = $false
        foreach ($row in $rows) {
            $childId = [int]$row.ProcessId
            if ($seen[$childId] -or !$seen[[int]$row.ParentProcessId]) {continue}
            if (!$row.ExecutablePath -or !$row.ExecutablePath.StartsWith($appDir,[StringComparison]::OrdinalIgnoreCase)) {continue}
            $seen[$childId] = $true
            $added = $true
            try {
                $child = [Diagnostics.Process]::GetProcessById($childId)
                $null = $child.Handle
                if (!$child.HasExited) { $child }
            } catch [ArgumentException] { continue }
        }
    } while ($added)
}
function Get-SelectedRuntime {
    try {
        $found = @(Find-DesktopRuntime)
        # A notification activation can briefly overlap the existing owner before
        # it hands off. Only proceed if the next scan identifies a unique process.
        if ($found.Count -gt 1) {
            Start-Sleep -Milliseconds 350
            $found = @(Find-DesktopRuntime)
        }
    } catch {
        if ($_.Exception.Message -eq 'client updated') { Send-Step 'client-updated'; exit }
        throw
    }
    if ($found.Count -gt 1) { Send-Step 'ambiguous'; exit }
    if ($found.Count -eq 1) { $found[0] }
}
if ($target.operation -in @('scan-temporary','scan-exclusive')) {
    $live = @(Find-DesktopRuntime)
    Send-Step ('temporary:' + ($live -join ','))
    exit
}
$desktop = Get-SelectedRuntime
if (!$target.operation) {
    # Browser sign-in uses the same unique default as quick switching. Never
    # restore, exit or log out an isolated client on this path.
    if (!$target.profile.native -or !$desktop -or $desktop.MainWindowHandle -eq [IntPtr]::Zero) {
        Send-Step 'window'; exit
    }
    return $desktop
}
# Passive lookup only. Never restore a hidden window while observing exit.
if ($target.operation -eq 'watch') {
    if ($desktop) { Send-Step "open:$($desktop.Id)" } else { Send-Step 'closed' }
    exit
}
if ($target.operation -eq 'status') {
    if ($desktop) { Send-Step 'running' } else { Send-Step 'closed' }
    exit
}
if ($target.operation -eq 'probe' -or $target.operation -eq 'inspect') {
    if (!$desktop) { Send-Step 'closed'; exit }
    if ($target.profile.isolated -and $target.operation -eq 'probe') { Send-Step 'running'; exit }
    if ($desktop.MainWindowHandle -eq [IntPtr]::Zero -and !(Restore-DesktopWindow $desktop)) {Send-Step 'hidden';exit}
    Assert-NoVisibleTask
    Send-Step "open:$($desktop.Id)"
    exit
}
if ($target.operation -eq 'stop') {
    if (!$desktop) { Send-Step 'closed'; exit }
    if ($desktop.Id -ne $target.pid) { Send-Step 'changed'; exit }
    Assert-NoVisibleTask
    # A window can disappear between Restore, WM_CLOSE and WaitForExit.
    # Require a quiet interval after both owner and workers have exited.
    try { $workers = @(Get-DesktopWorkers $desktop) } catch { Send-Step 'unknown'; exit }
    try { [void](Request-DesktopExit $desktop) } catch { }
    $empty = 0
    for ($poll=0; $poll -le 36; $poll++) {
        if ($poll) { Start-Sleep -Milliseconds 150 }
        try { $owner = Get-SelectedRuntime } catch { Send-Step 'unknown'; exit }
        if (!$owner -and !($workers | Where-Object { !$_.HasExited })) {
            $empty++
            if ($empty -ge 11) { Send-Step 'closed'; exit }
        } else {
            if ($owner -and $owner.Id -ne $target.pid) { Send-Step 'changed'; exit }
            $empty = 0
        }
    }
    Send-Step 'still-running'
    exit
}
if ($target.operation -eq 'launch' -or $target.operation -eq 'ready') {
    if (!$desktop -and $target.operation -eq 'launch') {
        Send-Step "start:$image"; exit
    }
    if (!$desktop) { $desktop = Wait-For 6 { Get-SelectedRuntime } }
    if (!$desktop) {Send-Step 'launch'; exit}
    if ($desktop.MainWindowHandle -eq [IntPtr]::Zero -and $target.operation -eq 'launch') {
        [void](Restore-DesktopWindow $desktop)
    }
    $ready = Wait-For 12 {
        $desktop.Refresh()
        if (!$desktop.HasExited -and $desktop.MainWindowHandle -ne 0) { return $true }
    }
    if (!$ready -and !(Restore-DesktopWindow $desktop)) { Send-Step 'hidden'; exit }
    $desktop.Refresh()
    if ($desktop.HasExited -or $desktop.MainWindowHandle -eq [IntPtr]::Zero) { Send-Step 'launch'; exit }
    if (!(Test-DesktopPackage $desktop)) { Send-Step 'unpackaged'; exit }
    [void][DeskRuntime]::SetForegroundWindow($desktop.MainWindowHandle)
    Send-Step 'opened'; exit
}
Send-Step 'unsupported'
