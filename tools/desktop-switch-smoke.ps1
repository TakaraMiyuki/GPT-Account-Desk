# Windows PowerShell 5.1 parses BOM-less scripts with the system ANSI code page.
# This file is UTF-8 with BOM; the embedded script is always read as UTF-8.
$ErrorActionPreference = 'Stop'
$source = Join-Path (Split-Path -Parent $PSScriptRoot) 'src-tauri/src/desktop_switch.ps1'
$tokens = $null
$parseErrors = $null
$text = [IO.File]::ReadAllText($source, [Text.Encoding]::UTF8)
. ([scriptblock]::Create([IO.File]::ReadAllText((Join-Path (Split-Path $source) 'desktop_otp.ps1'))))
if ($text.Replace("`r`n","`n").Replace("`n","`r`n").Length -ge 32767) { throw 'Switch source exceeds the Windows environment variable limit' }
$ast = [System.Management.Automation.Language.Parser]::ParseInput($text, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count) { throw ($parseErrors.Message -join "`n") }

# Load the actual selection logic without running the script or opening any apps.
$functions = @('Get-AuthDocuments', 'Get-WindowKey', 'Test-AuthUrl', 'Test-AuthorizationLink', 'Find-Control', 'Get-SignInButton', 'Get-LoginAction', 'Get-CurrentLoginAction', 'Get-WorkspaceChoice', 'Invoke-WorkspaceChoice',
    'Test-PasswordPage', 'Submit-LoginPassword', 'Find-LoginSubmit', 'Get-LoginSubmission', 'Confirm-Target', 'Get-DesktopLoginResult',
    'Test-PrivateWindow', 'Test-PrivateMarker', 'Test-EmailEdit', 'Test-NewLoginView', 'Submit-LoginEmail')
foreach ($definition in $ast.FindAll({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -in $functions
}, $false)) {
    . ([scriptblock]::Create($definition.Extent.Text))
}
foreach ($name in @('profileName', 'continueName', 'passwordSignInName', 'passwordContinueName')) {
    $assignment = $ast.Find({
        param($node)
        $node -is [System.Management.Automation.Language.AssignmentStatementAst] -and
            $node.Left -is [System.Management.Automation.Language.VariableExpressionAst] -and
            $node.Left.VariablePath.UserPath -eq $name
    }, $false)
    . ([scriptblock]::Create($assignment.Extent.Text))
}
$button = 'button'
$edit = 'edit'
$textType = 'text'
$heading = 'header'
$menuItem = 'menuItem'
$menuType = 'menu'
$document = 'document'
$target = @{ email = 'target@example.test' }
$privateExisting = [Collections.Generic.HashSet[string]]::new()
$loginWindow = $null

function New-Control($type, $name, [string]$id, [switch]$Disabled, [switch]$Hidden, [switch]$Focusable, [switch]$Password) {
    [pscustomobject]@{
        Type = $type
        Current = [pscustomobject]@{
            Name = $name
            AutomationId = $id
            IsEnabled = !$Disabled
            IsOffscreen = [bool]$Hidden
            IsKeyboardFocusable = [bool]$Focusable
            IsPassword = [bool]$Password
            IsReadOnly = $false
        }
    }
}
$scanCount = 0
function Find-Controls($root, $type) {
    $script:scanCount++
    if ($root -is [pscustomobject] -and $root.Type -eq 'menu') { $root = $root.Controls }
    $root | Where-Object { $_.Type -eq $type -and $_.Current.IsEnabled -and !$_.Current.IsOffscreen }
}
function Get-ValuePattern($control) { $control }
function Get-LoginViews { $script:views }
function Get-CodexPage { $script:desktopControls }
function Open-ProfileMenu($root) { $script:menuAvailable }
function Wait-For($seconds, $find) {
    for ($attempt = 0; $attempt -lt 3; $attempt++) {
        $result = & $find
        if ($result) { return $result }
    }
}

function Assert-Equal($actual, $expected, $message) {
    if ($actual -cne $expected) { throw "$message. Expected '$expected', got '$actual'." }
}

foreach ($label in @('InPrivate 浏览','InPrivate (2)浏览','InPrivate (12) Browsing','InPrivate (3)','InPrivate (2)瀏覽','Incognito (2)','無痕 (2)','无痕 (12)','Private Window (2)')) {
    Assert-Equal (Test-PrivateMarker $label) $true 'Recognize private window counts'
}
foreach ($label in @('InPrivate (0)浏览','InPrivate (other)浏览','关闭 InPrivate (2)浏览','InPrivate (2)浏览 - page','普通窗口','Incognito (0)','Page - Incognito (2)','Private Window (2) page')) {
    Assert-Equal (Test-PrivateMarker $label) $false 'Require a complete private marker'
}
$radio='radio'
$listItem='listItem'
$picker=New-Control $heading '选择工作空间' 'picker'
$personal=New-Control $radio '个人空间' 'personal'
$firstTeam=New-Control $radio '设计部' 'first'
$secondTeam=New-Control $radio 'Development' 'second'
$view=[pscustomobject]@{Root=@($picker,$firstTeam,$secondTeam,$personal);Path='/login';Key='picker';Window='workspace-window'}
Assert-Equal (Get-WorkspaceChoice $view).Name '设计部' 'Choose first named team without requiring a plan label'
$view.Root=@($picker,$personal,$firstTeam,$secondTeam)
Assert-Equal (Get-WorkspaceChoice $view).Name '设计部' 'Skip personal when listed first'
$firstTeam.Current.IsEnabled=$false
Assert-Equal (Get-WorkspaceChoice $view).Name 'Development' 'Skip disabled workspace'
$view.Root=@($picker,$personal)
Assert-Equal (Get-WorkspaceChoice $view).Name '个人空间' 'Only personal remains'
$view.Root=@($personal,$secondTeam)
Assert-Equal (Get-WorkspaceChoice $view) $null 'Do not touch unrelated actions'
$view.Root=@((New-Control $heading 'Choose a workspace' 'heading'),(New-Control $button 'Continue' 'next'),(New-Control $button 'Design Studio' 'team'),(New-Control $button 'Personal workspace' 'me'))
Assert-Equal (Get-WorkspaceChoice $view).Name 'Design Studio' 'Buttons on picker'
$view.Root += New-Control $textType 'Choose a workspace' 'duplicate'
$loginWindow='workspace-window'
$views=@($view)
function Invoke-Control($control) { $script:clicked = $control.Current.AutomationId; $true }
Assert-Equal (Invoke-WorkspaceChoice) $true 'Activate first team even with repeated heading'
Assert-Equal $clicked 'team' 'Only the named workspace was activated'
$views=@($view,$view)
Assert-Equal (Invoke-WorkspaceChoice) $false 'Skip multiple private documents'
$views=@($view)
$loginWindow='other-window'
Assert-Equal (Invoke-WorkspaceChoice) $false 'Skip different private window'
$loginWindow=$null
$scanCount=0
Write-Output 'PASS: Team workspace preference and personal fallback'
$submitted = [Collections.Generic.HashSet[string]]::new()
$emailField = New-Control $edit '电子邮件地址' '_R_35H1_-email'
$emailField.Current | Add-Member NoteProperty Value 'different@example.test'
$views = @(@{ Window='auth'; Key='email'; Path='/log-in'; Root=@($emailField, (New-Control $button '继续')) })
$emailAction = Get-LoginAction
Assert-Equal $emailAction.Step 'email' 'Recognize localized email edit'
Assert-Equal (Submit-LoginEmail $emailAction) 'email-conflict' 'Never overwrite a different address'
$views[0].Root += New-Control $edit 'Email address'
Assert-Equal (Get-LoginAction) $null 'Ambiguous email controls must be ignored'
$scanCount = 0
$modern = @(New-Control $button '继续登录'; New-Control $button '使用其他方式登录')
Assert-Equal (Get-SignInButton $modern).Current.Name '继续登录' 'Prefer the modern primary login button'
Assert-Equal $scanCount 1 'Match all sign-in labels with one scan'
Assert-Equal (Get-SignInButton @((New-Control $button '继续登录'),(New-Control $button '继续登录'))) $null 'Ignore ambiguous sign-in controls'
Assert-Equal (Get-SignInButton @(New-Control $button '继续使用 ChatGPT')).Current.Name '继续使用 ChatGPT' 'Keep the older Chinese login button'

$disabledLogin = New-Control $button '登录' -Disabled
$hiddenLogin = New-Control $button '登录' -Hidden
$continue = New-Control $button '继续' -Focusable
Assert-Equal (Find-LoginSubmit @($disabledLogin, $hiddenLogin, $continue) 'password').Current.Name '继续' 'Use the enabled password continuation'
$login = New-Control $button '登录' -Focusable
Assert-Equal (Find-LoginSubmit @($continue, $login) 'password').Current.Name '登录' 'Prefer enabled sign-in over continuation for passwords'

$submitted = [Collections.Generic.HashSet[string]]::new()
[void]$submitted.Add('email')
$original = @{ Step = 'password'; View = @{ Window = 'auth'; Key = 'old' } }
$passwordField = New-Control $edit '密码' -Password
$views = @(@{ Window = 'auth'; Key = 'reloaded'; Path = '/log-in/password'; Root = @($passwordField, $continue) })
$current = Get-CurrentLoginAction $original
Assert-Equal $current.View.Key 'reloaded' 'Reacquire the password field in the same authorized window'
Assert-Equal (Get-LoginSubmission $original $current.View.Key).Submit.Current.Name '继续' 'Submit the document that received the password'
Assert-Equal (Get-LoginSubmission $original 'old') $null 'Do not treat a same-step reload as a successful submission'
$views[0].Window = 'other-window'
Assert-Equal (Get-CurrentLoginAction $original) $null 'Do not move credential entry to another browser window'

function New-PasswordField([int]$runtime) {
    $field = New-Control $edit '密码' -Password
    $field | Add-Member NoteProperty Runtime $runtime
    $field | Add-Member ScriptMethod GetRuntimeId { if ($this.Runtime) { 42, $this.Runtime } }
    $field | Add-Member ScriptMethod SetFocus {
        $script:focusCount++
        if ($this.Runtime -eq 1) { $script:views[0].Root[0] = New-PasswordField 2 }
    }
    $field | Add-Member ScriptMethod SetValue {
        $script:writes++
        $script:writtenId = $this.Runtime
        if ($this.Runtime -eq 3) { $script:views[0].Root[0] = New-PasswordField 4 }
        if ($this.Runtime -eq 5) { throw 'Stale write' }
    }
    $field
}
function Invoke-Control($control) { $script:clicks++; $true }
$clicks = $writes = $focusCount = 0
$views = @(@{ Window='auth'; Key='old'; Path='/log-in/password'; Root=@((New-PasswordField 1), $continue) })
Assert-Equal (Submit-LoginPassword $original 'fixture') 'sent' 'A field replaced during focus must be reacquired'
Assert-Equal $focusCount 2 'Focus the replacement edit'
Assert-Equal $writtenId 2 'Never write the stale control'
Assert-Equal (Test-PasswordPage 'old') $true 'Detect a stalled password form'
Assert-Equal (Test-PasswordPage 'replacement') $false 'Do not cut short a new challenge'
$views[0].Root[0] = New-PasswordField 0
Assert-Equal (Submit-LoginPassword $original 'fixture') 'password-field' 'Missing runtime id must fail closed'
$views[0].Root[0] = New-PasswordField 3
Assert-Equal (Submit-LoginPassword $original 'fixture') 'password-submit' 'Never click after a post-write replacement'
$views[0].Root[0] = New-PasswordField 5
Assert-Equal (Submit-LoginPassword $original 'fixture') 'password-field' 'Do not retry an uncertain write'
$views[0].Key = 'other'
Assert-Equal (Submit-LoginPassword $original 'fixture') 'password-field' 'Never write to a changed document'
$views[0].Key = 'old'
$views[0].Window = 'other'
Assert-Equal (Submit-LoginPassword $original 'fixture') 'password-field' 'Never write to another window'
Assert-Equal (Submit-LoginPassword @{ Step='otp' } 'fixture') 'password-field' 'OTP must use its own path'
Assert-Equal $writes 3 'Each identified form receives at most one write'
Assert-Equal $clicks 1 'Only the stable form is submitted once'
Write-Output 'PASS: password focus, replacement, identity, failed writes and single submission'

[void]$submitted.Add('password')
$code = New-Control $edit '验证码' '_r_o_-code'
$views = @(@{ Window = 'auth'; Key = '2fa'; Path = '/verify'; Root = @($code, (New-Control $textType '查看你的身份验证器应用')) })
Assert-Equal (Get-LoginAction).Step 'otp' 'Recognize the authenticator prompt outside the older MFA paths'
$views[0].Path = '/email-verification'
Assert-Equal (Get-LoginAction) $null 'Keep email verification separate from authenticator codes'
$target.email_otp = $true
Assert-Equal (Get-LoginAction) $null 'Reject a conflicting authenticator prompt'
$views[0].Root = @($code, (New-Control $textType 'Code sent to other@example.test'))
Assert-Equal (Get-LoginAction) $null 'Never fill a different mailbox'
$views[0].Root = @($code, (New-Control $textType 'Code sent to target@example.test'), $continue)
[void]$submitted.Remove('password')
Assert-Equal (Get-LoginAction) $null 'Require the password step'
[void]$submitted.Add('password')
$code.Current | Add-Member NoteProperty Value ''
$code | Add-Member ScriptMethod SetValue { param($value) $this.Current.Value = $value }
$mailAction = Get-LoginAction
Assert-Equal $mailAction.Step 'email-otp' 'Recognize an eligible email prompt'
$views[0] = @{ Window='auth'; Key='mfa'; Path='/mfa-challenge'; Root=@($code, (New-Control $heading 'Check your inbox'), $continue) }
Assert-Equal (Get-LoginAction).Step 'email-otp' 'Do not send an authenticator code to an explicit email prompt'
$views[0] = @{ Window='auth'; Key='new'; Path='/email-verification'; Root=$views[0].Root }
Assert-Equal (Submit-LoginCode $mailAction '123456') 'email-manual' 'Never follow a navigation while polling'
$code.Current.Value = '4'
Assert-Equal (Submit-LoginCode (Get-LoginAction) '123456') 'email-manual' 'Protect manual input'
$code.Current.Value = ''
$clicks = 0
Assert-Equal (Submit-LoginCode (Get-LoginAction) '123456') 'sent' 'Submit the login email code'
Assert-Equal $code.Current.Value '123456' 'Fill the single code field'
Assert-Equal $clicks 1 'Submit once'
$views[0].Root = @(foreach ($i in 1..6) {
    $digit = New-Control $edit "Digit $i"
    $digit.Current | Add-Member NoteProperty Value ''
    $digit | Add-Member ScriptMethod SetValue { param($value) $this.Current.Value = $value }
    $digit
}) + @($continue)
Assert-Equal (Submit-LoginCode (Get-LoginAction) '012345') 'sent' 'Fill split fields with a leading zero'
Assert-Equal (($views[0].Root.Current.Value) -join '') '012345' 'Preserve digit order'
[void]$submitted.Add('email-otp')
Assert-Equal (Get-LoginAction) $null 'Do not request another code'
Write-Output 'PASS: email verification eligibility, document identity, manual input and code submission'
$views[0].Path = '/verify'
$views[0].Root = @($code)
Assert-Equal (Get-LoginAction) $null 'A generic code input alone does not identify an authenticator prompt'

$desktopControls = @(New-Control $textType '欢迎使用 Codex Cloud')
Assert-Equal (Get-DesktopLoginResult) 'identity' 'The welcome page leaves the target email unverified'
$desktopControls = @(New-Control $button '打开个人资料菜单')
$menuAvailable = $false
Assert-Equal (Get-DesktopLoginResult) 'identity' 'A profile menu that cannot open leaves the target unverified'
$menuAvailable = $true
$wrongAccount = New-Control $menuItem 'different@example.test'
$rightAccount = New-Control $menuItem $target.email
$menu = [pscustomobject]@{ Type = 'menu'; Current = $desktopControls[0].Current; Controls = @($wrongAccount) }
$desktopControls += $menu
Assert-Equal (Get-DesktopLoginResult) 'identity' 'Do not confirm a different account'
$menu.Controls = @($rightAccount)
Assert-Equal (Get-DesktopLoginResult) 'ok' 'Confirm the exact target account'
$firefoxPrivate = [pscustomobject]@{
    Current = [pscustomobject]@{ Name = 'Mozilla Firefox 隐私浏览'; NativeWindowHandle = 42 }
    Controls = @()
}
Assert-Equal (Test-PrivateWindow $firefoxPrivate) $true 'Recognize a Firefox private window by its title'
$firefoxPrivatePage = [pscustomobject]@{
    Current = [pscustomobject]@{ Name = '登录或注册 - OpenAI — Mozilla Firefox Private Browsing'; NativeWindowHandle = 43 }
    Controls = @()
}
Assert-Equal (Test-PrivateWindow $firefoxPrivatePage) $true 'Recognize a Firefox private window with a page title'
$firefoxNormal = [pscustomobject]@{
    Current = [pscustomobject]@{ Name = '登录或注册 - OpenAI — Mozilla Firefox'; NativeWindowHandle = 44 }
    Controls = @()
}
Assert-Equal (Test-PrivateWindow $firefoxNormal) $false 'Do not treat a normal Firefox window as private'
$firefoxSpoof = [pscustomobject]@{
    Current = [pscustomobject]@{ Name = 'Mozilla Firefox 隐私浏览 - example'; NativeWindowHandle = 45 }
    Controls = @()
}
Assert-Equal (Test-PrivateWindow $firefoxSpoof) $false 'Require the Firefox private marker at the end of the title'

$privateExisting = [Collections.Generic.HashSet[string]]::new()
[void]$privateExisting.Add('old-key')
$loginWindow = $null
Assert-Equal (Test-NewLoginView @{ Key = 'new-key'; Window = 'window-a' }) $true 'Accept a new document in a reused private window'
Assert-Equal (Test-NewLoginView @{ Key = 'old-key'; Window = 'window-a' }) $false 'Reject a document that existed before the handoff'
$loginWindow = 'window-a'
Assert-Equal (Test-NewLoginView @{ Key = 'new-key'; Window = 'window-a' }) $true 'Keep using the first authorized window'
Assert-Equal (Test-NewLoginView @{ Key = 'new-key'; Window = 'window-b' }) $false 'Do not switch to another browser window'

# Only synthetic roots are returned. Measure how many window trees are visited.
function Get-AuthWindows([switch]$PrivateOnly) { $script:roots }
function Read-AuthUrl($control) { $control.Current.Name }
function New-WindowFixture($handle, $url) {
    $doc = New-Control $document $url
    $doc.Current | Add-Member NoteProperty ProcessId 123
    $doc.Current | Add-Member NoteProperty NativeWindowHandle $handle
    $doc | Add-Member ScriptMethod GetRuntimeId { @(1,2) }
    $doc
}
$roots = @(
    New-WindowFixture 1 'https://auth.openai.com/log-in'
    New-WindowFixture 2 'https://chatgpt.com/codex/desktop-auth'
    New-WindowFixture 3 'https://example.test/log-in'
)
$loginWindow = $null
$scanCount = 0
Assert-Equal @(Get-AuthDocuments -IncludeAuthorizationLinks).Count 2 'Snapshot both existing login and handoff pages'
Assert-Equal $scanCount 3 'Scan each window only once for the initial snapshot'
Assert-Equal @(Get-AuthDocuments -AuthorizationLinks).Count 1 'Only handoff links qualify when opening a browser'
$privateChecks = 0
function Test-PrivateWindow($root) { $script:privateChecks++; $script:isPrivate }
$loginWindow = '123:1'
$isPrivate = $true
Assert-Equal @(Get-AuthDocuments -PrivateOnly).Count 1 'Choose the pinned window'
Assert-Equal $privateChecks 1 'Avoid inspecting unrelated windows after selection'
$isPrivate = $false
Assert-Equal @(Get-AuthDocuments -PrivateOnly).Count 0 'Recheck the private marker on every lookup'
$isPrivate = $true
$roots[0].Current.Name = 'https://example.test/log-in'
Assert-Equal @(Get-AuthDocuments -PrivateOnly).Count 0 'Recheck origin after navigation'

Write-Output 'PASS: desktop login buttons, password submission, authenticator detection, Firefox private windows and reused-window filtering'
