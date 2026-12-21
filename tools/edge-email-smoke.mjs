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
let complete;
const result = new Promise(resolveResult => {complete=resolveResult;});
const server = createServer((req,res)=>{
  const url = new URL(req.url,'http://127.0.0.1');
  res.setHeader('Content-Type','text/html; charset=utf-8');
  if(url.pathname==='/received'){
    complete({which:url.searchParams.get('which'),email:url.searchParams.get('email')});
    return res.end('done');
  }
  if(url.pathname!=='/log-in') return res.end();
  const which=url.searchParams.get('which')==='old'?'old':'new';
  visits.push(which);
  res.end('<title>'+title+'</title><form action="/received">'+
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
  const script = await readFile('src-tauri/src/desktop_switch.ps1','utf8');
  const entry=script.lastIndexOf('\ntry {');
  assert(entry>0);
  // Restrict the test copy to this new process and its two local fixtures.
  const fixture=script.slice(0,entry)+'\n'+
    'function Get-AuthWindows([switch]$PrivateOnly) {\n'+
    '  $top=[System.Windows.Automation.AutomationElement]::RootElement\n'+
    '  $windows=$top.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition)\n'+
    '  $windows | Where-Object { $_.Current.ProcessId -eq '+edge.pid+' -and $_.Current.Name -like "'+title+'*" }\n}\n'+
    'function Test-AuthUrl([string]$value) { $value -in @("'+url('old')+'","'+url('new')+'") }\n'+script.slice(entry);
  const bootstrap='$source=$env:ACCOUNT_DESK_SWITCH_SOURCE; Remove-Item Env:ACCOUNT_DESK_SWITCH_SOURCE; & ([scriptblock]::Create($source))';
  const started = performance.now();
  let ready;
  helper=spawn('powershell.exe',['-NoProfile','-NonInteractive','-EncodedCommand',Buffer.from(bootstrap,'utf16le').toString('base64')],
    {env:{...process.env,ACCOUNT_DESK_SWITCH_SOURCE:fixture},windowsHide:true,stdio:['pipe','pipe','ignore']});
  const failed=new Promise((_,reject)=>{
    timer=setTimeout(()=>reject(new Error('Timed out waiting for the synthetic email')),35000);
    helper.on('error',reject);
    helper.once('exit',code=>reject(new Error('Helper stopped before submission: '+code)));
    createInterface({input:helper.stdout}).on('line',line=>{
      if(line!=='authorize '+url('new')) return reject(new Error('Unexpected login stage: '+line));
      ready = performance.now();
      const second=launch('new');
      second.once('error',reject);
      second.once('spawn',()=>helper.stdin.write('true\n'));
    });
  });
  helper.stdin.write(JSON.stringify({email,authorization_url:url('new'),browser_wait_seconds:20})+'\n');
  assert.deepEqual(await Promise.race([result,failed]),{which:'new',email});
  console.log('Timing (ms):', JSON.stringify({handoff: Math.round(ready-started), form: Math.round(performance.now()-ready), total: Math.round(performance.now()-started)}));
  console.log('PASS: second Edge InPrivate window, replaced email edit, exact submission to the new fixture');
} finally {
  clearTimeout(timer);
  helper?.kill();
  edge.kill();
  server.closeAllConnections();
  server.close();
}
