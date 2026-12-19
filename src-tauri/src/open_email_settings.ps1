$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class MailSettingsWindow {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetPhysicalCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern bool GetPhysicalCursorPos(out long point);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
}
"@

function Test-AccountPage([string]$address) {
    $uri = $null
    [Uri]::TryCreate($address, [UriKind]::Absolute, [ref]$uri) -and
        $uri.Scheme -eq 'https' -and $uri.IsDefaultPort -and !$uri.UserInfo -and
        $uri.IdnHost -eq 'chatgpt.com' -and (
            ($uri.AbsolutePath -eq '/' -and $uri.Fragment -eq '#settings/Account') -or
            ($uri.AbsolutePath -eq '/settings/account' -and !$uri.Fragment))
}

function Test-SettingsLogin([string]$address) {
    $uri = $null
    [Uri]::TryCreate($address, [UriKind]::Absolute, [ref]$uri) -and
        $uri.Scheme -eq 'https' -and $uri.IsDefaultPort -and !$uri.UserInfo -and
        $uri.IdnHost -eq 'chatgpt.com' -and $uri.AbsolutePath -eq '/auth/login' -and
        !$uri.Fragment -and [Uri]::UnescapeDataString($uri.Query) -match '^\?next=/settings/account(?:\?mweb_fallback=1)?$'
}

function Get-VisibleControls($root, $kind) {
    $condition = [Windows.Automation.PropertyCondition]::new(
        [Windows.Automation.AutomationElement]::ControlTypeProperty, $kind)
    $root.FindAll([Windows.Automation.TreeScope]::Descendants, $condition) |
        Where-Object { !$_.Current.IsOffscreen -and $_.Current.IsEnabled }
}

function Get-DocumentUrl($doc) {
    $pattern = $null
    if (!$doc.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$pattern)) { return '' }
    return $pattern.Current.Value
}

function Get-EmptyEmailField($doc) {
    $fields = @(Get-VisibleControls $doc ([Windows.Automation.ControlType]::Edit))
    if ($fields.Count -ne 1) { return }
    $field = $fields[0]
    $label = '^(?:e-?mail(?: address)?|电子邮件(?:地址)?|电子邮箱(?:地址)?|邮箱(?:地址)?|電郵地址|電子郵件(?:地址)?)$'
    if ($field.Current.IsPassword -or ($field.Current.Name.Trim() -notmatch $label -and
        $field.Current.AutomationId -notmatch '^(?:email|email-address)$')) { return }
    $pattern = $null
    if ($field.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$pattern) -and
        !$pattern.Current.IsReadOnly -and $pattern.Current.Value -ceq '') { return $pattern }
}

function Get-EmailAction([string[]]$names, [string]$expected, [bool]$addressVisible) {
    $label = '(?:email(?: address)?|电子邮件(?:地址)?|电子邮箱|邮箱(?:地址)?|電郵地址|電子郵件(?:地址)?)'
    $change = '(?:change (?:your )?email(?: address)?|edit email(?: address)?|(?:修改|更改|更换|编辑|變更)' + $label + ')'
    $specific = '^(?:(?:' + $change + '|' + $label + ')\s*[:：]?\s*)?' + [regex]::Escape($expected) + '$'
    $found = @()
    for ($i = 0; $i -lt $names.Length; ++$i) {
        $name = $names[$i].Trim()
        if ($name -match $specific -or ($addressVisible -and ($name -match ('^' + $change + '$') -or $name -match ('^' + $label + '$')))) {
            $found += $i
        }
    }
    if ($found.Count -eq 1) { return $found[0] }
    return -1
}

function Get-SettingsPasswordField($doc) {
    $edits = @(Get-VisibleControls $doc ([Windows.Automation.ControlType]::Edit) |
        Where-Object { $_.Current.IsPassword })
    $fields = @(Select-LoginPasswordField $edits)
    if ($fields.Count -ne 1) { return }
    $pattern = Get-ValuePattern $fields[0]
    if ($pattern -and !$pattern.Current.IsReadOnly) { return $pattern }
}

function Find-Controls($root, $type) {
    Get-VisibleControls $root $type
}

function Get-SettingsOtpFields($root, $target, $address) {
    $docs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
    if ($docs.Count -ne 1 -or (Get-DocumentUrl $docs[0]) -cne $address) { return }
    $doc = $docs[0]
    $prompt = '^(查看你的身份验证器应用|Check your authenticator app|输入身份验证器代码|Enter (?:your )?authenticator code)[\s。.!]*$'
    $labels = @((@(Get-VisibleControls $doc ([Windows.Automation.ControlType]::Text)) +
        @(Get-VisibleControls $doc ([Windows.Automation.ControlType]::Header))) |
        Where-Object { $_.Current.Name.Trim() -match $prompt })
    $fields = @(Get-VisibleControls $doc ([Windows.Automation.ControlType]::Edit))
    if ($fields.Count -notin @(1,6)) { return }
    if (!$labels.Count -and ([uri]$address).AbsolutePath -notmatch '/(?:totp|authenticator)(?:[/_-]|$)' -and
        $fields[0].Current.Name -notmatch '^(Authenticator code|身份验证器代码|身份验证器验证码|验证器验证码)[\s*]*$') { return }
    $patterns = @(foreach ($field in $fields) {
        if ($field.Current.IsPassword) { return }
        $p = Get-ValuePattern $field
        if (!$p -or $p.Current.IsReadOnly) { return }
        $p
    })
    if ((Get-DocumentUrl $doc) -ceq $address -and [MailSettingsWindow]::GetForegroundWindow() -eq $target) { $patterns }
}

function Submit-SettingsOtp($root, $target, $address, $code) {
    $until = [DateTime]::UtcNow.AddSeconds(8)
    while ([DateTime]::UtcNow -lt $until) {
        Start-Sleep -Milliseconds 200
        if ([MailSettingsWindow]::GetForegroundWindow() -ne $target) { return 8 }
        $docs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
        if ($docs.Count -ne 1) { continue }
        $doc = $docs[0]
        $url = Get-DocumentUrl $doc
        if (Test-AccountPage $url) { return 17 }
        if ($url -cne $address) { continue }
        $buttons = @(Get-VisibleControls $doc ([Windows.Automation.ControlType]::Button) |
            Where-Object { $_.Current.Name.Trim() -match '^(继续|繼續|Continue)$' })
        if ($buttons.Count -ne 1) { continue }
        $fields = @(Get-SettingsOtpFields $root $target $address)
        if (!$fields.Count -or ($fields.Current.Value -join '') -cne $code) { continue }
        $submit = $buttons[0]
        if ($submit.Current.IsOffscreen -or !$submit.Current.IsEnabled -or
            $submit.Current.Name.Trim() -notmatch '^(继续|繼續|Continue)$' -or
            (Get-DocumentUrl $doc) -cne $address -or [MailSettingsWindow]::GetForegroundWindow() -ne $target) { return 12 }
        if (Invoke-Control $submit) { return 17 }
        return 12
    }
    return 12
}

function Fill-SettingsOtp($root, $target, $passwordUrl) {
    $until = [DateTime]::UtcNow.AddSeconds(30)
    $reason = 13
    while ([DateTime]::UtcNow -lt $until) {
        Start-Sleep -Milliseconds 250
        if ([MailSettingsWindow]::GetForegroundWindow() -ne $target) { $reason = 8; continue }
        $reason = 13
        try {
            $docs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
            if ($docs.Count -ne 1) { continue }
            $address = Get-DocumentUrl $docs[0]
            if (!$address -or $address -ceq $passwordUrl -or $address -eq 'about:blank') { continue }
            $uri = [uri]$address
            # Edge exposes intermediate documents during the password redirect.
            if ($uri.IsAbsoluteUri -and $uri.Scheme -eq 'edge' -and $uri.Host -eq 'newtab') { continue }
            if ($uri.IsAbsoluteUri -and $uri.Scheme -eq 'https' -and $uri.IdnHost -eq 'auth.openai.com' -and
                $uri.AbsolutePath -in @('/', '/authorize','/authorize/continue','/log-in','/log-in/password')) { continue }
            if (!$uri.IsAbsoluteUri -or $uri.Scheme -ne 'https' -or !$uri.IsDefaultPort -or $uri.UserInfo -or
                $uri.Fragment -or $uri.IdnHost -ne 'auth.openai.com' -or
                $uri.AbsolutePath -notmatch '^/(?:mfa|totp|authenticator|verify)(?:[/_-]|$)' -or
                $uri.AbsolutePath -match '[/_-](?:email|sms|passkey|recovery|backup|setup|enroll)(?:[/_-]|$)') { return 7 }
            $reason = 14
            $fields = @(Get-SettingsOtpFields $root $target $address)
            if (!$fields.Count) { continue }
            foreach ($field in $fields) { if ($field.Current.Value -cne '') { return 15 } }
        } catch { continue }
        try {
            [Console]::WriteLine('otp')
            $code = [Console]::ReadLine() | ConvertFrom-Json
            if (Set-LoginOtp $code $fields.Count { Get-SettingsOtpFields $root $target $address }) {
                try { return (Submit-SettingsOtp $root $target $address $code) }
                catch { return 12 }
            }
        } catch { return 16 }
        return 16
    }
    return $reason
}

function Submit-SettingsPassword($root, $target, $url) {
    $button = [Windows.Automation.ControlType]::Button
    $until = [DateTime]::UtcNow.AddSeconds(8)
    while ([DateTime]::UtcNow -lt $until) {
        Start-Sleep -Milliseconds 200
        if ([MailSettingsWindow]::GetForegroundWindow() -ne $target) { return 6 }
        $docs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
        if ($docs.Count -ne 1 -or (Get-DocumentUrl $docs[0]) -cne $url) { return 6 }
        $submit = Find-LoginSubmit $docs[0] 'password'
        if (!$submit) { continue }
        if (!(Get-SettingsPasswordField $docs[0]) -or $submit.Current.IsOffscreen -or
            !$submit.Current.IsEnabled -or (Get-DocumentUrl $docs[0]) -cne $url -or
            [MailSettingsWindow]::GetForegroundWindow() -ne $target) { return 6 }
        if (Invoke-Control $submit) { return (Fill-SettingsOtp $root $target $url) }
        return 6
    }
    return 6
}

function Invoke-PasswordStep($root, $target, $loginUrl) {
    # Edge may expose the verification document long before its controls are ready.
    $until = [DateTime]::UtcNow.AddSeconds(30)
    $label = '^(?:(?:使用|输入|輸入)密[码碼](?:继续|繼續)|Continuewitha?password)[…:：]*$'
    $fallback = 4
    $transition = $null
    while ([DateTime]::UtcNow -lt $until) {
        Start-Sleep -Milliseconds 300
        $foreground = [MailSettingsWindow]::GetForegroundWindow()
        if ($foreground -ne $target) { continue }
        try {
            $docs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
            if ($docs.Count -ne 1) { continue }
            $doc = $docs[0]
            $url = Get-DocumentUrl $doc
            if (!$url -or $url -eq 'about:blank' -or $url -ceq $loginUrl) { continue }
            $uri = $null
            # During navigation Edge can expose a temporary document. Never act on it.
            if (![Uri]::TryCreate($url, [UriKind]::Absolute, [ref]$uri) -or
                $uri.Scheme -ne 'https' -or !$uri.IsDefaultPort -or $uri.UserInfo -or $uri.Fragment -or
                $uri.IdnHost -ne 'auth.openai.com') {
                if (!$transition) { $transition = [DateTime]::UtcNow.AddSeconds(4) }
                if ([DateTime]::UtcNow -ge $transition) { return 9 }
                continue
            }
            $transition = $null
            if ($uri.AbsolutePath -in @('/authorize', '/authorize/continue', '/')) { continue }
            if ($uri.AbsolutePath -ceq '/log-in/password') {
                $pattern = Get-SettingsPasswordField $doc
                if (!$pattern) { continue }
                [Console]::WriteLine('password')
                try {
                    $value = [Console]::ReadLine() | ConvertFrom-Json
                    if (!$value) { return $fallback }
                    $docs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
                    if ($docs.Count -ne 1) { return $fallback }
                    $pattern = Get-SettingsPasswordField $docs[0]
                    if (!$pattern -or (Get-DocumentUrl $docs[0]) -cne $url -or
                        [MailSettingsWindow]::GetForegroundWindow() -ne $target) { return $fallback }
                    Set-LoginValue $pattern $value
                    $value = $null
                    $fallback = 6
                    return (Submit-SettingsPassword $root $target $url)
                } catch { return $fallback }
            }
            if ($uri.AbsolutePath -cnotin @('/email-verification', '/email-verification/', '/log-in', '/log-in/')) { return $fallback }
            if ($fallback -eq 5) { continue }
            $fallback = 10
            $options = @(foreach ($kind in @([Windows.Automation.ControlType]::Button, [Windows.Automation.ControlType]::Hyperlink)) {
                Get-VisibleControls $doc $kind | Where-Object { ($_.Current.Name -replace '[\s\u200b]', '') -match $label }
            })
            if (!$options.Count) { continue }
            if ($options.Count -ne 1) { return 11 }
            $option = $options[0]
            if ($option.Current.IsOffscreen -or !$option.Current.IsEnabled -or
                ($option.Current.Name -replace '[\s\u200b]', '') -notmatch $label -or (Get-DocumentUrl $doc) -cne $url -or
                [MailSettingsWindow]::GetForegroundWindow() -ne $target) { continue }
        } catch { continue }
        try {
            if (!(Invoke-Control $option)) { return 11 }
            $fallback = 5
            $until = [DateTime]::UtcNow.AddSeconds(20)
        } catch { return 11 }
    }
    if ([MailSettingsWindow]::GetForegroundWindow() -ne $target) { return 8 }
    return $fallback
}

function Invoke-EmailPencil($doc, $target, $button, $name) {
    # Chromium exposes some edit buttons without InvokePattern. Use UIA physical pixels.
    $rect = $button.Current.BoundingRectangle
    if ($rect.IsEmpty -or [MailSettingsWindow]::GetForegroundWindow() -ne $target) { return $false }
    $x = [int]($rect.X + $rect.Width / 2)
    $y = [int]($rect.Y + $rect.Height / 2)
    if (![MailSettingsWindow]::SetPhysicalCursorPos($x,$y)) { return $false }
    Start-Sleep -Milliseconds 150
    $pos = [long]0
    if (![MailSettingsWindow]::GetPhysicalCursorPos([ref]$pos)) { return $false }
    $point = [Windows.Point]::new($x,$y)
    $hit = [Windows.Automation.AutomationElement]::FromPoint($point)
    if (($pos -band 0xffffffffL) -ne ($x -band 0xffffffffL) -or ($pos -shr 32) -ne $y -or
        !$hit -or $hit.Current.ControlType -ne [Windows.Automation.ControlType]::Button -or
        $hit.Current.Name -cne $name -or !$hit.Current.IsEnabled -or $hit.Current.IsOffscreen -or
        $button.Current.Name -cne $name -or !$button.Current.BoundingRectangle.Contains($point) -or
        !(Test-AccountPage (Get-DocumentUrl $doc)) -or [MailSettingsWindow]::GetForegroundWindow() -ne $target) { return $false }
    $last = [long]0
    if (![MailSettingsWindow]::GetPhysicalCursorPos([ref]$last) -or $last -ne $pos) { return $false }
    [MailSettingsWindow]::mouse_event(6,0,0,0,[UIntPtr]::Zero)
    return $true
}

function Wait-EmailEditor($root, $target, $targetEmail, [bool]$autoCode = $false) {
    $deadline = [DateTime]::UtcNow.AddSeconds(12)
    while ([DateTime]::UtcNow -lt $deadline) {
        Start-Sleep -Milliseconds 300
        if ([MailSettingsWindow]::GetForegroundWindow() -ne $target) { continue }
        try {
            $docs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
            if ($docs.Count -ne 1 -or !(Test-AccountPage (Get-DocumentUrl $docs[0]))) { continue }
            $titles = @(Get-VisibleControls $docs[0] ([Windows.Automation.ControlType]::Text) |
                Where-Object { $_.Current.Name.Trim() -match '^(编辑电子邮箱|更改电子邮箱|(?:Edit|Change) (?:your )?email(?: address)?)$' })
            if (!$titles.Count) { continue }
            $edits = @(Get-VisibleControls $docs[0] ([Windows.Automation.ControlType]::Edit) |
                Where-Object { !$_.Current.IsPassword -and $_.Current.Name.Trim() -match '^(新?电子邮箱地址|新?邮箱地址|(?:New )?email(?: address)?)$' })
            if ($edits.Count -ne 1) { continue }
            if (!$targetEmail) { return $true }
            $field = Get-ValuePattern $edits[0]
            if (!$field -or $field.Current.IsReadOnly) { continue }
            if ($field.Current.Value -cne '') { exit 21 }
            if (!(Test-AccountPage (Get-DocumentUrl $docs[0])) -or $edits[0].Current.IsOffscreen -or
                !$edits[0].Current.IsEnabled -or [MailSettingsWindow]::GetForegroundWindow() -ne $target) { continue }
            # Fill once, verify the field, then click send verification email once.
            $filled = $false
            try {
                if ($field.Current.Value -cne '') { exit 21 }
                $field.SetValue($targetEmail)
                for ($read = 0; $read -lt 20; ++$read) {
                    Start-Sleep -Milliseconds 75
                    $actual = $field.Current.Value
                    if ($actual -ceq $targetEmail) { $filled = $true; break }
                    if ($actual -cne '') { break }
                }
            } catch { exit 22 }
            if (!$filled) { exit 22 }
            $sendLabel = '^(?:发送验证电子邮件|发送验证邮件|發送驗證電子郵件|發送驗證郵件|Send verification email)$'
            $sendUntil = [DateTime]::UtcNow.AddSeconds(3)
            while ([DateTime]::UtcNow -lt $sendUntil) {
                Start-Sleep -Milliseconds 200
                if ([MailSettingsWindow]::GetForegroundWindow() -ne $target) { continue }
                try {
                    $freshDocs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
                    if ($freshDocs.Count -ne 1 -or !(Test-AccountPage (Get-DocumentUrl $freshDocs[0]))) { continue }
                    $dialog = $freshDocs[0]
                    $titles = @(Get-VisibleControls $dialog ([Windows.Automation.ControlType]::Text) |
                        Where-Object { $_.Current.Name.Trim() -match '^(编辑电子邮箱|更改电子邮箱|(?:Edit|Change) (?:your )?email(?: address)?)$' })
                    if (!$titles.Count) { continue }
                    $fields = @(Get-VisibleControls $dialog ([Windows.Automation.ControlType]::Edit) |
                        Where-Object { !$_.Current.IsPassword -and $_.Current.Name.Trim() -match '^(新?电子邮箱地址|新?邮箱地址|(?:New )?email(?: address)?)$' })
                    if ($fields.Count -ne 1) { continue }
                    $current = Get-ValuePattern $fields[0]
                    if (!$current -or $current.Current.IsReadOnly -or $current.Current.Value -cne $targetEmail -or
                        $fields[0].Current.IsOffscreen -or !$fields[0].Current.IsEnabled) { continue }
                    $sends = @(Get-VisibleControls $dialog ([Windows.Automation.ControlType]::Button) |
                        Where-Object { $_.Current.Name.Trim() -match $sendLabel })
                    if (!$sends.Count) { continue }
                    if ($sends.Count -ne 1) { exit 20 }
                    $send = $sends[0]
                    $sendAction = $null
                    if (!$send.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$sendAction) -or
                        $send.Current.IsOffscreen -or !$send.Current.IsEnabled -or
                        $send.Current.Name.Trim() -notmatch $sendLabel -or
                        $current.Current.Value -cne $targetEmail -or
                        [MailSettingsWindow]::GetForegroundWindow() -ne $target) { continue }
                    try { [void]$sendAction.Invoke() } catch { exit 24 }
                    if (!$autoCode) { exit 23 }
                    exit (Complete-EmailVerification $root $target $targetEmail)
                } catch { continue }
            }
            exit 20
        } catch { continue }
    }
    return $false
}

function Get-EmailVerificationField($doc) {
    $fields = @(Get-VisibleControls $doc ([Windows.Automation.ControlType]::Edit) |
        Where-Object {
            !$_.Current.IsPassword -and $_.Current.Name.Trim() -match '^(?:验证码|驗證碼|验证代码|Verification code|Code|6-digit code|6 位验证码)$'
        })
    if ($fields.Count -ne 1) { return }
    $field = Get-ValuePattern $fields[0]
    if ($field -and !$field.Current.IsReadOnly) { return $field }
}

function Complete-EmailVerification($root, $target, $targetEmail) {
    $titleLabel = '^(?:验证电子邮箱|驗證電子郵件|Verify (?:your )?email(?: address)?|Verify email address)$'
    $verifyLabel = '^(?:验证|驗證|Verify|Verify email|Confirm|确认|確認)$'
    $until = [DateTime]::UtcNow.AddSeconds(15)
    $ready = $false
    while ([DateTime]::UtcNow -lt $until) {
        Start-Sleep -Milliseconds 300
        if ([MailSettingsWindow]::GetForegroundWindow() -ne $target) { continue }
        try {
            $docs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
            if ($docs.Count -ne 1 -or !(Test-AccountPage (Get-DocumentUrl $docs[0]))) { continue }
            $doc = $docs[0]
            $titles = @(Get-VisibleControls $doc ([Windows.Automation.ControlType]::Text) |
                Where-Object { $_.Current.Name.Trim() -match $titleLabel })
            if (!$titles.Count) { continue }
            $field = Get-EmailVerificationField $doc
            if (!$field) { continue }
            if ($field.Current.Value -cne '') { return 29 }
            $ready = $true
            break
        } catch { continue }
    }
    if (!$ready) {
        if ([MailSettingsWindow]::GetForegroundWindow() -ne $target) { return 8 }
        return 26
    }
    # Ask the host to wait for and return a fresh inbox verification code.
    [Console]::WriteLine('mail_code')
    try {
        $raw = [Console]::ReadLine()
        if (!$raw) { return 28 }
        $code = [string]($raw | ConvertFrom-Json)
    } catch { return 28 }
    if ($code -notmatch '^\d{6}$') { return 28 }
    if ([MailSettingsWindow]::GetForegroundWindow() -ne $target) { return 8 }
    $filled = $false
    try {
        $docs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
        if ($docs.Count -ne 1 -or !(Test-AccountPage (Get-DocumentUrl $docs[0]))) { return 27 }
        $doc = $docs[0]
        $titles = @(Get-VisibleControls $doc ([Windows.Automation.ControlType]::Text) |
            Where-Object { $_.Current.Name.Trim() -match $titleLabel })
        if (!$titles.Count) { return 27 }
        $field = Get-EmailVerificationField $doc
        if (!$field) { return 27 }
        if ($field.Current.Value -cne '') { return 29 }
        [void]$field.SetValue($code)
        for ($read = 0; $read -lt 20; ++$read) {
            Start-Sleep -Milliseconds 75
            $actual = $field.Current.Value
            if ($actual -ceq $code) { $filled = $true; break }
            if ($actual -cne '') { break }
        }
    } catch { return 27 }
    if (!$filled) { return 27 }
    $verifyUntil = [DateTime]::UtcNow.AddSeconds(5)
    while ([DateTime]::UtcNow -lt $verifyUntil) {
        Start-Sleep -Milliseconds 200
        if ([MailSettingsWindow]::GetForegroundWindow() -ne $target) { return 8 }
        try {
            $freshDocs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
            if ($freshDocs.Count -ne 1 -or !(Test-AccountPage (Get-DocumentUrl $freshDocs[0]))) { continue }
            $dialog = $freshDocs[0]
            $titles = @(Get-VisibleControls $dialog ([Windows.Automation.ControlType]::Text) |
                Where-Object { $_.Current.Name.Trim() -match $titleLabel })
            if (!$titles.Count) { continue }
            $current = Get-EmailVerificationField $dialog
            if (!$current -or $current.Current.IsReadOnly -or $current.Current.Value -cne $code) { continue }
            $buttons = @(Get-VisibleControls $dialog ([Windows.Automation.ControlType]::Button) |
                Where-Object { $_.Current.Name.Trim() -match $verifyLabel })
            if (!$buttons.Count) { continue }
            if ($buttons.Count -ne 1) { return 27 }
            $button = $buttons[0]
            $action = $null
            if (!$button.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$action) -or
                $button.Current.IsOffscreen -or !$button.Current.IsEnabled -or
                $button.Current.Name.Trim() -notmatch $verifyLabel -or
                $current.Current.Value -cne $code -or
                [MailSettingsWindow]::GetForegroundWindow() -ne $target) { continue }
            try { [void]$action.Invoke() } catch { return 27 }
            return 25
        } catch { continue }
    }
    return 27
}

function Open-EmailSettings($expected, $browser, $targetEmail, [bool]$autoCode = $false) {
    $until = [DateTime]::UtcNow.AddSeconds(60)
    $target = [IntPtr]::Zero
    $afterOtp = $false
    :settingsLoop while ([DateTime]::UtcNow -lt $until) {
        Start-Sleep -Milliseconds 350
        $handle = [MailSettingsWindow]::GetForegroundWindow()
        if ($handle -eq [IntPtr]::Zero) { continue }
        if ($target -ne [IntPtr]::Zero -and $target -ne $handle) { continue }
        try {
            $root = [Windows.Automation.AutomationElement]::FromHandle($handle)
            $process = Get-Process -Id $root.Current.ProcessId
            if ($process.Path -ne $browser) { continue }
            $docs = @(Get-VisibleControls $root ([Windows.Automation.ControlType]::Document))
            if ($docs.Count -ne 1) { continue }
            $doc = $docs[0]
            $url = Get-DocumentUrl $doc
            if (!$afterOtp -and (Test-SettingsLogin $url)) {
                $target = $handle
                $field = Get-EmptyEmailField $doc
                if (!$field) { continue }
                if ((Get-DocumentUrl $doc) -cne $url -or [MailSettingsWindow]::GetForegroundWindow() -ne $target -or
                    $field.Current.Value -cne '') { return $false }
                try {
                    $field.SetValue($expected)
                    # Edge can return the old empty UIA value briefly after SetValue.
                    for ($read = 0; $read -lt 20; ++$read) {
                        $value = $field.Current.Value
                        if ($value -ceq $expected) { break }
                        if ($value -cne '') { return $false }
                        Start-Sleep -Milliseconds 75
                    }
                    if ($value -cne $expected) { return $false }
                    $label = '^(?:继续|繼續|Continue|登录|登入|Log in|Sign in)$'
                    for ($i = 0; $i -lt 10; ++$i) {
                        Start-Sleep -Milliseconds 150
                        $buttons = @(Get-VisibleControls $doc ([Windows.Automation.ControlType]::Button) |
                            Where-Object { $_.Current.Name.Trim() -match $label })
                        if ($buttons.Count -eq 0) { continue }
                        if ($buttons.Count -ne 1) { exit 3 }
                        $button = $buttons[0]
                        $action = $null
                        if (!$button.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$action)) { exit 3 }
                        if ($button.Current.IsOffscreen -or !$button.Current.IsEnabled -or
                            $button.Current.Name.Trim() -notmatch $label -or $field.Current.Value -cne $expected -or
                            (Get-DocumentUrl $doc) -cne $url -or [MailSettingsWindow]::GetForegroundWindow() -ne $target) { return $false }
                        $action.Invoke()
                        $step = Invoke-PasswordStep $root $target $url
                        if ($step -ne 17) { exit $step }
                        # Stay in this window and only look for the account email from here on.
                        $afterOtp = $true
                        $until = [DateTime]::UtcNow.AddSeconds(60)
                        continue settingsLoop
                    }
                    exit 3
                } catch { return $false }
                return $false
            }
            if (!(Test-AccountPage $url)) { continue }
            $target = $handle
            $buttons = @(Get-VisibleControls $doc ([Windows.Automation.ControlType]::Button))
            $names = @($buttons | ForEach-Object { $_.Current.Name })
            $match = Get-EmailAction $names $expected $false
            if ($match -lt 0) {
                $literal = [Windows.Automation.PropertyCondition]::new(
                    [Windows.Automation.AutomationElement]::NameProperty, $expected,
                    [Windows.Automation.PropertyConditionFlags]::IgnoreCase)
                $text = $doc.FindFirst([Windows.Automation.TreeScope]::Descendants, $literal)
                if (!$text -or $text.Current.IsOffscreen -or $text.Current.ControlType -ne [Windows.Automation.ControlType]::Text) { continue }
                $match = Get-EmailAction $names $expected $true
            }
            if ($match -lt 0) { continue }
            $button = $buttons[$match]
            Start-Sleep -Milliseconds 700
            $action = $null
            $canInvoke = $button.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$action)
            if (!(Test-AccountPage (Get-DocumentUrl $doc)) -or [MailSettingsWindow]::GetForegroundWindow() -ne $target -or
                $button.Current.Name -cne $names[$match] -or $button.Current.IsOffscreen -or !$button.Current.IsEnabled) { return $false }
        } catch { continue }
        # Never retry after dispatch, even if the dialog loads slowly.
        try {
            if ($canInvoke) { $action.Invoke() }
            elseif (!(Invoke-EmailPencil $doc $target $button $names[$match])) { exit 19 }
        } catch { exit 19 }
        if (Wait-EmailEditor $root $target $targetEmail $autoCode) { return $true }
        exit 18
    }
    if ($afterOtp) { exit 17 }
    return $false
}

$request = [Console]::ReadLine() | ConvertFrom-Json
if (!$request.email -or !$request.browser) { exit 2 }
if (Open-EmailSettings $request.email $request.browser $request.targetEmail ([bool]$request.autoCode)) { exit 0 }
exit 1
