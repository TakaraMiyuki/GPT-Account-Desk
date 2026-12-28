# Loaded only for browser logins. Keep the switch script under the Windows
# environment variable limit, including CRLF line endings.
function Get-EmailOtpAction($view) {
    # The caller already scoped this to the new private OpenAI document.
    # Reject a conflicting address or an authenticator prompt.
    foreach ($type in @($textType, $heading)) {
        foreach ($item in @(Find-Controls $view.Root $type)) {
            $name = [string]$item.Current.Name
            if ($name -match '^(Check your authenticator app|查看你的身份验证器应用|查看你的身份驗證器應用)') { return }
            foreach ($address in [regex]::Matches($name, '[\w.+-]+@[\w.-]+\.\w+')) {
                if ($address.Value -ne $target.email) { return }
            }
        }
    }
    $fields = @(Find-Controls $view.Root $edit)
    if ($fields.Count -notin @(1, 6)) { return }
    $values = @(foreach ($field in $fields) {
        $props = $field.Current
        if ($props.IsPassword -or (Test-EmailEdit $props) -or $props.Name -match 'authenticator|验证器|驗證器') { return }
        if ($props.Name -notmatch '^(Code|(?:Email |Verification |Security |One.time )+code|(?:邮箱|邮件|电子邮件|一次性|安全)?(?:验证码|验证代码|代码)|[第 ]*\d+\s*位.*|Digit \d+.*)(\s*\*)?$' -and
            $props.AutomationId -notmatch '^(?:code|otp|verification[-_]?code)(?:[-_].*)?$|[-_]code$') { return }
        $pattern = Get-ValuePattern $field
        if (!$pattern -or $pattern.Current.IsReadOnly) { return }
        $pattern
    })
    [pscustomobject]@{ View = $view; Step = 'email-otp'; Values = $values; Fields = $fields }
}

function Submit-LoginCode($action, [string]$value) {
    $mail = $action.Step -eq 'email-otp'
    $key = $action.View.Key
    if ($mail) {
        # Mail may take time. Never follow a navigation or overwrite manual input.
        $current = Get-CurrentLoginAction $action $key
        if (!$current -or $value -cnotmatch '^[0-9]{6}$' -or
            ($current.Values | Where-Object { $_.Current.Value })) { return 'email-manual' }
    } else {
        $current = Wait-For 15 { Get-CurrentLoginAction $action }
        if (!$current) { return 'page' }
        $key = $current.View.Key
    }
    if ($current.Values.Count -eq 6) {
        if ($value -notmatch '^\d{6}$') { return 'challenge' }
        for ($index = 0; $index -lt 6; $index++) {
            $current = Get-CurrentLoginAction $action $key
            if (!$current -or $current.Values.Count -ne 6) { return 'challenge' }
            if ($mail -and $current.Values[$index].Current.Value) { return 'email-manual' }
            $current.Values[$index].SetValue([string]$value[$index])
        }
    } else {
        $current.Values[0].SetValue($value)
    }
    $next = Wait-For 8 { Get-LoginSubmission $action $key }
    if ($next.Submit) {
        if ($mail) {
            $current = Get-CurrentLoginAction $action $key
            if (!$current -or ($current.Values | ForEach-Object { $_.Current.Value }) -join '' -cne $value) {
                return 'email-manual'
            }
        }
        if (!(Invoke-Control $next.Submit)) { return 'challenge' }
    }
    return 'sent'
}
