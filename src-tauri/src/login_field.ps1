function Get-ValuePattern($control) {
    $pattern = $null
    if ($control -and $control.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) {
        $pattern
    }
}
function Select-LoginPasswordField($fields) {
    if ($fields.Count -gt 1) {
        $fields = @($fields | Where-Object {
            $_.Current.Name -match '^(?:Password|Your password|Enter (?:your )?password|密码|账户密码|账号密码|请输入密码|输入密码)[\s*：:]*$' -or
                $_.Current.AutomationId -in @('password','password-input','current-password')
        })
    }
    return $fields
}

function Set-LoginValue($pattern, [string]$value) {
    $pattern.SetValue($value)
}

function Set-LoginOtp([string]$code, [int]$count, [scriptblock]$resolveFields) {
    if ($code -cnotmatch '\A[0-9]{6}\z' -or $count -notin @(1,6)) { return $false }
    for ($digit = 0; $digit -lt $count; ++$digit) {
        $inputs = @(& $resolveFields)
        if ($inputs.Count -ne $count -or !$inputs[$digit] -or $inputs[$digit].Current.IsReadOnly -or
            $inputs[$digit].Current.Value -cne '') { return $false }
        $part = if ($count -eq 1) { $code } else { [string]$code[$digit] }
        Set-LoginValue $inputs[$digit] $part
    }
    return $true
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

$continueName = '^(Continue|Log ?in|Sign ?in|Next|Verify|Submit|Confirm|继续|下一步|登录|登入|验证|提交|确认)[\s…：:]*$'
$passwordSignInName = '^(Log ?in|Sign ?in|登录|登入|确认登录|登录账号)[\s…：:]*$'
$passwordContinueName = "$continueName|$passwordSignInName"

function Find-LoginSubmit($root, [string]$step) {
    $names = if ($step -eq 'password') { $passwordContinueName } else { $continueName }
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
