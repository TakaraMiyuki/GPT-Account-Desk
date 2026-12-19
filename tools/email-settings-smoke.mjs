import {fileURLToPath} from 'node:url';
import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,unlinkSync,mkdirSync} from 'node:fs';
import {spawnSync} from 'node:child_process';

const script = (readFileSync(new URL('../src-tauri/src/login_field.ps1',import.meta.url),'utf8') + '\n' +
  readFileSync(new URL('../src-tauri/src/open_email_settings.ps1',import.meta.url),'utf8')).replaceAll('\r\n','\n');
function run(source,input='{}\n') {
  const dir = new URL('../.qa/',import.meta.url);
  mkdirSync(dir,{recursive:true});
  const path = new URL('mail-fixture-'+process.pid+'.ps1',dir);
  writeFileSync(path,'﻿'+source);
  try {
    return spawnSync('powershell.exe',['-NoLogo','-NoProfile','-NonInteractive',
      '-ExecutionPolicy','Bypass','-File',fileURLToPath(path)],
      {input,encoding:'utf8',timeout:25000,windowsHide:true});
  } finally { unlinkSync(path); }
}
// Invalid requests must exit without looking at any browser.
const invalid = run(script);
assert.equal(invalid.status,2,invalid.stderr);
const preamble=script.split('$request = [Console]::ReadLine()')[0];
const tests = run(preamble + String.raw`
if (!(Test-AccountPage 'https://chatgpt.com/#settings/Account')) {throw 'url'}
if (!(Test-AccountPage 'https://chatgpt.com/settings/account?mweb_fallback=1')) {throw 'account path'}
if (Test-AccountPage 'https://chatgpt.com/auth/login?next=%2Fsettings%2Faccount') {throw 'login redirect'}
if (!(Test-SettingsLogin 'https://chatgpt.com/auth/login?next=%2Fsettings%2Faccount%3Fmweb_fallback%3D1')) {throw 'redirect'}
foreach ($url in @('https://chatgpt.com/auth/login','https://chatgpt.com/auth/login?next=https://example.org','https://chatgpt.com.example.org/auth/login?next=/settings/account','http://chatgpt.com/auth/login?next=/settings/account','https://chatgpt.com/auth/login?next=/settings/account&extra=1')) {
  if (Test-SettingsLogin $url) {throw 'unexpected redirect'}
}
function Get-VisibleControls($root,$kind) { return $root }
$control = [pscustomobject]@{Current=[pscustomobject]@{Name='电子邮件地址';AutomationId='';IsPassword=$false}}
$valuePattern = [pscustomobject]@{Current=[pscustomobject]@{IsReadOnly=$false;Value=''}}
$control | Add-Member ScriptMethod TryGetCurrentPattern {param($id,$result) $result.Value=$valuePattern; return $true}
if (!(Get-EmptyEmailField $control)) {throw 'empty email'}
if (Get-EmptyEmailField @($control,$control)) {throw 'multiple fields'}
$valuePattern.Current.Value='existing@example.com'
if (Get-EmptyEmailField $control) {throw 'overwrite'}
$valuePattern.Current.Value=''
$control.Current.IsPassword=$true
if (Get-EmptyEmailField $control) {throw 'password'}
$control.Current.IsPassword=$false
$control.Current.Name='Verification code'
if (Get-EmptyEmailField $control) {throw 'unrelated'}
$control.Current.Name='Email address'
if (!(Get-EmptyEmailField $control)) {throw 'english email'}
$valuePattern.Current.IsReadOnly=$true
if (Get-EmptyEmailField $control) {throw 'readonly'}
foreach ($url in @('https://chatgpt.com/','https://auth.openai.com/#settings/Account','https://chatgpt.com.example.org/#settings/Account','https://chatgpt.com:9042/#settings/Account','https://chatgpt.com/auth/login#settings/Account','http://chatgpt.com/#settings/Account')) {
  if (Test-AccountPage $url) { throw 'unexpected navigation' }
}
$expected = 'sample+1@example.com'
if ((Get-EmailAction @('Cancel','Email sample+1@example.com') $expected $false) -ne 1) {throw 'address'}
if ((Get-EmailAction @('更改姓名','更改用户名','更改电子邮箱：sample+1@example.com') $expected $false) -ne 2) {throw 'pencil'}
if ((Get-EmailAction @('更改电子邮箱：other@example.com') $expected $true) -ne -1) {throw 'wrong pencil'}
if ((Get-EmailAction @('邮箱','取消') $expected $true) -ne 0) {throw 'zh'}
if ((Get-EmailAction @('Change email') $expected $true) -ne 0) {throw 'en'}
if ((Get-EmailAction @('other@example.com','Change email') $expected $false) -ne -1) {throw 'identity'}
if ((Get-EmailAction @('Email','修改邮箱') $expected $true) -ne -1) {throw 'ambiguous'}
if ((Get-EmailAction @('验证','Send verification email','Verify','Delete','Confirm','Save') $expected $true) -ne -1) {throw 'non-navigation'}
[void][Windows.Automation.AutomationElement]
[void][Windows.Automation.PropertyConditionFlags]::IgnoreCase
exit 0
`);
assert.equal(tests.status,0,tests.stderr);
// Simulate the foreground browser without opening a network connection.
const simulated = preamble
  .replace('[MailSettingsWindow]::SetPhysicalCursorPos($x,$y)', '($x -eq 1452 -and $y -eq 422)')
  .replace('[MailSettingsWindow]::GetPhysicalCursorPos([ref]$pos)', '($pos = 1812476200364L)')
  .replace('[MailSettingsWindow]::GetPhysicalCursorPos([ref]$last)', '($last = $pos + [int]$moved)')
  .replace('[Windows.Automation.AutomationElement]::FromPoint($point)', '$mail')
  .replace('[MailSettingsWindow]::mouse_event(6,0,0,0,[UIntPtr]::Zero)', '$mail.Invoke()')
  .replace('AddSeconds(12)','AddSeconds(2)')
  .replace('AddSeconds(15)','AddSeconds(1)')
  .replace('AddSeconds(45)','AddSeconds(1)')
  .replace('AddSeconds(5)','AddSeconds(1)')
  .replace('Start-Sleep -Milliseconds 3000','Start-Sleep -Milliseconds 10')
  .replace('Start-Sleep -Milliseconds 2200','Start-Sleep -Milliseconds 20')
  .replace('AddSeconds(3)','AddSeconds(1)')
  .replaceAll('[MailSettingsWindow]::GetForegroundWindow()', '[IntPtr]1')
  .replace('[Windows.Automation.AutomationElement]::FromHandle($handle)', '$fakeWindow');
const fixture = simulated + String.raw`
$fakeWindow = @{Current=@{ProcessId=$PID}}
function Get-DocumentUrl($doc) {
  if ($script:verified) {
    if (++$script:loadsAfterOtp -le 2) { return 'about:blank' }
    return 'https://chatgpt.com/#settings/Account'
  }
  if ($script:submits -and $transitionMock -and ++$script:afterSubmit -le 3) {
    return @('edge://newtab/', 'https://auth.openai.com/log-in/password?next=test', 'https://auth.openai.com/authorize/continue')[$script:afterSubmit-1]
  }
  if ($script:submits) { return $challenge }
  if ($script:filled -and $advanced) { return 'https://auth.openai.com/mfa' }
  if ($script:selected) { return 'https://auth.openai.com/log-in/password' }
  if ($script:clicked -and $intermediate -and ++$script:frames -le 5) { return 'edge://newtab/' }
  if ($script:clicked -and $redirect) {
    if (++$script:loads -eq 1) { return 'about:blank' }
    if ($script:loads -eq 2) { return 'https://auth.openai.com/log-in' }
  }
  if ($script:clicked) { return $nextUrl }
  'https://chatgpt.com/auth/login?next=%2Fsettings%2Faccount%3Fmweb_fallback%3D1'
}
$nextUrl='https://auth.openai.com/log-in/password'
function Get-VisibleControls($root,$kind) {
  if ($script:submits -and !$script:opened -and $kind -eq [Windows.Automation.ControlType]::Button) {
    if ($script:verified) { $script:foundAt=[DateTime]::UtcNow; return $mail }
    if ($ambiguous) { return @($verify,$verify) }
    return $verify
  }
  if ($script:opened) {
    if ($kind -eq [Windows.Automation.ControlType]::Text -and !$noDialog -and ++$script:dialogPoll -ge 2) {
      if ($script:sent) {
        if ($verifyMissing) { return }
        return @{Current=@{Name='验证电子邮箱'}}
      }
      return @{Current=@{Name='编辑电子邮箱'}}
    }
    if ($kind -eq [Windows.Automation.ControlType]::Edit) {
      if ($script:sent) { return $verifyEditor }
      return @(@{Current=@{Name='搜索'}},$editor)
    }
    if ($kind -eq [Windows.Automation.ControlType]::Button) {
      if ($script:sent) {
        if ($verifyMissing -or $verifyDisabled) { return }
        if ($verifyAmbiguous) { return @($verifyButton,$verifyButton) }
        return $verifyButton
      }
      if ($sendMissing) { return }
      $send.Current.IsEnabled = !$sendDisabled
      if ($sendAmbiguous) { return @($send,$send) }
      return $send
    }
  }
  if ($script:submits -and $kind -eq [Windows.Automation.ControlType]::Edit) { return $digits }
  if ($script:submits -and $kind -eq [Windows.Automation.ControlType]::Header) {
    return @{Current=@{Name='查看你的身份验证器应用'}}
  }
  if ($script:filled -and $kind -eq [Windows.Automation.ControlType]::Button) {
    if ($delayedSubmit -and ++$script:polls -lt 3) { return }
    return $nextButton
  }
  if ($script:clicked -and $kind -eq [Windows.Automation.ControlType]::Edit) {
    $control.Current.IsPassword=$true
    return $control
  }
  if ($script:clicked -and $kind -eq [Windows.Automation.ControlType]::Hyperlink) {
    if ($slowLink -and [DateTime]::UtcNow -lt $script:readyAt) { return }
    return $links
  }
  if ($kind -eq [Windows.Automation.ControlType]::Button) { return $script:buttons }
  return $control
}
$button = [pscustomobject]@{Current=@{Name='继续';IsEnabled=$true;IsOffscreen=$false}}
$button | Add-Member ScriptMethod TryGetCurrentPattern {param($id,$result) $result.Value=$this; return $true}
$button | Add-Member ScriptMethod Invoke {
  if ($patternMock.Current.Value -cne 'current@example.com' -or $script:clicked) { throw 'invalid click' }
  $script:clicked=$true
  $script:readyAt=[DateTime]::UtcNow.AddSeconds(11)
}
$buttons = @($button)
$nextButton = [pscustomobject]@{Current=@{Name='继续';IsEnabled=$true;IsOffscreen=$false}}
$nextButton | Add-Member ScriptMethod TryGetCurrentPattern {param($id,$result) $result.Value=$this; return $true}
$nextButton | Add-Member ScriptMethod Invoke {
  $script:submits++
  if (!$script:filled -or $script:submits -ne 1 -or $advanced) { throw 'invalid submit' }
}
$choice = [pscustomobject]@{Current=[pscustomobject]@{Name='使用密码继续';IsEnabled=$true;IsOffscreen=$false}}
$choice | Add-Member ScriptMethod TryGetCurrentPattern {param($id,$result) $result.Value=$this; return $true}
$choice | Add-Member ScriptMethod Invoke {
  if (!$script:clicked -or $script:selected) {throw 'wrong order'}
  $script:selected=$true
}
$verify = [pscustomobject]@{Current=@{Name='继续';IsEnabled=$true;IsOffscreen=$false}}
$mail = [pscustomobject]@{Current=@{Name='Email current@example.com';IsEnabled=$true;IsOffscreen=$false}}
foreach ($item in @($verify,$mail)) {
  $item | Add-Member ScriptMethod TryGetCurrentPattern {param($id,$result)
    if ($pencil -and $this -eq $mail) { return $false }
    $result.Value=$this; return $true}
}
$verify | Add-Member ScriptMethod Invoke {
  if (($digits.Current.Value -join '') -cne '012345' -or ++$script:verified -ne 1) { throw 'invalid OTP submit' }
}
$mail | Add-Member ScriptMethod Invoke {
  if (([DateTime]::UtcNow-$script:foundAt).TotalMilliseconds -lt 650) {throw 'clicked too soon'}
  if (!$script:verified -or ++$script:opened -ne 1) { throw 'invalid email click' }
}
$links=@($choice)
$challenge='https://chatgpt.com/settings/account'
$digits = @(foreach ($i in 1..6) {
  $cell = [pscustomobject]@{Current=[pscustomobject]@{IsReadOnly=$false;Value='';IsPassword=$false;Name='验证码'}}
  $cell | Add-Member ScriptMethod TryGetCurrentPattern {param($id,$result) $result.Value=$this; return $true}
  $cell | Add-Member ScriptMethod SetValue {param($v) $this.Current.Value=$v}
  $cell
})
$control = [pscustomobject]@{Current=[pscustomobject]@{Name='电子邮件地址';AutomationId='';IsPassword=$false}}
$patternMock = [pscustomobject]@{Current=[pscustomobject]@{IsReadOnly=$false;Value=''}}
$control | Add-Member ScriptMethod TryGetCurrentPattern {param($id,$result) $result.Value=$patternMock; return $true}
$patternMock | Add-Member ScriptMethod SetValue {param($email)
  $this.Current.Value=$email
  if ($script:clicked -and $email -ceq ' mock 密码 ') { $script:filled=$true }}
if ($delayRead) {
  $patternMock.Current | Add-Member -Force ScriptProperty Value {
    if ($script:pending -and ++$script:reads -gt 2) { return $script:pending }
    return ''
  } { $script:pending = $args[0] }
}
if ($pencil) {
  $mail.Current.Name='更改电子邮箱：current@example.com'
  $mail.Current.ControlType=[Windows.Automation.ControlType]::Button
  $mail.Current.BoundingRectangle=[Windows.Rect]::new(1433,404,37,37)
}
$editor = [pscustomobject]@{Current=@{Name='电子邮箱地址';IsEnabled=$true;IsOffscreen=$false;Value=[string]$existing}}
$editor | Add-Member ScriptMethod TryGetCurrentPattern {param($id,$result) $result.Value=$this; return $true}
$editor | Add-Member ScriptMethod SetValue {param($value)
  if (!$script:opened -or $this.Current.Value -or $value -cne 'new+test@example.org' -or ++$script:writes -ne 1) { throw 'unexpected write' }
  if (!$failedRead) { $this.Current.Value=$value }
}
$send = [pscustomobject]@{Current=[pscustomobject]@{Name='发送验证电子邮件';IsEnabled=$true;IsOffscreen=$false}}
$send | Add-Member ScriptMethod TryGetCurrentPattern {param($id,$result)
  if ($sendNoInvoke) { return $false }
  $result.Value=$this; return $true }
$send | Add-Member ScriptMethod Invoke {
  if ($sendThrows) { throw 'send failed' }
  if ($editor.Current.Value -cne 'new+test@example.org' -or ++$script:sends -ne 1) { throw 'invalid send' }
  $script:sent=1
}
$verifyEditor = [pscustomobject]@{Current=@{Name='验证码';IsEnabled=$true;IsOffscreen=$false;Value=[string]$verifyExistingValue}}
$verifyEditor | Add-Member ScriptMethod TryGetCurrentPattern {param($id,$result) $result.Value=$this; return $true}
$verifyEditor | Add-Member ScriptMethod SetValue {param($value)
  if (!$script:sent -or $this.Current.Value -or $value -cne '222222' -or ++$script:codeWrites -ne 1) { throw 'unexpected verify code write' }
  if (!$verifyReject) { $this.Current.Value=$value }
}
$verifyButton = [pscustomobject]@{Current=[pscustomobject]@{Name='验证';IsEnabled=$true;IsOffscreen=$false}}
$verifyButton | Add-Member ScriptMethod TryGetCurrentPattern {param($id,$result)
  if ($verifyNoInvoke) { return $false }
  $result.Value=$this; return $true }
$verifyButton | Add-Member ScriptMethod Invoke {
  if ($verifyThrows) { throw 'verify failed' }
  if ($verifyEditor.Current.Value -cne '222222' -or ++$script:verifyClicks -ne 1) { throw 'invalid verify click' }
}
$ok = Open-EmailSettings 'current@example.com' (Get-Process -Id $PID).Path $destination ([bool]$autoCode)
if ($ok -and $script:opened -eq 1 -and $script:verified -eq 1 -and $script:submits -eq 1) { exit 0 }
exit 1
`;
for (const [setup, status] of [
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $autoCode=$true", 25],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'", 23],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $existing='keep@example.com'", 21],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $failedRead=$true", 22],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $sendMissing=$true", 20],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $sendAmbiguous=$true", 20],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $sendDisabled=$true", 20],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $sendNoInvoke=$true", 20],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $sendThrows=$true", 24],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $autoCode=$true; $verifyMissing=$true", 26],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $autoCode=$true; $verifyExisting=$true; $verifyExistingValue='654321'", 29],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $autoCode=$true; $verifyDisabled=$true", 27],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $autoCode=$true; $verifyAmbiguous=$true", 27],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $autoCode=$true; $verifyNoInvoke=$true", 27],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $autoCode=$true; $verifyReject=$true", 27],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $autoCode=$true; $verifyThrows=$true", 27],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true", 0],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $moved=$true", 19],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $noDialog=$true", 18],
  ['', 7],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $mail.Current.Name='Email other@example.com'", 17],
  ["$challenge='https://auth.openai.com/mfa-challenge/test'; $transitionMock=$true; $digits=@($digits[0])", 0],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $ambiguous=$true", 12],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $verify.Current.Name='Continue'; $digits=@($digits[0])", 0],
  ["$challenge='https://auth.openai.com/mfa/challenge'", 0],
  ["$challenge='https://auth.openai.com/mfa/challenge'; $digits[0].Current.Value='1'", 15],
  ["$challenge='https://auth.openai.com/mfa/sms'", 7],
  ["$challenge='https://auth.openai.com/email-verification'", 7],
  ["$challenge='https://auth.openai.com.example.org/mfa/challenge'", 7],
  ["$pauseWindow=$true", 7],
  ["$nextUrl='https://auth.openai.com/email-verification'; $intermediate=$true", 7],
  ["$nextButton.Current.Name='Continue'; $delayedSubmit=$true", 7],
  ["$advanced=$true", 6],
  ["$nextUrl='https://auth.openai.com.example.org/log-in/password'", 9],
  ["$nextUrl='https://auth.openai.com/reset-password'", 4],
  ['$delayRead=$true', 7],
  ["$nextUrl='https://auth.openai.com/email-verification?auth_page=test'; $slowLink=$true", 7],
  ["$nextUrl='https://auth.openai.com/email-verification/'; $choice.Current.Name='输入密码继续'; $redirect=$true", 7],
  ["$nextUrl='https://auth.openai.com/email-verification'; $choice.Current.Name='使用 密码 继续'; $buttons+= $choice; $links=@()", 7],
  ["$nextUrl='https://auth.openai.com/email-verification'; $choice.Current.Name='Continue with password'; $buttons+= $choice; $links=@()", 7],
  ["$nextUrl='https://auth.openai.com/email-verification'; $links+= $choice", 11],
  ["$nextUrl='https://auth.openai.com.example.org/email-verification'", 9],
  ["$button.Current.Name='Continue'", 7],
  ["$button.Current.Name='登录'; $nextUrl='https://auth.openai.com/email-verification'", 7],
  ["$button.Current.Name='Log in'", 7],
  ["$button.Current.Name='Sign in with Google'", 3],
  ['$buttons=@($button,$button)', 3],
  ["$button.Current.Name='Continue with Google'", 3],
]) {
  const result = run(fixture.replace('$foreground = [IntPtr]1', '$foreground = if ($pauseWindow -and ++$script:checks -le 2) { [IntPtr]2 } else { [IntPtr]1 }').replace("if ($pencil) {", setup + "\nif ($pencil) {")
    .replace('if ($afterOtp) { exit 17 }','if ($afterOtp) { if ($script:opened -or $script:verified -ne 1) {exit 18}; exit 17 }')
    .replace('$afterOtp = $true\n                        $until = [DateTime]::UtcNow.AddSeconds(60)', '$afterOtp = $true; $until = [DateTime]::UtcNow.AddSeconds(4)')
    .replace('if ($step -ne 17) { exit $step }', String.raw`
      $status = $step
      if ($status -ne 17) {
      if ($status -eq 12 -and (($digits.Current.Value -join '') -cne '012345' -or $script:submits -ne 1)) {exit 13}
      if (($status -eq 7 -and $script:submits -ne 1) -or ($status -notin @(7,12,15) -and $script:submits)) {exit 10}
      if ($status -in @(6,7) -and ($patternMock.Current.Value -cne ' mock 密码 ' -or
          ($nextUrl -match '/email-verification' -and !$script:selected))) { exit 9 }
      exit $status }`)
    .replaceAll('exit 3', 'if ($script:clicked) {exit 8}; exit 3'), '" mock 密码 "\n"012345"\n"222222"\n');
  const output = result.stdout.trim().replaceAll('\r','');
  const codeRequested = [25,27].includes(status);
  const expectedOutput = [0,12,17,18,19,20,21,22,23,24,25,26,27,28,29].includes(status)
    ? (codeRequested ? 'password\notp\nmail_code' : 'password\notp')
    : [6,7,15].includes(status) ? 'password' : '';
  assert.equal(output,expectedOutput,setup + ' status=' + status + result.stderr);
  assert.equal(result.status,status,setup + ' error=' + (result.error||'') + ' signal=' + result.signal + result.stderr);
}
const badCodeSetup = "$challenge='https://auth.openai.com/mfa/challenge'; $pencil=$true; $destination='new+test@example.org'; $autoCode=$true";
const badCode = run(fixture.replace('$foreground = [IntPtr]1', '$foreground = [IntPtr]1')
  .replace("if ($pencil) {", badCodeSetup + "\nif ($pencil) {")
  .replace('if ($afterOtp) { exit 17 }','if ($afterOtp) { if ($script:opened -or $script:verified -ne 1) {exit 18}; exit 17 }')
  .replace('$afterOtp = $true\n                        $until = [DateTime]::UtcNow.AddSeconds(60)', '$afterOtp = $true; $until = [DateTime]::UtcNow.AddSeconds(4)')
  .replace('if ($step -ne 17) { exit $step }', String.raw`
      $status = $step
      if ($status -ne 17) {
      if ($status -eq 12 -and (($digits.Current.Value -join '') -cne '012345' -or $script:submits -ne 1)) {exit 13}
      if (($status -eq 7 -and $script:submits -ne 1) -or ($status -notin @(7,12,15) -and $script:submits)) {exit 10}
      if ($status -in @(6,7) -and ($patternMock.Current.Value -cne ' mock 密码 ' -or
          ($nextUrl -match '/email-verification' -and !$script:selected))) { exit 9 }
      exit $status }`)
  .replaceAll('exit 3', 'if ($script:clicked) {exit 8}; exit 3'), '" mock 密码 "\n"012345"\n"bad"\n');
assert.equal(badCode.status,28,badCode.stderr);
assert.equal(badCode.stdout.trim().replaceAll('\r',''),'password\notp\nmail_code',badCode.stderr);
console.log('PASS: PowerShell entry, official page, email identity, English/Chinese controls, single password and OTP submits, delayed account page, pencil, editor, target email fill, send verification email click, host mail_code request, verification code fill and verify click.');
