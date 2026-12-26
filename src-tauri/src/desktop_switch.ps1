$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
function Initialize-SwitchClipboard {
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class SwitchClipboard {
    [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();
    [DllImport("user32.dll")] public static extern IntPtr GetClipboardOwner();
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
}
'@
}

function Send-Step([string]$step) { [Console]::WriteLine($step) }
# An enabled stop button is positive evidence. A missing one never proves all
# threads idle, so Rust also requires the user's separate acknowledgement.
function Assert-NoVisibleTask {
    $page = Get-CodexPage
    if (!$page) { Send-Step 'window'; exit }
    $active = '^(Stop( generating| response| task| turn| streaming| running task)?|Interrupt( turn| task)?|停止(生成|响应|回應|任务|任務|运行|執行|回答|輸出|输出)?|中断(任务|响应)?|中斷(任務|回應)?)(\s*[\(（].*[\)）])?$'
    foreach ($control in @(Find-Controls $page $button)) {
        if (([string]$control.Current.Name).Trim() -match $active) {
            Send-Step 'active-task'
            exit
        }
    }
}
function Confirm-SwitchTarget {
    Assert-NoVisibleTask
    Send-Step 'before-logout'
    if ([Console]::ReadLine() -cne 'continue') { exit }
}
function New-Condition($property, $value) {
    [System.Windows.Automation.PropertyCondition]::new($property, $value)
}
function Find-Controls($root, $type) {
    if ($null -eq $root) { return }
    # Filter in UIA instead of making two cross-process calls per element.
    if (!$controlFilters.ContainsKey($type)) {
        $element = [System.Windows.Automation.AutomationElement]
        $controlFilters[$type] = [System.Windows.Automation.AndCondition]::new(
            (New-Condition $element::ControlTypeProperty $type),
            (New-Condition $element::IsOffscreenProperty $false),
            (New-Condition $element::IsEnabledProperty $true))
    }
    $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $controlFilters[$type])
}
function Find-Control($root, [string]$name, $types) {
    $matchesFound = @(foreach ($type in $types) {
        Find-Controls $root $type | Where-Object { ([string]$_.Current.Name).Trim() -match $name }
    })
    if ($matchesFound.Count -eq 1) { $matchesFound[0] }
}
function Invoke-Control($control) {
    if ($null -eq $control) { return $false }
    $pattern = $null
    if ($control.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
        $pattern.Invoke()
        return $true
    }
    if ($control.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern)) {
        $pattern.Select()
        return $true
    }
    $false
}
function Open-ProfileMenu($root) {
    $profile = Find-Control $root $profileName $button
    if (!$profile) { return $false }
    $pattern = $null
    if ($profile.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$pattern)) {
        if ($pattern.Current.ExpandCollapseState -ne [System.Windows.Automation.ExpandCollapseState]::Expanded) {
            $pattern.Expand()
        }
        return $true
    }
    Invoke-Control $profile
}
function Get-ValuePattern($control) {
    $pattern = $null
    if ($control -and $control.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) {
        $pattern
    }
}
function Get-Root($process) {
    try {
        $process.Refresh()
        if ($process.MainWindowHandle -ne 0) {
            [System.Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
        }
    } catch [InvalidOperationException] {}
}
function Wait-For([int]$seconds, [scriptblock]$find) {
    $deadline = (Get-Date).AddSeconds($seconds)
    $pause = 80
    do {
        try {
            $result = & $find
            if ($result) { return $result }
        } catch [System.Windows.Automation.ElementNotAvailableException] {}
        Start-Sleep -Milliseconds $pause
        $pause = [Math]::Min(400, $pause * 2)
    } while ((Get-Date) -lt $deadline)
}
function Get-CodexPage {
    Get-Root $desktop
}
function Get-SignInButton($root) {
    $buttons = @(foreach ($control in @(Find-Controls $root $button)) {
        @{ Label = ([string]$control.Current.Name).Trim(); Control = $control }
    })
    foreach ($names in @(
        '^(Continue with ChatGPT|Sign in with ChatGPT|继续使用 ChatGPT|使用 ChatGPT (登录|登入))$',
        '^(继续登录|Continue to sign in)$',
        '^(Use another account|Use a different account|使用其他方式登录|使用其他账号|使用其他账户|使用其他帐户)$'
    )) {
        $found = @($buttons | Where-Object { $_.Label -match $names })
        if ($found.Count -eq 1) { return $found[0].Control }
    }
}
function Read-AuthUrl($control) {
    $pattern = Get-ValuePattern $control
    if ($pattern) { $pattern.Current.Value }
}
function Test-AuthUrl([string]$value) {
    $uri = $null
    [Uri]::TryCreate($value, [UriKind]::Absolute, [ref]$uri) -and
        $uri.Scheme -eq 'https' -and $uri.IsDefaultPort -and !$uri.UserInfo -and
        $uri.IdnHost -in @('auth.openai.com', 'auth0.openai.com')
}
function Test-AuthorizationLink([string]$value) {
    $uri = $null
    if (![Uri]::TryCreate($value, [UriKind]::Absolute, [ref]$uri)) { return $false }
    if ($uri.Scheme -ne 'https' -or !$uri.IsDefaultPort -or $uri.UserInfo) { return $false }
    ($uri.IdnHost -in @('auth.openai.com', 'auth0.openai.com') -and $uri.AbsolutePath -ceq '/oauth/authorize') -or
        ($uri.IdnHost -eq 'chatgpt.com' -and $uri.AbsolutePath -ceq '/codex/desktop-auth')
}
# Browsers (Edge/Chrome/Brave) may append the number of open private windows to the chrome label.
function Test-PrivateMarker([string]$name) {
    $name.Trim() -match '^(?:InPrivate(?:\s*\([1-9][0-9]*\))?(?:\s*(?:Browsing|浏览|瀏覽))?|(?:Incognito|Private(?:\s+(?:Browsing|Window))?|无痕(?:浏览|模式|式窗口)?|無痕(?:瀏覽|浏览|模式|式(?:視窗|窗口))?|隐身(?:模式|浏览)?|隱身(?:模式|瀏覽)?|隐私(?:浏览)?|隱私(?:瀏覽)?|私密(?:浏览|瀏覽)?)(?:\s*\([1-9][0-9]*\))?)$'
}
function Test-PrivateWindow($root) {
    # Firefox exposes no chrome control carrying the private marker; the window title does.
    if (([string]$root.Current.Name) -match '(?i)Mozilla Firefox\s*\(?\s*(?:Private Browsing|隐私浏览|隱私瀏覽)\s*\)?\s*$') { return $true }
    $handle = $root.Current.NativeWindowHandle
    if (!$handle) { return $false }
    # Avoid scanning all page text if the browser has a private-mode button.
    foreach ($type in @($button, $textType)) {
        foreach ($control in @(Find-Controls $root $type)) {
            if (!(Test-PrivateMarker $control.Current.Name)) { continue }
            # The raw tree keeps the document boundary between page controls and browser chrome.
            $walker = [System.Windows.Automation.TreeWalker]::RawViewWalker
            $parent = $walker.GetParent($control)
            while ($parent -and $parent.Current.ControlType -ne $document) {
                if ($parent.Current.NativeWindowHandle -eq $handle) { return $true }
                $parent = $walker.GetParent($parent)
            }
        }
    }
    $false
}
function Get-AuthWindows([switch]$PrivateOnly) {
    $sessionId = [Diagnostics.Process]::GetCurrentProcess().SessionId
    $browsers = @(Get-Process -Name msedge,chrome,firefox,brave -ErrorAction SilentlyContinue |
        Where-Object SessionId -eq $sessionId)
    $ids = @($browsers.Id)
    if (!$PrivateOnly -and $desktop) { $ids += $desktop.Id }
    $top = [System.Windows.Automation.AutomationElement]::RootElement
    $windows = $top.FindAll([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition)
    $windows | Where-Object { $_.Current.ProcessId -in $ids }
}
function Get-WindowKey($root) {
    "$($root.Current.ProcessId):$($root.Current.NativeWindowHandle)"
}
function Get-AuthDocuments([switch]$PrivateOnly, [switch]$AuthorizationLinks, [switch]$IncludeAuthorizationLinks) {
    foreach ($root in @(Get-AuthWindows -PrivateOnly:$PrivateOnly)) {
        if ($root.Current.IsOffscreen) { continue }
        $windowKey = Get-WindowKey $root
        # Only the chosen window can pass Test-NewLoginView after the first action.
        # Recheck its private marker and document origin on every lookup.
        if ($PrivateOnly -and $loginWindow -and $windowKey -ne $loginWindow) { continue }
        if ($PrivateOnly -and !(Test-PrivateWindow $root)) { continue }
        foreach ($doc in @(Find-Controls $root $document)) {
            $url = Read-AuthUrl $doc
            if ($AuthorizationLinks) {
                if (!(Test-AuthorizationLink $url)) { continue }
            } elseif (!(Test-AuthUrl $url) -and !($IncludeAuthorizationLinks -and (Test-AuthorizationLink $url))) { continue }
            [pscustomobject]@{
                Root = $doc
                Window = $windowKey
                Key = "${windowKey}:$($doc.GetRuntimeId() -join '.'):$url"
                Url = $url
                Path = ([Uri]$url).AbsolutePath
            }
        }
    }
}
function Read-CodexSignInLink {
    $copy = if (!$script:copyAttempted) {
        Find-Control (Get-CodexPage) '^(Copy (sign-in|login) link|复制(登录|登入)(链接|連結))$' $button
    }
    if ($copy) {
        $script:copyAttempted = $true
        $sequence = [SwitchClipboard]::GetClipboardSequenceNumber()
        if (Invoke-Control $copy) {
            $handoff = Wait-For 2 {
                [uint32]$owner = 0
                [void][SwitchClipboard]::GetWindowThreadProcessId([SwitchClipboard]::GetClipboardOwner(), [ref]$owner)
                $current = [SwitchClipboard]::GetClipboardSequenceNumber()
                if ($sequence -eq $current -or $owner -ne $desktop.Id) { return }
                $value = Get-Clipboard -Raw -ErrorAction SilentlyContinue
                if ($current -eq [SwitchClipboard]::GetClipboardSequenceNumber() -and (Test-AuthorizationLink $value)) {
                    [pscustomobject]@{ Url = $value; ClipboardSequence = $current }
                }
            }
            if ($handoff) { return $handoff }
        }
    }
    $links = @(Get-AuthDocuments -AuthorizationLinks | Where-Object { !$existing.Contains($_.Key) })
    if ($links.Count -eq 1) { $links[0] }
}
function Test-NewLoginView($view) {
    !$privateExisting.Contains($view.Key) -and (!$loginWindow -or $view.Window -eq $loginWindow)
}
function Get-LoginViews {
    Get-AuthDocuments -PrivateOnly | Where-Object { Test-NewLoginView $_ }
}
function Test-EmailEdit($props) {
    !$props.IsPassword -and (
        ([string]$props.Name).Trim() -match '^(?:(?:Enter (?:your )?)?E-?mail(?: address)?|(?:请?输入)?(?:电子邮件|电子邮箱|邮箱|電郵|電子郵件|電子信箱)(?:地址)?)[\s*：:]*$' -or
        $props.AutomationId -match '^(?:email(?:-input)?|username|_r_[a-z0-9_]+-email)$'
    )
}
# A workspace may have only a display name. Scope choices to the current
# private picker, not to arbitrary actions on the account or consent pages.
function Get-WorkspaceChoice($view) {
    $prompt = '^(?:(?:Choose|Select|Pick) (?:a |your |the )?(?:ChatGPT )?workspace|(?:请|請)?(?:选择|選擇)(?:你|您)?(?:的|要使用的|一个|一個)?\s*(?:ChatGPT\s*)?(?:工作区|工作空间|工作區|工作空間))[\s:：.。]*$'
    if ($view.Path -notmatch '/(?:workspace(?:s|[-_]selection)?|select[-_]workspace)(?:/|$)' -and
        !(Find-Controls $view.Root $heading | Where-Object { ([string]$_.Current.Name).Trim() -match $prompt }) -and
        !(Find-Controls $view.Root $textType | Where-Object { ([string]$_.Current.Name).Trim() -match $prompt })) { return }
    $personal = '^(?:Personal(?: (?:account|workspace))?|个人(?:空间|工作区|工作空间|账号|账户)?|個人(?:空間|工作區|工作空間|帳戶)?)(?:\s+.*)?$'
    foreach ($kind in @($radio,$listItem,$button)) {
        $options = @(Find-Controls $view.Root $kind | Where-Object {
            $name = ([string]$_.Current.Name).Trim()
            $name -and $name -notmatch '^(?:Continue|Next|Back|Cancel|Return|Allow|Authorize|Accept|Deny|Close|Log out|Sign out|Help|Settings|Menu|继续|下一步|返回|取消|授权|允许|同意|拒绝|关闭|退出登录|帮助|设置|菜单)$' -and
                $name -notmatch '^(?:Create |Add |Join |Switch |Use another |创建|新建|加入|切换|使用其他)'
        })
        if (!$options.Count) { continue }
        $own = @($options | Where-Object { $_.Current.Name.Trim() -match $personal })
        if ($own.Count -gt 1 -or ($kind -eq $button -and !$own.Count)) { return }
        $team = $options | Where-Object { $_.Current.Name.Trim() -notmatch $personal } | Select-Object -First 1
        $pick = if ($team) { $team } else { $own[0] }
        return [pscustomobject]@{ Control=$pick; Name=$pick.Current.Name; Kind=$kind }
    }
}
function Invoke-WorkspaceChoice {
    $views = @(Get-LoginViews)
    if ($views.Count -ne 1 -or $views[0].Window -ne $loginWindow) { return $false }
    $choice = Get-WorkspaceChoice $views[0]
    if (!$choice) { return $false }
    if (!(Invoke-Control $choice.Control)) { return $false }
    # Some pickers navigate on selection. Only advance a separate Next button
    # on the same picker after UIA confirms the selected option.
    if ($choice.Kind -ne $button) {
        Start-Sleep -Milliseconds 180
        $again = @(Get-LoginViews)
        if ($again.Count -eq 1 -and $again[0].Key -ceq $views[0].Key) {
            $current = Get-WorkspaceChoice $again[0]
            $selection = $null
            if ($current -and $current.Name -ceq $choice.Name -and
                $current.Control.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$selection) -and
                $selection.Current.IsSelected) {
                $next = Find-Control $again[0].Root '^(Continue|Next|继续|下一步)$' $button
                if ($next) { [void](Invoke-Control $next) }
            }
        }
    }
    return $true
}
function Get-LoginAction {
    $candidates = @(Get-LoginViews)
    if ($candidates.Count -ne 1) { return }
    $view = $candidates[0]
    foreach ($step in @('otp', 'password', 'email')) {
        if ($submitted.Contains($step)) { continue }
        if ($step -eq 'otp' -and !$submitted.Contains('password')) { continue }
        if ($step -eq 'password' -and (!$submitted.Contains('email') -or
            $view.Path -match '(?:^|[/_-])(?:signup|sign-up|register|reset|forgot|recovery|change|new-password)(?:[/_-]|$)')) { continue }
        if ($step -eq 'otp' -and $view.Path -match '(?:[/_-])(?:email|sms|passkey|recovery|backup)(?:[/_-]|$)') { continue }
        $mfaPage = $step -eq 'otp' -and ($view.Path -match '/(?:mfa|totp|authenticator)(?:[/_-]|$)' -or
            (Find-Control $view.Root '^(查看你的身份验证器应用|Check your authenticator app)[\s。.!]*$' @($textType, $heading)))
        $edits = @(Find-Controls $view.Root $edit)
        $fields = @($edits | Where-Object {
            $props = $_.Current
            switch ($step) {
                'email' { Test-EmailEdit $props }
                'password' { $props.IsPassword }
                'otp' {
                    $props.Name -match '^(Authentication code|Authenticator code|身份验证器验证码|验证器验证码)(\s*\*)?$' -or
                    ($mfaPage -and
                        ($props.Name -match '^(Code|[\w -]*(?:verification|one.time|security) code|一次性(密码|验证码|代码)|验证码|验证代码|身份验证代码|身份验证码|安全验证码|[第 ]*\d+\s*位.*|Digit \d+.*)(\s*\*)?$' -or
                            $props.AutomationId -match '^(?:code|otp|totp|verification[-_]?code)(?:[-_].*)?$|[-_]code$'))
                }
            }
        })
        if (!$fields.Count -and $step -eq 'otp' -and $mfaPage) {
            $fields = $edits
        }
        if ($step -eq 'password' -and $fields.Count -gt 1) {
            $fields = @($fields | Where-Object {
                $_.Current.Name -match '^(?:Password|Your password|Enter (?:your )?password|密码|账户密码|账号密码|请输入密码|输入密码)[\s*：:]*$' -or
                    $_.Current.AutomationId -in @('password','password-input','current-password')
            })
        }
        if ($fields.Count -ne 1 -and ($step -ne 'otp' -or $fields.Count -ne 6)) { continue }
        $values = @(foreach ($field in $fields) {
            $pattern = Get-ValuePattern $field
            if ($pattern -and !$pattern.Current.IsReadOnly) { $pattern }
        })
        if ($values.Count -eq $fields.Count) {
            return [pscustomobject]@{ View = $view; Step = $step; Values = $values; Fields = $fields }
        }
    }
    if (!$submitted.Count) {
        $different = Find-Control $view.Root '^(Use another account|Use a different account|使用其他账号|使用其他账户|使用其他帐户)$' @($button, $link)
        if ($different) { return [pscustomobject]@{ View = $view; Step = 'other'; Next = $different } }
    }
}
function Get-CurrentLoginAction($action, [string]$documentKey) {
    $candidate = Get-LoginAction
    if ($candidate -and $candidate.Step -eq $action.Step -and $candidate.View.Window -eq $action.View.Window -and
        (!$documentKey -or $candidate.View.Key -ceq $documentKey)) { $candidate }
}
function Test-PasswordPage($key) {
    $views = @(Get-LoginViews)
    $views.Count -eq 1 -and $views[0].Key -ceq $key -and
        (Find-Controls $views[0].Root $edit | Where-Object { $_.Current.IsPassword })
}
# The page can replace the edit on focus. Only discovery is retryable.
function Submit-LoginPassword($action, [string]$value) {
    if ($action.Step -ne 'password' -or !$value) { return 'password-field' }
    $key = $action.View.Key
    $ready = Wait-For 12 {
        $current = Get-CurrentLoginAction $action $key
        if (!$current) { return }
        $field = $current.Fields[0]
        $id = $field.GetRuntimeId() -join '.'
        if (!$id) { return }
        try { $field.SetFocus() } catch [InvalidOperationException] { return }
        Start-Sleep -Milliseconds 250
        $stable = Get-CurrentLoginAction $action $key
        if ($stable -and ($stable.Fields[0].GetRuntimeId() -join '.') -ceq $id) {
            @{ Id = $id; Pattern = $stable.Values[0] }
        }
    }
    if (!$ready) { return 'password-field' }
    try { $ready.Pattern.SetValue($value) } catch { return 'password-field' }
    $value = $null
    $next = Wait-For 8 {
        $candidate = Get-LoginSubmission $action $key
        if ($candidate.Advanced) { return $candidate }
        if (!$candidate.Submit) { return }
        $current = Get-CurrentLoginAction $action $key
        if ($current -and ($current.Fields[0].GetRuntimeId() -join '.') -ceq $ready.Id) {
            return $candidate
        }
    }
    if ($next.Advanced) { return 'sent' }
    try {
        if ($next.Submit -and (Invoke-Control $next.Submit)) { return 'sent' }
    } catch {}
    return 'password-submit'
}
function Find-LoginSubmit($root, [string]$step) {
    $names = if ($step -eq 'password') { $passwordContinueName } else { $continueName }
    if ($step -eq 'email') {
        $names = "$continueName|^(?:Continue with (?:e-?mail|email address)|使用(?:电子邮件|电子邮箱|邮箱)(?:地址)?继续|继续登录)[\s…：:]*$"
    }
    $candidates = @(Find-Controls $root $button | Where-Object { ([string]$_.Current.Name).Trim() -match $names })
    if ($candidates.Count -gt 1 -and $step -eq 'password') {
        $preferred = @($candidates | Where-Object { ([string]$_.Current.Name).Trim() -match $passwordSignInName })
        if ($preferred.Count) { $candidates = $preferred }
    }
    if ($candidates.Count -gt 1) {
        $focusable = @($candidates | Where-Object { $_.Current.IsKeyboardFocusable })
        if ($focusable.Count) { $candidates = $focusable }
    }
    if ($candidates.Count) {
        $label = ([string]$candidates[0].Current.Name).Trim()
        if (!($candidates | Where-Object { ([string]$_.Current.Name).Trim() -ne $label })) { $candidates[0] }
    }
}
# A page can replace the edit during hydration. Never submit a stale control
# or overwrite a value supplied by the user or the browser.
function Submit-LoginEmail($action) {
    $key = $action.View.Key
    $until = (Get-Date).AddSeconds(12)
    $writes = 0
    $stable = $false
    $failure = 'email-field'
    $pause = 0
    do {
        if ($pause) { Start-Sleep -Milliseconds $pause }
        $pause = [Math]::Min(350, $pause + 80)
        try {
            $current = Get-CurrentLoginAction $action $key
            if (!$current) { $stable = $false; continue }
            $inputValue = [string]$current.Values[0].Current.Value
            if (!$inputValue) {
                $stable = $false
                if ($writes -ge 2) { return 'email-field' }
                $writes++
                $current.Fields[0].SetFocus()
                $current.Values[0].SetValue([string]$target.email)
                continue
            }
            if ($inputValue.Trim() -ine ([string]$target.email).Trim()) { return 'email-conflict' }
            if (!$stable) { $stable = $true; continue }
            $failure = 'email-submit'
            $next = Find-LoginSubmit $current.View.Root 'email'
            if (!$next -or ([string]$current.Values[0].Current.Value).Trim() -ine ([string]$target.email).Trim()) { continue }
        } catch [System.Windows.Automation.ElementNotAvailableException] {
            $stable = $false
            continue
        }
        # Once dispatch starts, don't repeat the click even if the page disappears.
        try {
            if (Invoke-Control $next) { return 'sent' }
        } catch [System.Windows.Automation.ElementNotAvailableException] {}
        return 'email-submit'
    } while ((Get-Date) -lt $until)
    return $failure
}
function Get-LoginSubmission($action, [string]$documentKey) {
    $visible = @(Get-LoginViews)
    if ($visible.Count -ne 1 -or $visible[0].Window -ne $action.View.Window) { return }
    if ($visible[0].Key -ceq $documentKey) {
        $submit = Find-LoginSubmit $visible[0].Root $action.Step
        if ($submit) { return @{ Submit = $submit } }
    } elseif (!(Get-CurrentLoginAction $action)) {
        return @{ Advanced = $true }
    }
}
function Confirm-Target {
    $root = Get-CodexPage
    if (!(Open-ProfileMenu $root)) { return $false }
    $entry = Wait-For 3 {
        $pattern = '(?i)(?<![\w.+-])' + [regex]::Escape($target.email) + '(?![\w.+-])'
        $menus = @(Find-Controls (Get-CodexPage) $menuType)
        if ($menus.Count -eq 1) { Find-Control $menus[0] $pattern @($textType, $menuItem) }
    }
    $null -ne $entry
}
function Get-DesktopLoginResult {
    $root = Get-CodexPage
    if (Find-Control $root $profileName $button) {
        if (Confirm-Target) { return 'ok' }
        return 'identity'
    }
    if (Find-Control $root '^(欢迎使用 Codex Cloud|Welcome to Codex Cloud)[\s。.!]*$' @($textType, $heading)) {
        return 'identity'
    }
}

$controlFilters = @{}
$radio = [System.Windows.Automation.ControlType]::RadioButton
$listItem = [System.Windows.Automation.ControlType]::ListItem
$button = [System.Windows.Automation.ControlType]::Button
$edit = [System.Windows.Automation.ControlType]::Edit
$menuItem = [System.Windows.Automation.ControlType]::MenuItem
$menuType = [System.Windows.Automation.ControlType]::Menu
$document = [System.Windows.Automation.ControlType]::Document
$link = [System.Windows.Automation.ControlType]::Hyperlink
$textType = [System.Windows.Automation.ControlType]::Text
$heading = [System.Windows.Automation.ControlType]::Header
$profileName = '^(Open profile menu|打开个人资料菜单|打开个人档案菜单|打开个人信息菜单)$'
$logoutName = '^(Log out|Sign out|退出登录|退出登入|注销|登出)$'
$continueName = '^(Continue|Log ?in|Sign ?in|Next|Verify|Submit|Confirm|继续|下一步|登录|登入|验证|提交|确认)[\s…：:]*$'
$passwordSignInName = '^(Log ?in|Sign ?in|登录|登入|确认登录|登录账号)[\s…：:]*$'
$passwordContinueName = "$continueName|$passwordSignInName"

try {
    $target = [Console]::ReadLine() | ConvertFrom-Json
    $desktop = $null
    if ($target.operation -or !$target.authorization_url) {
        $runtime = $env:ACCOUNT_DESK_RUNTIME
        Remove-Item Env:ACCOUNT_DESK_RUNTIME
        $desktop = & ([scriptblock]::Create($runtime))
        if ($target.operation) { exit }
    }
    $loginWindow = $null
    if ($target.authorization_url) {
        $handoff = @{ Url = $target.authorization_url }
    } else {
        Initialize-SwitchClipboard
        $existing = [Collections.Generic.HashSet[string]]::new()
        foreach ($view in @(Get-AuthDocuments -IncludeAuthorizationLinks)) { [void]$existing.Add($view.Key) }

        $root = Get-CodexPage
        if (!(Get-SignInButton $root)) {
            Assert-NoVisibleTask
            if (!(Open-ProfileMenu $root)) { Send-Step 'profile'; exit }
            $logout = Wait-For 6 { Find-Control (Get-CodexPage) $logoutName @($menuItem, $button) }
            Confirm-SwitchTarget
            if (!(Invoke-Control $logout)) { Send-Step 'menu'; exit }
            $next = Wait-For 15 {
                $root = Get-CodexPage
                $signIn = Get-SignInButton $root
                if ($signIn) { return @{ SignIn = $signIn } }
                $confirm = Find-Control $root $logoutName $button
                if ($confirm) { return @{ Confirm = $confirm } }
            }
            if (!$next) { Send-Step 'signout'; exit }
            if ($next.Confirm) {
                Confirm-SwitchTarget
                if (!(Invoke-Control $next.Confirm)) { Send-Step 'signout'; exit }
            }
        }
        $start = Wait-For 25 { Get-SignInButton (Get-CodexPage) }
        if (!(Invoke-Control $start)) { Send-Step 'signout'; exit }

        $handoff = Wait-For 18 { Read-CodexSignInLink }
        if (!$handoff) { Send-Step 'link'; exit }
    }
    # Snapshot private documents before opening: Firefox reuses an existing private window.
    $privateExisting = [Collections.Generic.HashSet[string]]::new()
    foreach ($view in @(Get-AuthDocuments -PrivateOnly)) { [void]$privateExisting.Add($view.Key) }
    Send-Step ('authorize ' + $handoff.Url)
    $opened = [Console]::ReadLine() -eq 'true'
    if ($handoff.ClipboardSequence) { Send-Step ('clipboard ' + $handoff.ClipboardSequence) }
    if (!$opened) { Send-Step 'private'; exit }

    $submitted = [Collections.Generic.HashSet[string]]::new()
    $selectedOther = $false
    $workspaceDone = $false
    $lastStep = ''
    $unwritableSince = $null
    $deadline = (Get-Date).AddSeconds($target.browser_wait_seconds)
    $pause = 100
    while ((Get-Date) -lt $deadline) {
        try {
            if ($target.prefer_team -and !$workspaceDone -and $loginWindow -and $submitted.Contains('password')) {
                $workspaceDone = Invoke-WorkspaceChoice
                if ($workspaceDone) {
                    if (!$desktop) { Send-Step 'await-callback'; exit }
                    continue
                }
            }
            $action = if (!$submitted.Contains('otp')) { Get-LoginAction }
            if ($action) {
                if (!$loginWindow) { $loginWindow = $action.View.Window }
                if ($action.Step -eq 'other') {
                    if (!$selectedOther) {
                        $selectedOther = Invoke-Control $action.Next
                        if ($selectedOther) { $pause = 100 }
                    }
                } else {
                    $lastStep = $action.Step
                    if ($action.Step -eq 'email') {
                        $emailResult = Submit-LoginEmail $action
                        if ($emailResult -ne 'sent') { Send-Step $emailResult; exit }
                        [void]$submitted.Add('email')
                        $emailDocument = $action.View.Key
                        $emailSubmittedAt = Get-Date
                        $pause = 100
                        continue
                    }
                    Send-Step $action.Step
                    $value = [Console]::ReadLine() | ConvertFrom-Json
                    if ($action.Step -eq 'password') {
                        try { $result = Submit-LoginPassword $action $value } finally { $value = $null }
                        if ($result -ne 'sent') { Send-Step $result; exit }
                        [void]$submitted.Add('password')
                        $passwordDocument = $action.View.Key
                        $passwordSubmittedAt = Get-Date
                        $pause = 100
                        continue
                    }
                    $current = Wait-For 15 { Get-CurrentLoginAction $action }
                    if (!$current) { Send-Step 'page'; exit }
                    $documentKey = $current.View.Key
                    if ($current.Values.Count -eq 6) {
                        if ($value -notmatch '^\d{6}$') { Send-Step 'challenge'; exit }
                        for ($index = 0; $index -lt 6; $index++) {
                            $current = Get-CurrentLoginAction $action $documentKey
                            if (!$current -or $current.Values.Count -ne 6) {
                                Send-Step 'challenge'; exit
                            }
                            $current.Values[$index].SetValue([string]$value[$index])
                        }
                    } else {
                        $current.Values[0].SetValue([string]$value)
                    }
                    $value = $null
                    $next = Wait-For 8 { Get-LoginSubmission $action $documentKey }
                    if ($next.Submit -and !(Invoke-Control $next.Submit)) { Send-Step 'challenge'; exit }
                    [void]$submitted.Add($action.Step)
                    if (!$desktop -and !$target.prefer_team -and $action.Step -eq 'otp') { Send-Step 'await-callback'; exit }
                    $pause = 100
                }
            } elseif ($lastStep -eq 'email' -and $submitted.Contains('email') -and
                ((Get-Date) - $emailSubmittedAt).TotalSeconds -ge 15) {
                # Don't cut short an intervening verification page, or resubmit.
                $visible = @(Get-LoginViews)
                if ($visible.Count -eq 1 -and
                    (Find-Controls $visible[0].Root $edit | Where-Object { $_.Current.IsPassword })) {
                    if (!$unwritableSince) { $unwritableSince = Get-Date }
                    if (((Get-Date) - $unwritableSince).TotalSeconds -ge 5) { Send-Step 'password-field'; exit }
                } else { $unwritableSince = $null }
                if ($visible.Count -eq 1 -and $visible[0].Key -ceq $emailDocument -and
                    (Find-Controls $visible[0].Root $edit | Where-Object { Test-EmailEdit $_.Current })) {
                    Send-Step 'email-next'; exit
                }
            } elseif ($lastStep -eq 'password' -and $submitted.Contains('password') -and
                ((Get-Date) - $passwordSubmittedAt).TotalSeconds -ge 15 -and
                (Test-PasswordPage $passwordDocument)) {
                Send-Step 'password-next'; exit
            } elseif ($desktop -and $submitted.Contains('password')) {
                $result = Get-DesktopLoginResult
                if ($result) { Send-Step $result; exit }
            }
        } catch [System.Windows.Automation.ElementNotAvailableException] {
            if ($lastStep -eq 'password' -and !$submitted.Contains('password')) { Send-Step 'password-field'; exit }
        }
        Start-Sleep -Milliseconds $pause
        $pause = [Math]::Min(450, $pause * 2)
    }
    if (!$submitted.Count) { Send-Step 'page' }
    elseif ($submitted.Contains('otp') -or ($desktop -and $submitted.Contains('password') -and !@(Get-LoginViews).Count)) {
        Send-Step 'identity'
    }
    elseif ($lastStep -eq 'password') { Send-Step 'password-next' }
    elseif ($submitted.Contains('email')) { Send-Step 'password-field' }
    else { Send-Step 'challenge' }
} catch {
    if ($lastStep -eq 'password') {
        if ($submitted.Contains('password')) { Send-Step 'password-submit' } else { Send-Step 'password-field' }
    } else {
        Send-Step 'unsupported'
    }
}
