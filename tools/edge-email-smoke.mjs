// Windows, real Edge UI Automation, isolated profile and synthetic loopback pages only.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {once} from 'node:events';
import {mkdtemp, readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {resolve} from 'node:path';
import {createInterface} from 'node:readline';
import {setTimeout as delay} from 'node:timers/promises';

const executable = process.argv[2] ?? resolve(process.env['ProgramFiles(x86)'], 'Microsoft/Edge/Application/msedge.exe');
const home = await mkdtemp(resolve('.qa/edge-email-'));
const title = 'Desk QA ' + randomUUID();
const email = 'fixture@example.test';
const visits = [];
let submittedEmail;
let passwordRequests = 0;
let codeRequests = 0;
let complete;
const result = new Promise(resolveResult => {complete=resolveResult;});
const server = createServer((req,res)=>{
  const url = new URL(req.url,'http://127.0.0.1');
  res.setHeader('Content-Type','text/html; charset=utf-8');
  if(url.pathname==='/received'){
    complete({which:url.searchParams.get('which'),email:submittedEmail,matched:url.searchParams.get('matched')});
    return res.end('done');
  }
  if(url.pathname==='/email-verification'){
    return res.end(`<title>${title}</title><p>Code sent to ${email}</p><form>
      <label for="code">验证码</label><input id="code" required>
      <button>验证</button></form><script>
        document.querySelector('form').onsubmit=event=>{
          event.preventDefault();
          const matched=document.querySelector('#code').value==='012345';
          location.href='/received?which=new&matched='+matched;
        };
      </script>`);
  }
  if(url.pathname==='/log-in/password'){
    return res.end(`<title>${title}</title><form>
      <label for="password">密码</label><input type="password" id="password" required>
      <button id="submit-login" disabled>登录</button></form>
      <script>
        const field=document.querySelector('#password');
        field.addEventListener('focus',()=>field.replaceWith(field.cloneNode()),{once:true});
        document.addEventListener('input',()=>document.querySelector('#submit-login').disabled=false);
        document.querySelector('form').onsubmit=event=>{
          event.preventDefault();
          const matched=document.querySelector('#password').value===' QA-fixture! ';
          location.href=matched?'/email-verification':'/received?which=new&matched=false';
        };
      </script>`);
  }
  if(url.pathname==='/email'){
    submittedEmail=url.searchParams.get('email');
    if(url.searchParams.get('which')!=='new') return res.end('unexpected window');
    res.writeHead(303,{Location:'/log-in/password'});
    return res.end();
  }
  if(url.pathname!=='/log-in') return res.end();
  const which=url.searchParams.get('which')==='old'?'old':'new';
  visits.push(which);
  res.end('<title>'+title+'</title><form action="/email">'+
    '<input type="hidden" name="which" value="'+which+'">'+
    '<label for="_R_35H1_-email">电子邮件地址</label><input id="_R_35H1_-email" name="email" type="email" required>'+
    '<button id="next" disabled>继续</button></form><script>'+
    'let mounted=false;document.addEventListener("input",event=>{const input=event.target;'+
    'if(!mounted){mounted=true;const copy=input.cloneNode();copy.value="";input.replaceWith(copy);return}'+
    'document.getElementById("next").disabled=!input.validity.valid;});</script>');
});
server.listen(0,'127.0.0.1');
await once(server,'listening');
const origin = 'http://127.0.0.1:'+server.address().port;
const url = which => origin+'/log-in?which='+which;
const launch = which => spawn(executable,['--user-data-dir='+home,'--no-first-run','--no-default-browser-check',
  '--inprivate','--new-window',url(which)],{windowsHide:true,stdio:'ignore'});
const edge=launch('old');
let helper;
let timer;
try {
  await once(edge,'spawn');
  for(let i=0;i<50 && !visits.includes('old');i++) await delay(200);
  assert(visits.includes('old'),'First QA window did not load');
  await delay(1200);
  const script = (await readFile('src-tauri/src/desktop_switch.ps1','utf8')).replaceAll('\r\n','\n');
  const otp = await readFile('src-tauri/src/desktop_otp.ps1','utf8');
  const entry=script.lastIndexOf('\ntry {');
  assert(entry>0);
  // Restrict the test copy to this new process and its two local fixtures.
  const fixture=script.slice(0,entry)+'\n'+
    'function Get-AuthWindows([switch]$PrivateOnly) {\n'+
    '  $top=[System.Windows.Automation.AutomationElement]::RootElement\n'+
    '  $windows=$top.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition)\n'+
    '  $windows | Where-Object { $_.Current.ProcessId -eq '+edge.pid+' -and $_.Current.Name -like "'+title+'*" }\n}\n'+
    'function Test-AuthUrl([string]$value) { $value -in @("'+url('old')+'","'+url('new')+'","'+origin+'/log-in/password","'+origin+'/email-verification") }\n'+script.slice(entry);
  const bootstrap='$source=$env:ACCOUNT_DESK_SWITCH_SOURCE; Remove-Item Env:ACCOUNT_DESK_SWITCH_SOURCE; & ([scriptblock]::Create($source))';
  const started = performance.now();
  let ready;
  let awaitingCallback = false;
  helper=spawn('powershell.exe',['-NoProfile','-NonInteractive','-EncodedCommand',Buffer.from(bootstrap,'utf16le').toString('base64')],
    {env:{...process.env,ACCOUNT_DESK_SWITCH_SOURCE:fixture,ACCOUNT_DESK_OTP:otp},windowsHide:true,stdio:['pipe','pipe','ignore']});
  const failed=new Promise((_,reject)=>{
    timer=setTimeout(()=>reject(new Error('Timed out waiting for the synthetic login')),35000);
    helper.on('error',reject);
    helper.once('close',code=>{
      if(code!==0 || !awaitingCallback) reject(new Error('Helper stopped before submission: '+code));
    });
    createInterface({input:helper.stdout}).on('line',line=>{
      if(line==='await-callback' && codeRequests===1){
        awaitingCallback = true;
        return;
      }
      if(line==='password'&&++passwordRequests===1){
        helper.stdin.write(JSON.stringify(' QA-fixture! ')+'\n');
        return;
      }
      if(line==='email-otp'&&++codeRequests===1&&passwordRequests===1){
        helper.stdin.write(JSON.stringify('012345')+'\n');
        return;
      }
      if(line!=='authorize '+url('new')) return reject(new Error('Unexpected login stage: '+line));
      ready = performance.now();
      const second=launch('new');
      second.once('error',reject);
      second.once('spawn',()=>helper.stdin.write('true\n'));
    });
  });
  helper.stdin.write(JSON.stringify({email,email_otp:true,authorization_url:url('new'),browser_wait_seconds:25})+'\n');
  assert.deepEqual(await Promise.race([result,failed]),{which:'new',email,matched:'true'});
  assert.equal(passwordRequests,1);
  assert.equal(codeRequests,1);
  console.log('Timing (ms):', JSON.stringify({handoff: Math.round(ready-started), form: Math.round(performance.now()-ready), total: Math.round(performance.now()-started)}));
  console.log('PASS: second Edge InPrivate window, replaced email and password edits, email code submission');
} finally {
  clearTimeout(timer);
  helper?.kill();
  edge.kill();
  server.closeAllConnections();
  server.close();
}
