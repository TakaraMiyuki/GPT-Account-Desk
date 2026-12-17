# Windows PowerShell 5.1 parses BOM-less scripts with the system ANSI code page.
# This file is UTF-8 with BOM; the embedded script is always read as UTF-8.
$ErrorActionPreference = 'Stop'
$source = Join-Path (Split-Path -Parent $PSScriptRoot) 'src-tauri/src/desktop_switch.ps1'
$tokens = $null
$parseErrors = $null
$text = [IO.File]::ReadAllText((Join-Path (Split-Path $source) 'login_field.ps1')) + "`n" + [IO.File]::ReadAllText($source, [Text.Encoding]::UTF8)
$ast = [System.Management.Automation.Language.Parser]::ParseInput($text, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count) { throw ($parseErrors.Message -join "`n") }

# Load the actual selection logic without running the script or opening any apps.
$functions = @('Select-LoginPasswordField', 'Find-Control', 'Get-SignInButton', 'Get-LoginAction', 'Get-CurrentLoginAction',
    'Find-LoginSubmit', 'Get-LoginSubmission', 'Confirm-Target', 'Get-DesktopLoginResult',
    'Test-PrivateWindow', 'Test-NewLoginView')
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
function Find-Controls($root, $type) {
    if ($root -is [pscustomobject] -and $root.Type -eq 'menu') { $root = $root.Controls }
    $root | Where-Object { $_.Type -eq $type -and $_.Current.IsEnabled -and !$_.Current.IsOffscreen }
}
function Get-ValuePattern($control) { $control }
function Get-LoginViews { $script:views }
function Get-CodexPage { $script:desktopControls }
function Open-ProfileMenu($root) { $script:menuAvailable }
function Wait-For($seconds, $find) { & $find }

function Assert-Equal($actual, $expected, $message) {
    if ($actual -cne $expected) { throw "$message. Expected '$expected', got '$actual'." }
}

$modern = @(New-Control $button '继续登录'; New-Control $button '使用其他方式登录')
Assert-Equal (Get-SignInButton $modern).Current.Name '继续登录' 'Prefer the modern primary login button'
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

[void]$submitted.Add('password')
$code = New-Control $edit '验证码' '_r_o_-code'
$views = @(@{ Window = 'auth'; Key = '2fa'; Path = '/verify'; Root = @($code, (New-Control $textType '查看你的身份验证器应用')) })
Assert-Equal (Get-LoginAction).Step 'otp' 'Recognize the authenticator prompt outside the older MFA paths'
$views[0].Path = '/email-verification'
Assert-Equal (Get-LoginAction) $null 'Keep email verification separate from authenticator codes'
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

Write-Output 'PASS: desktop login buttons, password submission, authenticator detection, Firefox private windows and reused-window filtering'
