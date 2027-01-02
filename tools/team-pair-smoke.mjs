// Two independent synthetic vaults, one loopback server, no real account sign-in.
import assert from 'node:assert/strict';
import { execFile, execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { createServer as createTestServer } from 'node:http';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { promisify } from 'node:util';
import { chromium } from 'playwright-core';

// windowsHide only affects startup. Keep later dialogs and restarts on a separate desktop too.
if (process.platform === 'win32' && !/^DeskQA-[a-f0-9]{32}$/.test(process.env.ACCOUNT_DESK_QA_DESKTOP ?? '')) {
  execFileSync('pwsh.exe', ['-NoProfile', '-NonInteractive', '-File', join(import.meta.dirname, 'qa-desktop.ps1'),
    '-Entry', import.meta.filename, '-Node', process.execPath], {stdio:'inherit', windowsHide:true});
  process.exit(0);
}

const server = resolve(process.env.ACCOUNT_DESK_SMOKE_SERVER ?? 'server/target/debug/account-desk-server.exe');
const desktop = resolve(process.env.ACCOUNT_DESK_SMOKE_CLIENT ?? 'src-tauri/target/release/account-desk.exe');
const dir = resolve('.qa', 'pair-' + randomUUID());
await mkdir(dir, {recursive:true});
// Only the full run needs a synthetic desktop usage response. Never write
// a simulated session for a release binary or a user-specified older peer.
const focused = Object.entries(process.env).some(([key,value]) =>
  /^QA_(LEAVE|PUBLISH|DUPLICATES|ISSUES|LEGACY_CONFLICT|CONFLICT|QUEUE|RENAME|REBIND|DELTA|STABILITY|DISTRIBUTION|MONITOR|ANNOUNCEMENT)_ONLY$/.test(key) && value==='1');
let fixtureDesktop;
if (!focused || process.env.QA_MONITOR_ONLY==='1') {
  assert(!process.env.ACCOUNT_DESK_SMOKE_PEER, 'Use a focused scenario for mixed-version peers');
  const output=execFileSync('cargo',['test','--manifest-path','src-tauri/Cargo.toml','--release',
    '--features','tauri/custom-protocol','--locked','--no-run','--message-format=json-render-diagnostics'],
    {encoding:'utf8',windowsHide:true,maxBuffer:16*1024*1024});
  const binary=output.trim().split(/\r?\n/).map(line=>JSON.parse(line))
    .find(item=>item.profile?.test && item.target.name==='account-desk' && item.executable)?.executable;
  assert(binary,'Rust desktop test executable missing');
  fixtureDesktop=join(dir,'pair-desktop.exe');
  await copyFile(binary,fixtureDesktop);
  await copyFile(join(desktop,'..','WebView2Loader.dll'),join(dir,'WebView2Loader.dll'));
}
async function verifyDesktop(page,name,account) {
  assert(fixtureDesktop);
  const jwt=claims=>'fixture.'+Buffer.from(JSON.stringify(claims)).toString('base64url')+'.mock';
  await writeFile(join(dir,name,'default-codex','auth.json'),JSON.stringify({tokens:{
    account_id:'pair-atlas',id_token:jwt({email:'atlas@example.com'}),
    access_token:jwt({'https://api.openai.com/auth':{chatgpt_user_id:'user_fixture_0',chatgpt_account_id:'pair-atlas'}})
  }}));
  const verified=await invoke(page,'monitor_desktop',{automatic:false,expectedAccount:account});
  assert.equal(verified?.verifiedAccount,account,verified?.quotaError);
  // Verification commits locally. The team's next sync publishes the sample.
  await command(page,'sync');
}
const config = join(dir,'local.toml');
const children = [], browsers = [];
const setup=randomBytes(32).toString('hex');
const hash=createHash('sha256').update(setup).digest('hex');
async function port() {
  const socket = createServer().listen(0,'127.0.0.1');
  await once(socket,'listening');
  const number = socket.address().port;
  await new Promise(done => socket.close(done));
  return number;
}
const address = '127.0.0.1:' + await port();
const origin = 'http://' + address;
const issuesOnly=process.env.QA_ISSUES_ONLY==='1';
let restoredIds='';
const duplicatesOnly=process.env.QA_DUPLICATES_ONLY==='1';
const lostReplies=process.env.QA_LOST_REPLIES==='1';
const legacyClaims=process.env.QA_LEGACY_CLAIMS==='1';
const deltaOnly=process.env.QA_DELTA_ONLY==='1';
const stabilityOnly=process.env.QA_STABILITY_ONLY==='1';
let unavailable=false,failedPulls=0,holdNext=false,release;
const transfers=[];
let pausePrepare=false,resumePrepare,staleTurns=0,conflictReplies=0,issuedInvitations=0;
let url=origin,drop='';
const fixture=createTestServer(async(req,res)=>{
  try{
    if(req.url!=='/v1/device-books'||req.method!=='POST')return res.writeHead(404).end();
    const parts=[];
    for await(const chunk of req)parts.push(chunk);
    const body=Buffer.concat(parts);
    const {op,payload,delta,version,layout}=JSON.parse(body);
    if(holdNext && op==='sync'){
      holdNext=false;
      await new Promise(done=>{release=done;});
      return res.writeHead(503).end();
    }
    if(unavailable && op==='sync'){
      failedPulls++;
      return res.writeHead(503).end();
    }
    if(pausePrepare&&op==='prepareSync'){
      pausePrepare=false;
      await new Promise(done=>{resumePrepare=done;});
    }
    const extra={};
    for(const key of ['user-agent','x-account-desk-delta','x-account-desk-samples','x-account-desk-turns','x-account-desk-turn','x-account-desk-heartbeat']){
      if(req.headers[key])extra[key]=req.headers[key];
    }
    const result=await fetch(origin+'/v1/device-books',{method:'POST',body,
      headers:{...extra,'content-type':'application/json',authorization:req.headers.authorization},redirect:'error'});
    let answer=Buffer.from(await result.arrayBuffer());
    if(result.status===409)conflictReplies++;
    if(op==='pair'&&result.ok)issuedInvitations++;
    if(op==='prepareSync'&&result.ok&&!JSON.parse(answer).writeTurn)staleTurns++;
    if((deltaOnly||stabilityOnly)&&result.ok&&op==='sync'){
      const reply=JSON.parse(answer);
      transfers.push({snapshot:payload?.length,delta:delta?.length,download:reply.payload?.length,
        known:version,queued:!!layout&&!req.headers['x-account-desk-turns'],
        compact:!!reply.heartbeat,registry:!!reply.registry,claims:!!reply.claims,
        received:reply.deltaSync?.entries?.length,version:reply.version});
    }
    if(legacyClaims&&result.ok){
      const data=JSON.parse(answer);
      delete data.directClaim;
      answer=Buffer.from(JSON.stringify(data));
    }
    if(result.ok && drop===op && (op!=='sync'||payload||delta)){
      drop='';
      return res.destroy();
    }
    // Exercise error handling without Content-Length, including suspension and removal.
    res.writeHead(result.status,{'content-type':'application/json'}).end(answer);
  }catch(error){console.error(error.message);res.destroy();}
});
async function lose(page,op,fields,request=op){
  drop=request;
  await assert.rejects(()=>command(page,op,fields));
  assert.equal(drop,'','expected a successful server commit before simulating the lost response');
}
function launch(file,args,env = process.env) {
  const child = spawn(file,args,{env,windowsHide:true,stdio:['ignore','ignore','inherit']});
  children.push(child);
  return child;
}
async function stop(child) {
  if (child.exitCode !== null || child.signalCode !== null) return;
  const done = once(child,'exit');
  child.kill();
  await done;
}
async function until(check,description) {
  const limit = Date.now()+25000;
  do {
    const result = await check();
    if (result) return result;
    await sleep(250);
  } while (Date.now()<limit);
  throw new Error('Timed out: '+description);
}
async function serve(path = config, program = server) {
  const child = launch(program,['--config',path,'serve']);
  await until(async()=> (await fetch(origin+'/readyz').catch(()=>null))?.ok,'server');
  return child;
}
const invoke = (page,cmd,args = {}) => page.evaluate(([cmd,args]) => window.__TAURI_INTERNALS__.invoke(cmd,args), [cmd,args]);
const click=(view,name)=>view.getByRole('button',{name,exact:true}).click();
const nav=(p,name)=>click(p.getByRole('navigation',{name:'主要导航'}),name);
async function desk(p){
  await nav(p,'同步管理');
  await click(p,'设备工作台');
  await machine(p,'全部设备').click();
}
const machine=(p,name)=>p.locator('button.wb-machine').filter({hasText:name});
async function pull(p){
  await desk(p);
  await click(p,'立即同步');
  await until(()=>p.getByRole('button',{name:'立即同步',exact:true}).isEnabled(),'finish sync');
}
async function openTeamAccount(p,id){
  await nav(p,'账号枢纽');
  await click(p,'表格视图');
  // The primary smoke fixture ships with a saved tag/connection filter.
  await p.locator('.account-toolbar .detailed-filters summary').click();
  await click(p.locator('.account-toolbar'),'恢复默认');
  await p.keyboard.press('Escape');
  const row=(await snap(p)).accounts.find(a=>a.id===id);
  assert(row);
  await p.getByLabel('搜索账号',{exact:true}).fill(row.email);
  await p.locator('tr[data-row="'+id+'"] .detail-col button').click();
}
async function publish(p,emails,claim=false){
  await desk(p);
  await click(p,'同步本地账号');
  for(const email of emails)await p.getByRole('checkbox',{name:new RegExp('选择同步 '+email+' ')}).check();
  if(claim)await p.getByLabel('同名处理').selectOption('review');
  await click(p,'同步所选 ('+emails.length+')');
  if(claim)await p.locator('.wb-group').first().waitFor();
  else {
    await p.locator('.lp-report').waitFor();
    assert.equal(await p.locator('.lp-report').innerText(),'新增 '+emails.length+' 个');
    await click(p,'返回团队账号');
  }
}
async function issue(p){
  await desk(p);
  await click(p,'配对新设备');
  await click(p,'生成配对码');
  const code=await p.getByLabel('配对码',{exact:true}).inputValue();
  await click(p.locator('.wb-dialog'),'关闭');
  return code;
}
const snap=p=>invoke(p,'snapshot');
async function command(p,op,fields={}){
  return invoke(p,'device_action',{action:{op,...fields},generation:(await snap(p)).vaultGeneration});
}
async function start(name,resume=false,peer=process.env.ACCOUNT_DESK_SMOKE_PEER) {
  const data=join(dir,name);
  const debugPort = await port();
  const endpoint = 'http://127.0.0.1:'+debugPort;
  const env = {...process.env,NO_PROXY:'127.0.0.1,localhost',CODEX_HOME:join(data,'default-codex'),
    WEBVIEW2_USER_DATA_FOLDER:join(data,'webview'),
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-address=127.0.0.1 --remote-debugging-port='+debugPort};
  if(!resume)execFileSync(process.execPath,['tools/desktop-smoke.mjs',name==='A'?'fixture':'team-live-fixture',data],{windowsHide:true,
    env:{...env,QA_TEAM_ACCOUNT_IDS:name==='B'?restoredIds:'',TEAM_JOIN_FIXTURE:'1',QA_SECOND_DEVICE:name==='B'?'1':'',
      QA_DISTINCT_PERSONAL:name==='C'&&process.env.QA_DISTRIBUTION_ONLY==='1'?'1':''}});
  if(duplicatesOnly&&name==='B'&&!resume){
    // A restored personal book has the same record UUIDs but no pairing cache.
    await copyFile(join(dir,'A','accounts.vault'),join(data,'accounts.vault'));
  }
  // Allow a released or earlier build as the second peer, always on synthetic data.
  const client=name==='B'&&peer?resolve(peer):desktop;
  if (fixtureDesktop) {
    launch(fixtureDesktop,['--ignored','--exact','pair_fixture_desktop','--nocapture'],
      {...env,ACCOUNT_DESK_PAIR_FIXTURE:'1'});
  } else launch(client,['--data-dir',data],env);
  await until(async()=> {
    const response=await fetch(endpoint+'/json/list').catch(()=>null);
    return response?.ok && (await response.json()).some(tab=>tab.url.includes('tauri.localhost'));
  },name+' WebView');
  const browser=await chromium.connectOverCDP(endpoint);
  browsers.push(browser);
  const page=await until(()=>browser.contexts().flatMap(c=>c.pages()).find(p=>p.url().includes('tauri.localhost')),name+' ready page');
  const upgrade = page.getByRole('dialog',{name:/^发现新版本 v/});
  await page.addLocatorHandler(upgrade,()=>click(upgrade,'稍后再说'));
  const password=page.getByLabel('主密码',{exact:true});
  const dashboard=page.getByRole('heading',{name:'ChatGPT 账号簿'});
  await password.or(dashboard).first().waitFor();
  if(await password.isVisible()){
    await password.fill('Synthetic quota regression vault!42');
    await page.getByRole('button',{name:'解锁',exact:true}).click();
  }
  await dashboard.waitFor();
  page.setDefaultTimeout(22000);
  page.on('pageerror',error=>console.error(error.message));
  if(!resume)assert.equal((await snap(page)).devices,null);
  return page;
}
async function enroll(page,name,code,joining){
  await nav(page,'同步管理');
  if(joining)await click(page,'加入已有空间');
  await page.getByLabel('服务地址',{exact:true}).fill(url);
  const field=page.getByLabel('设备名称',{exact:true});
  await field.fill('超长设备名');
  await page.getByText('15 / 12 字节 · 名称过长，请缩短').waitFor();
  await field.fill(name);
  await page.getByLabel(joining?'一次性配对码':'服务端开通码',{exact:true}).fill(code);
  await page.getByRole('checkbox').check();
  await click(page,joining?'连接设备':'创建团队空间');
  await until(async()=>!!(await snap(page)).devices,'enrollment');
  await page.locator('.wb-modes').waitFor();
  if(await page.getByRole('alert').count())throw Error(await page.getByRole('alert').innerText());

}
console.log(dir);
exercise: try{
  await writeFile(config,'bind = "'+address+'"\ndatabase = '+JSON.stringify(join(dir,'pair.sqlite'))+
    '\ntoken_pepper = "'+randomBytes(32).toString('hex')+'"\ndevice_setup_hash = "'+hash+'"\n');
  const firstServer=await serve();
  if(lostReplies||legacyClaims||deltaOnly||stabilityOnly||process.env.QA_QUEUE_ONLY==='1'){
    fixture.listen(0,'127.0.0.1');
    await once(fixture,'listening');
    url='http://127.0.0.1:'+fixture.address().port;
  }
  const a=await start('A');
  const aProcess=children.at(-1);
  if(issuesOnly){
    const accounts=(await snap(a)).accounts;
    restoredIds=JSON.stringify(['atlas','lumen','poppy','mira','haven'].map(name=>accounts.find(r=>r.email===name+'@example.com').id));
  }
  let b=await start('B');
  const original=await snap(a),second=await snap(b);
  if(lostReplies)await lose(a,'create',{server:url,name:'书房电脑',code:setup});
  await enroll(a,'书房电脑',setup,false);
  if(duplicatesOnly){
    const linked=original.accounts.find(r=>r.email==='atlas@example.com');
    const later=original.accounts.find(r=>r.email==='haven@example.com');
    assert(linked.linkProfile);
    await publish(a,[linked.email]);
    await enroll(b,'随身电脑',await issue(a),true);
    await pull(b);
    const joined=await snap(b);
    assert.equal(joined.accounts.length,original.accounts.length);
    assert(joined.devices.accounts[linked.id]);
    assert.equal(joined.accounts.find(r=>r.id===linked.id).linkProfile,linked.linkProfile);
    // A later collision must stay separate until the user reviews it.
    // Marking available also records review confirmation. Set it on both
    // fixtures so that the final rejoin has matching review flags.
    for(const page of [a,b])await invoke(page,'mark_accounts',{ids:[later.id],availability:'available'});
    await pull(a);
    await publish(a,[later.email]);
    await pull(b);
    const staged=await snap(b);
    assert.equal(staged.accounts.filter(r=>r.email===later.email).length,2);
    const plan=await command(b,'scanDuplicates');
    assert.equal(plan.duplicates.length,1);
    assert(plan.duplicates[0].version,plan.duplicates[0].reason);
    assert.deepEqual(plan.duplicates[0].changes,[]);
    await invoke(b,'mark_accounts',{ids:[later.id],availability:'unchecked'});
    const changed=(await command(b,'scanDuplicates')).duplicates[0];
    assert(changed.changes.includes('availability'));
    assert.equal(changed.teamState,'available');
    await assert.rejects(()=>command(b,'mergeDuplicates',{selection:{[later.id]:plan.duplicates[0].version},useTeam:true}));
    await assert.rejects(()=>command(b,'mergeDuplicates',{selection:{[later.id]:changed.version}}));
    // mark_accounts above bypassed the UI; refresh its snapshot as a normal edit would.
    await pull(b);
    await click(b,'同步本地账号');
    await b.locator('.lp-row').filter({hasText:later.email}).getByRole('button',{name:'合并',exact:true}).click();
    await b.locator('.lp-report').waitFor();
    assert.equal(await b.locator('.lp-report').innerText(),'合并 1 个',await b.locator('.lp-row .lp-error').allTextContents().then(v=>v.join(' ')));
    await click(b,'返回团队账号');
    const result=await snap(b);
    assert.equal(result.devices.version,staged.devices.version);
    assert.equal(result.accounts.length,original.accounts.length);
    assert(result.devices.accounts[later.id]);
    assert.equal(result.accounts.find(r=>r.id===later.id).availability,'available');
    assert.equal(result.devices.accounts[later.id].manager,joined.devices.accounts[linked.id].manager);
    await pull(b);
    await pull(a);
    assert.equal((await command(b,'scanDuplicates')).duplicates.length,0);
    assert.equal(Object.keys((await snap(a)).devices.accounts).length,2);
    await command(b,'detach');
    const restored=await snap(b);
    assert.equal(restored.accounts.length,original.accounts.length);
    assert.equal(restored.accounts.find(r=>r.id===linked.id).linkProfile,linked.linkProfile);
    assert.equal(restored.accounts.find(r=>r.id===later.id).availability,'unchecked');
    await invoke(b,'mark_accounts',{ids:[later.id],availability:'available'});
    await b.reload();
    await b.getByRole('heading',{name:'ChatGPT 账号簿'}).waitFor();
    await enroll(b,'随身电脑',await issue(a),true);
    await pull(b);
    const again=await snap(b);
    assert.equal(again.accounts.length,original.accounts.length);
    assert(again.devices.accounts[linked.id]&&again.devices.accounts[later.id]);
    assert.equal(again.accounts.find(r=>r.id===linked.id).linkProfile,linked.linkProfile);
    console.log('PASS: paired original, reviewed local merge, preserved CLI and manager, detached and rejoined without duplicates');
    break exercise;
  }
  const code=await issue(a);
  assert.equal(code.length,43);
  if(lostReplies)await lose(b,'join',{server:url,name:'随身电脑',code});
  await enroll(b,'随身电脑',code,true);
  await pull(a);
  assert.equal(Object.keys((await snap(a)).devices.accounts).length,0);
  assert.equal((await snap(b)).accounts.length,second.accounts.length);
  assert.equal(await invoke(a,'monitor_desktop',{automatic:false}),null,'no desktop session in the isolated vault');
  if(process.env.QA_ANNOUNCEMENT_ONLY==='1'){
    const dialog=p=>p.getByRole('dialog',{name:'团队公告',exact:true});
    const note=join(dir,'公告 preview.txt');
    const post=(device,apply=true)=>promisify(execFile)(desktop,
      ['--announce-team',note,'--data-dir',join(dir,device),...(apply?['--apply']:[])],
      {windowsHide:true,encoding:'utf8',timeout:30000,env:{...process.env,NO_PROXY:'127.0.0.1,localhost'}});
    const md=join(dir,'notice.md');
    const postMarkdown=({device='A',apply=true,images=[]}={})=>promisify(execFile)(desktop,
      ['--announce-team',md,'--data-dir',join(dir,device),...images.flatMap(file=>['--image',file]),...(apply?['--apply']:[])],
      {windowsHide:true,encoding:'utf8',timeout:30000,env:{...process.env,NO_PROXY:'127.0.0.1,localhost'}});
    for(const p of [a,b])await invoke(p,'trust_device',{trusted:true});
    const initial=(await snap(a)).devices.version;
    const first='周五维护提醒\n请提前保存进度。<b>纯文本</b>';
    await writeFile(note,first);
    assert.match((await post('A',false)).stdout,/公告预览/);
    await assert.rejects(()=>post('B'),err=>err.stderr.includes('K8'));
    await pull(b);
    for(const p of [a,b])assert(await p.getByRole('button',{name:'查看公告'}).isDisabled());
    assert.match((await post('A')).stdout,/团队公告已发布/);
    if(process.env.ACCOUNT_DESK_SMOKE_PEER){
      const device=(await snap(b)).devices.device;
      const noAnnouncement=async()=>{
        const space=(await snap(b)).devices;
        assert.equal(space.device,device);
        assert.equal(space.version,initial);
        assert.equal(space.announcements,false);
        assert.equal(space.announcement,null);
        assert.equal(await dialog(b).count(),0);
        assert(await b.getByRole('button',{name:'查看公告'}).isDisabled());
      };
      await pull(b);
      await noAnnouncement();
      await writeFile(md,'# 使用指南\n\n请先**同步**，再查看[说明](https://example.test)。');
      await postMarkdown();
      await command(b,'heartbeat');
      await noAnnouncement();
      await pull(b);
      await noAnnouncement();
      console.log('PASS: older client sync and heartbeat have no text, Markdown summary or popup');
      // Launch the new executable against the same paired synthetic vault.
      await stop(children.pop());
      b=await start('B',true,desktop);
      await b.evaluate(()=>window.dispatchEvent(new Event('online')));
      await dialog(b).locator('.ann-rich strong').filter({hasText:'同步'}).waitFor();
      assert.equal(await dialog(b).locator('.ann-row').count(),2);
      const upgraded=(await snap(b)).devices;
      assert.equal(upgraded.device,device);
      assert.equal(upgraded.version,initial);
      assert.equal(upgraded.announcementEpoch,2);
      console.log('PASS: upgraded peer receives latest rich post and both history entries without re-pairing');
      break exercise;
    }
    for(const p of [b,a]){
      await click(p,'立即同步');
      await dialog(p).waitFor();
      assert.equal(await dialog(p).locator('.announcement-text').textContent(),first);
      assert.equal(await dialog(p).locator('.announcement-text b').count(),0);
      assert(await dialog(p).evaluate(el=>el.scrollWidth<=el.clientWidth),'announcement fits inside its dialog');
      if(p===b)await p.screenshot({path:join(dir,'announcement.png'),animations:'disabled'});
      await click(dialog(p),p===a?'关闭':'知道了');
      await pull(p);
      assert.equal(await dialog(p).count(),0);
      assert.equal((await snap(p)).devices.version,initial);
    }
    await b.reload();
    await b.getByRole('heading',{name:'ChatGPT 账号簿'}).waitFor();
    await pull(b);
    assert.equal(await dialog(b).count(),0);
    await b.screenshot({path:join(dir,'announcement-entry.png'),animations:'disabled'});
    await click(b,'查看公告');
    await dialog(b).locator('.announcement-text').filter({hasText:'周五维护提醒'}).waitFor();
    await b.keyboard.press('Escape');
    await dialog(b).waitFor({state:'hidden'});
    await nav(b,'账号枢纽');
    await writeFile(note,'第二条公告');
    await post('A');
    const latest='第三条公告 · 最新';
    await writeFile(note,latest);
    await post('A');
    await b.evaluate(()=>window.dispatchEvent(new Event('online')));
    await dialog(b).locator('.announcement-text').filter({hasText:latest}).waitFor();
    await click(dialog(b),'知道了');
    await desk(b);
    await click(b,'查看公告');
    assert.equal(await dialog(b).locator('.announcement-text').textContent(),latest);
    assert.equal((await snap(b)).devices.version,initial);
    assert(!(await readFile(join(dir,'pair.sqlite'))).includes(Buffer.from(latest)));
    console.log('PASS: K8-only CLI, literal legacy text, local dismissal, single popup after reconnect');
    if((await snap(a)).devices.announcementEpoch==null){
      await writeFile(md,'# 测试\n\n**正文**');
      await assert.rejects(postMarkdown,err=>err.stderr.includes('0.3.0-dev.25'));
      assert.equal((await snap(b)).devices.announcement.text,latest);
      console.log('PASS: older server keeps latest text, Markdown requires upgrade');
      if(process.env.ACCOUNT_DESK_SMOKE_UPGRADE_SERVER){
        const originalId=(await snap(b)).devices.announcement.id;
        await click(dialog(b),'知道了');
        await stop(firstServer);
        await serve(config,resolve(process.env.ACCOUNT_DESK_SMOKE_UPGRADE_SERVER));
        await pull(b);
        assert.equal(await dialog(b).count(),0,'migration does not remind again');
        const migrated=(await snap(b)).devices;
        assert.equal(migrated.announcementEpoch,1);
        assert.equal(migrated.announcement.id,originalId);
        await click(b,'查看公告');
        await dialog(b).locator('.ann-row').waitFor();
        assert.equal(await dialog(b).locator('.announcement-text').textContent(),latest);
        await click(dialog(b),'知道了');
        await pull(a);
        await postMarkdown();
        await pull(b);
        await dialog(b).locator('.ann-rich strong').filter({hasText:'正文'}).waitFor();
        assert.equal(await dialog(b).locator('.ann-row').count(),2);
        assert.equal((await snap(b)).devices.version,initial);
        console.log('PASS: in-place upgrade keeps the last legacy item and read state, then appends Markdown without re-pairing');
      }
      break exercise;
    }
    const reader=p=>dialog(p).locator('.ann-reader');
    const rows=p=>dialog(p).locator('.ann-row');
    const byTitle=(p,title)=>rows(p).filter({hasText:title});
    const confirmVisible=async(p,title)=>reader(p).getByRole('heading',{name:title,exact:true}).waitFor();
    assert.equal(await rows(b).count(),3);
    assert.equal(await dialog(b).getByRole('button',{name:'发布公告'}).count(),0);
    await dialog(b).getByLabel('搜索公告').fill('第二条');
    assert.equal(await rows(b).count(),1);
    await byTitle(b,'第二条').click();
    assert.equal(await reader(b).locator('.announcement-text').textContent(),'第二条公告');
    await dialog(b).getByLabel('搜索公告').fill('');
    await click(dialog(b),'知道了');
    await pull(a);
    await dialog(a).locator('.announcement-text').filter({hasText:latest}).waitFor();
    const readOnly=async p=>{
      assert.equal(await dialog(p).getByRole('button',{name:/^(发布公告|修改|置顶|取消置顶|撤回|编辑公告|确认发布)$/}).count(),0);
      assert.equal(await dialog(p).locator('textarea,input[type=file],[contenteditable=true]').count(),0);
    };
    const bulletin=async(p,action)=>{
      const {devices,vaultGeneration}=await snap(p);
      return invoke(p,'bulletin',{device:devices.device,generation:vaultGeneration,action});
    };
    await readOnly(a);
    await click(dialog(a),'知道了');
    for(const p of [a,b]){
      const page=await bulletin(p,{kind:'list'});
      const id=page.latest;
      assert.equal(page.entries.length,3);
      for(const action of [
        {kind:'post',id:randomUUID(),document:{title:'不应发布',text:'test',images:[],icon:'tip'}},
        {kind:'upload',id:randomUUID(),data:'AA=='},
        {kind:'pin',id,pinned:true},
        {kind:'withdraw',id},
      ]){
        await assert.rejects(()=>bulletin(p,action),/unknown variant/);
      }
      assert.equal((await bulletin(p,{kind:'list'})).epoch,page.epoch);
    }
    const title='维护与同步指引';
    const source='## 设备安排\n\n请 **完成同步** 后再退出。\n\n> 如果邮箱不一致，请先核对本机和团队资料。';
    await writeFile(md,'# '+title+'\n\n'+source+'\n\n![核对邮箱](image:1)\n\n![提示](icon:tip) 请及时保存进度。');
    // Both authenticated parts reach the maximum size.
    const picture=Buffer.alloc(5*1024*1024);
    (await readFile('docs/screenshots/team-email-review.png')).copy(picture);
    const file=join(dir,'本机 邮箱.png');
    await writeFile(file,picture);
    const images=[file];
    await assert.rejects(()=>postMarkdown({images,device:'B'}),err=>err.stderr.includes('K8'));
    await assert.rejects(()=>postMarkdown(),err=>err.stderr.includes('--image'));
    await assert.rejects(()=>postMarkdown({images:[file,file]}),err=>err.stderr.includes('未被公告正文引用'));
    assert.match((await postMarkdown({images,apply:false})).stdout,/1 张图片/);
    assert.equal((await bulletin(a,{kind:'list'})).entries.length,3);
    assert.match((await postMarkdown({images})).stdout,/团队公告已发布/);
    for(const p of [a,b]){
      await pull(p);
      await confirmVisible(p,title);
      await readOnly(p);
      const image=reader(p).locator('.ann-picture img');
      await image.waitFor();
      await until(()=>image.evaluate(im=>im.complete&&im.naturalWidth>0),'inline image');
      assert.equal(await image.evaluate(im=>atob(im.src.split(',')[1]).length),picture.length);
      assert.equal(await reader(p).locator('.ann-rich strong').textContent(),'完成同步');
      assert.equal(await reader(p).locator('.ann-symbol').count(),1);
      assert.equal(await rows(p).count(),4);
      await p.screenshot({path:join(dir,p===a?'announcement-k8.png':'announcement-member.png'),animations:'disabled'});
      await dialog(p).locator('.ann-picture').click();
      await dialog(p).getByRole('group',{name:'图片预览'}).waitFor();
      await until(()=>dialog(p).locator('.ann-lightbox img').evaluate(im=>im.complete&&im.naturalWidth>0),'full image');
      await p.keyboard.press('Escape');
      await dialog(p).locator('.ann-lightbox').waitFor({state:'hidden'});
      await click(dialog(p),'知道了');
      await dialog(p).waitFor({state:'hidden'});
      const start=Date.now();
      await click(p,'查看公告');
      await confirmVisible(p,title);
      await image.waitFor();
      await until(()=>image.evaluate(im=>im.complete&&im.naturalWidth>0),'reopened image');
      console.log('PASS: reopened 5 MiB announcement on '+(p===a?'K8':'member')+' in '+(Date.now()-start)+' ms (loopback)');
      assert.equal(await image.evaluate(im=>atob(im.src.split(',')[1]).length),picture.length);
      await click(dialog(p),'知道了');
    }
    await writeFile(md,'# 周报\n\n**进度**\n\n|设备|状态|\n|---|---|\n|甲|完成|');
    await postMarkdown();
    await pull(b);
    await reader(b).locator('.ann-rich table').waitFor();
    assert.equal(await reader(b).locator('.ann-rich strong').textContent(),'进度');
    assert.equal((await snap(b)).devices.version,initial);
    for(const file of ['pair.sqlite','pair.sqlite-wal']){
      const bytes=await readFile(join(dir,file)).catch(()=>Buffer.alloc(0));
      assert(!bytes.includes(Buffer.from(title)));
      assert(!bytes.includes(Buffer.from('完成同步')));
    }
    console.log('PASS: both desktops read-only, write commands rejected, K8 CLI image preview and publication, history, zoom, Markdown table, unchanged book revision');
    break exercise;
  }
  if(issuesOnly){
    const local=second.accounts.find(r=>r.email==='second-atlas@example.com');
    const separate=second.accounts.find(r=>r.email==='second-lumen@example.com');
    await publish(a,['atlas@example.com','lumen@example.com','haven@example.com']);
    await pull(b);
    const before=await snap(b);
    const target=before.accounts.find(r=>r.email==='atlas@example.com');
    assert.equal(before.devices.accounts[target.id].conflictingLocal,local.id);
    const rejected=await command(b,'publish',{partial:true,versions:{[local.id]:before.accounts.find(r=>r.id===local.id).editVersion}});
    assert.equal(rejected.decisions[local.id],'identity');
    await click(b,'同步本地账号');
    await b.getByRole('button',{name:/^同步问题/}).click();
    const entry=email=>b.locator('.pr-case').filter({hasText:email});
    await click(b,'标识冲突 2');
    await b.screenshot({path:join(dir,'issues.png')});
    await click(entry(local.email),'按团队资料同步');
    await entry(local.email).waitFor({state:'detached'});
    const adopted=await snap(b);
    assert(!adopted.accounts.some(r=>r.id===local.id));
    assert(adopted.devices.personalCopies.some(r=>r.id===local.id&&r.team===target.id));
    assert.equal(adopted.accounts.find(r=>r.id===target.id).linkProfile,target.linkProfile);
    await click(entry(separate.email),'作为独立账号新增');
    await entry(separate.email).waitFor({state:'detached'});
    await click(b,'处理记录');
    await b.locator('.pr-receipt').getByText('独立新增',{exact:true}).waitFor();
    await click(b,'返回团队账号');
    await pull(a);
    await pull(b);
    const synced=await snap(a),current=await snap(b);
    assert(synced.accounts.some(r=>r.email===separate.email&&r.id!==separate.id));
    assert(synced.accounts.some(r=>r.email==='lumen@example.com'&&r.id===separate.id));
    assert.equal(current.accounts.find(r=>r.id===separate.id).linkProfile,separate.linkProfile);
    assert(!current.accounts.some(r=>r.id===local.id));
    await command(b,'detach');
    const restored=(await snap(b)).accounts;
    for(const row of [local,separate]){
      const saved=restored.find(r=>r.id===row.id);
      assert.equal(saved.email,row.email);
      assert.equal(saved.number,row.number);
      assert.equal(saved.linkProfile,row.linkProfile);
    }
    console.log('PASS: ID collision, use team record, independent publish, original identity and login restored');
    break exercise;
  }
  const secret=original.accounts[0];
  await assert.rejects(()=>command(a,'publish',{versions:{[secret.id]:'stale'}}));
  if(lostReplies){
    const rows=(await snap(a)).accounts.filter(r=>['atlas@example.com','haven@example.com'].includes(r.email));
    await lose(a,'publish',{versions:Object.fromEntries(rows.map(r=>[r.id,r.editVersion]))},'sync');
    await command(a,'sync');
    assert.equal((await snap(a)).accounts.length,original.accounts.length);
    console.log('PASS: create, join and first upload recovered from lost replies');
  }else await publish(a,['atlas@example.com','haven@example.com']);
  await pull(b);
  const before=await snap(b);
  assert.equal(before.accounts.length,second.accounts.length+2);
  assert.equal(Object.keys(before.devices.accounts).length,2);
  if(process.env.QA_PUBLISH_ONLY==='1'){
    const local=second.accounts.find(a=>a.email==='second-atlas@example.com');
    const peer=original.accounts.find(a=>a.email==='haven@example.com');
    const personal=second.accounts.find(a=>a.email===peer.email);
    await nav(b,'账号枢纽');
    await b.getByLabel('搜索账号',{exact:true}).fill(local.email);
    await b.locator('tr[data-row="'+local.id+'"] input[type=checkbox]').check();
    await click(b,'同步本地账号');
    assert.equal(await b.getByLabel('工作台搜索').inputValue(),local.email);
    await b.getByRole('button',{name:'同步所选 (1)',exact:true}).waitFor();
    await click(b,'重置');
    await b.getByRole('checkbox',{name:/选择同步 haven@/}).check();
    await b.getByLabel('同名处理').selectOption('local');
    await b.screenshot({path:join(dir,'publish.png')});
    await click(b,'同步并覆盖同名 (2)');
    await b.locator('.lp-report').waitFor();
    assert.equal(await b.locator('.lp-report').innerText(),'新增 1 个 · 合并 1 个');
    await b.getByText('已自动改号 1 个').waitFor();
    const result=await snap(b);
    const added=result.accounts.find(a=>a.id===local.id);
    assert.notEqual(added.number,local.number);
    assert.equal(result.devices.accounts[local.id].personalNumber,local.number);
    assert.equal(result.accounts.filter(a=>a.email===peer.email).length,1);
    await pull(a);
    const after=await snap(a);
    assert.equal(after.accounts.find(a=>a.id===local.id).number,added.number);
    assert.equal(after.accounts.find(a=>a.id===peer.id).notes,personal.notes);
    assert.equal(after.devices.accounts[peer.id].manager,after.devices.device);
    const other=result.accounts.filter(a=>a.email.startsWith('second-')&&a.id!==local.id);
    const latest=await command(b,'publish',{partial:true,versions:{[other[0].id]:'stale',[other[1].id]:other[1].editVersion}});
    assert(latest.accounts[other[1].id]&&!latest.accounts[other[0].id]);
    assert.equal(latest.decisions[other[0].id],'localChanged');
    assert.equal(latest.decisions[other[1].id],'published');
    await command(b,'withdraw',{account:local.id});
    assert.equal((await snap(b)).accounts.find(a=>a.id===local.id).number,local.number);
    console.log('PASS: hub selection and search, local overwrite with retained manager, automatic number and restore, stale row isolation');
    break exercise;
  }
  if(process.env.QA_QUEUE_ONLY==='1'){
    await desk(a);
    const start=await snap(a);
    const peer=before.devices.device;
    const rows=start.accounts.filter(row=>start.devices.accounts[row.id]);
    assert.equal(rows.length,2);
    const transfer=async row=>{
      await a.locator('.wb-target').filter({hasText:row.email}).click();
      await a.getByLabel('移交管理设备').selectOption(peer);
      await click(a,'移交管理');
      await click(a,'确认移交');
      await a.locator('.wb-dialog').waitFor({state:'hidden'});
    };
    pausePrepare=true;
    await transfer(rows[0]);
    await until(()=>!!resumePrepare,'first transfer waiting to upload');
    try{
      await transfer(rows[1]);
      await nav(a,'账号枢纽');
      assert.equal((await snap(a)).devices.version,start.devices.version);
    }finally{resumePrepare();}
    await until(async()=>{
      const state=(await snap(a)).devices;
      return rows.every(row=>state.accounts[row.id]?.manager===peer);
    },'both queued transfers confirmed');
    const result=(await snap(a)).devices;
    assert.equal(result.version,start.devices.version+2);
    await pull(b);
    const remote=(await snap(b)).devices;
    for(const {id} of rows){
      assert.equal(remote.accounts[id].manager,peer);
      assert.equal(remote.accounts[id].claim.history.filter(e=>e.kind==='transfer').length,1);
    }
    const account=rows[0].id;
    const expected=start.devices.accounts[account].transferStamp;
    assert(expected);
    // The old view must not overwrite the actual change of this same account.
    const decision={account,source:account,manager:'idle',version:start.devices.version,expected};
    await assert.rejects(()=>command(a,'resolve',{decision}),/归属与选择不一致/);
    const checked=(await snap(a)).devices;
    assert.equal(checked.accounts[account].manager,peer);
    assert.equal(checked.version,result.version);
    console.log('PASS: two transfers from one view, navigation, single writes, stale owner rejection');
    break exercise;
  }
  if(process.env.QA_LEAVE_ONLY==='1'){
    const peer=before.devices.device;
    const ids=Object.keys((await snap(a)).devices.accounts);
    for(const account of ids){
      const {version}=(await snap(a)).devices;
      const decision={account,source:account,manager:peer,version};
      await command(a,'resolve',{decision});
      // A stale confirmation must check the server without resending the transfer.
      const current=(await snap(a)).devices;
      await command(a,'resolve',{decision});
      await assert.rejects(()=>command(a,'resolve',{decision:{...decision,manager:'idle'}}),/归属与选择不一致/);
      const checked=(await snap(a)).devices;
      assert.equal(checked.accounts[account].manager,peer);
      assert.equal(checked.version,current.version);
    }
    await pull(b);
    await command(b,'detach');
    await pull(a);
    await pull(a);
    const {devices}=await snap(a);
    assert.equal(devices.devices.length,1);
    for(const id of ids){
      const entry=devices.accounts[id];
      assert.equal(entry.manager,'idle');
      assert.equal(entry.origin,devices.device);
      const returns=entry.claim.history.filter(e=>e.kind==='return');
      assert.equal(returns.length,1);
      assert.equal(returns[0].actor,peer);
      assert.equal(returns[0].target,'idle');
    }
    await nav(a,'账号枢纽');
    // The fixture restores detailed filters which can hide the released accounts.
    await a.locator('.detailed-filters summary').click();
    await click(a.getByRole('region',{name:'详细筛选',exact:true}),'恢复默认');
    await a.keyboard.press('Escape');
    await a.getByLabel('账号来源',{exact:true}).selectOption({label:'空闲'});
    await a.locator('tr[data-row="'+ids[0]+'"] .detail-col button').click();
    await click(a,'编辑账号');
    await a.getByLabel('筛选账号历史').selectOption('team');
    await a.locator('.history-panel li').filter({hasText:'离开团队'}).getByText(/→ 空闲/).waitFor();
    console.log('PASS: leaving releases both transferred accounts and records one return to idle per account');
    break exercise;
  }
  if (process.env.QA_LEGACY_CONFLICT_ONLY === '1') {
    const local = before.accounts.find(row => row.number === 'GPT-066');
    const peer = before.accounts.find(row => row.number === 'GPT-011');
    assert(local && peer && local.id !== peer.id && local.email === peer.email);
    assert(!before.devices.accounts[local.id] && before.devices.accounts[peer.id]);
    async function setTeamArchive(archived) {
      const owner = await snap(a);
      const target = owner.accounts.find(row=>row.id===peer.id);
      await invoke(a, 'set_account_archived', {
        id:target.id, team:true, editVersion:target.editVersion, archived,
        reason:archived ? '模拟归档' : null, vaultGeneration:owner.vaultGeneration,
      });
      await command(a,'sync');
      await command(b,'sync');
    }
    await setTeamArchive(true);
    const received = await snap(b);
    assert.equal(received.accounts.find(row=>row.id===peer.id).archiveReason,'模拟归档');
    assert.equal(received.accounts.find(row=>row.id===peer.id).teamArchived,true);
    assert.equal(received.accounts.find(row=>row.id===local.id).archivedAt,null);
    await b.reload();
    await b.getByRole('heading',{name:'ChatGPT 账号簿'}).waitFor();
    await nav(b,'账号枢纽');
    assert.equal(await b.locator('tr[data-row="'+peer.id+'"]').count(),0);
    await b.locator('tr[data-row="'+local.id+'"] .detail-col button').click();
    const note = b.getByRole('dialog',{name:'账号详情'}).getByRole('note').filter({hasText:'旧版同步'});
    await note.waitFor();
    assert.match(await note.innerText(), /GPT-011（团队已归档）/);
    const after = await snap(b);
    assert.deepEqual(after.accounts.map(row=>row.id).sort(),before.accounts.map(row=>row.id).sort());
    assert(!after.devices.accounts[local.id] && after.devices.accounts[peer.id]);
    console.log('PASS: local 066 identifies archived team 011 without changing membership or account IDs');
    const spare = after.accounts.find(row=>row.id !== local.id && !after.devices.accounts[row.id]);
    assert(spare && !local.linkProfile);
    const reuse = () => command(b,'localNumber',{account:spare.id,number:local.number});
    await assert.rejects(reuse, /已被占用|已被保留/);
    const deleted = await invoke(b,'remove_account',{id:local.id});
    assert.equal(deleted.warning,null);
    await command(b,'sync');
    await browsers.pop().close();
    await stop(children.pop());
    b=await start('B',true);
    await command(b,'sync');
    await reuse();
    await command(b,'sync');
    await command(a,'sync');
    const final = await snap(b);
    assert.equal(final.accounts.length, after.accounts.length - 1);
    assert(!final.accounts.some(row=>row.id===local.id));
    assert.equal(final.accounts.find(row=>row.id===spare.id).number, local.number);
    const archived = final.accounts.find(row=>row.id===peer.id);
    assert(archived.archivedAt && archived.number===peer.number);
    for (const current of [final,await snap(a)]) {
      assert.deepEqual(Object.keys(current.devices.accounts).sort(), Object.keys(before.devices.accounts).sort());
      assert.equal(current.accounts.find(row=>row.id===peer.id).number,peer.number);
    }
    await setTeamArchive(false);
    const restored = (await snap(b)).accounts.find(row=>row.id===peer.id);
    assert.equal(restored.archivedAt,null);
    assert.equal(restored.archiveReason,null);
    console.log('PASS: local number reuse and team archive / restore across devices');
    break exercise;
  }
  if(process.env.QA_RENAME_ONLY==='1'){
    const state=(await snap(a)).devices;
    const target=before.devices.device;
    const get=(space,id)=>space.devices.find(d=>d.id===id);
    const old=get(state,target);
    assert(state.primary&&state.canRenameDevices&&!old.primary&&!before.devices.canRenameDevices);
    await assert.rejects(()=>command(b,'renameDevice',{id:state.device,expected:get(state,state.device).name,name:'新名称'}),/仅 K8/);
    await desk(a);
    await machine(a,old.name).click();
    await click(a,'修改设备名');
    const dialog=a.getByRole('dialog',{name:'修改设备名称'});
    const field=dialog.getByLabel('设备名称',{exact:true});
    await field.fill(get(state,state.device).name);
    assert(await dialog.getByRole('button',{name:'保存名称'}).isDisabled());
    await field.fill('办公电脑');
    await click(dialog,'保存名称');
    await until(async()=>get((await snap(a)).devices,target)?.name==='办公电脑','K8 rename acknowledgement');
    await command(b,'heartbeat');
    const peer=(await snap(b)).devices;
    const renamed=get(peer,target);
    assert.equal(renamed.name,'办公电脑');
    for(const key of ['id','badge','primary','end','external','suspended','color'])assert.equal(renamed[key],old[key]);
    assert.equal(get(peer,state.device).name,get(state,state.device).name);
    assert.equal(peer.version,before.devices.version);
    assert.deepEqual(Object.keys(peer.accounts).sort(),Object.keys(before.devices.accounts).sort());
    await command(b,'rename',{name:'自己改名'});
    await assert.rejects(()=>command(a,'renameDevice',{id:target,expected:'办公电脑',name:'旧页面'}),/改名|变化/);
    await command(a,'sync');
    assert.equal(get((await snap(a)).devices,target).name,'自己改名');
    await command(a,'access',{id:target,primary:true,end:null});
    await assert.rejects(()=>command(a,'renameDevice',{id:target,expected:'自己改名',name:'同级'}),/变化|权限/);
    console.log('PASS: K8 rename by ID, peer heartbeat, stable membership, stale name and peer K8 rejection');
    break exercise;
  }
  if(process.env.QA_REBIND_ONLY==='1'){
    const id=original.accounts.find(r=>r.email==='atlas@example.com').id;
    const row=state=>state.accounts.find(r=>r.id===id);
    const team='atlas-team@example.com', local='atlas-local@example.com';
    // Both edits start from one shared revision, before either device uploads.
    for(const [page,email] of [[a,team],[b,local]]){
      const state=await snap(page);
      await invoke(page,'record_rebind',{id,email,editVersion:row(state).editVersion,vaultGeneration:state.vaultGeneration});
    }
    await command(a,'sync');
    await command(b,'sync');
    const pending=row(await snap(b));
    assert.equal(pending.email,local);
    assert.equal(pending.pendingEmail,team);
    assert.equal(pending.deviceName,'书房电脑');
    assert.equal(pending.archiveScope,'readOnly');
    assert(pending.numberLocked&&pending.deleteLocked);
    assert.equal(pending.canKeepEmail,true);
    await b.reload();
    await b.getByRole('heading',{name:'ChatGPT 账号簿'}).waitFor();
    await openTeamAccount(b,id);
    const teamLabel=b.locator('tr[data-row="'+id+'"] .account-number.team-number');
    assert.match(await teamLabel.textContent(),/书房电脑/);
    const panel=b.getByRole('region',{name:'换绑核对'});
    const detail=b.getByRole('dialog',{name:'账号详情'});
    assert(await detail.getByRole('button',{name:'换绑',exact:true}).isDisabled());
    await detail.getByText('请先核对本机和团队邮箱，再归档或恢复。').waitFor();
    await click(panel,'采用团队资料');
    await click(panel,'返回');
    await click(panel,'保留本机邮箱');
    await click(panel,'确认保留并同步');
    await panel.waitFor({state:'hidden'});
    const saved=row(await snap(b));
    assert.equal(saved.email,local);
    assert(!saved.pendingEmail);
    await command(a,'sync');
    const peer=row(await snap(a));
    assert.equal(peer.pendingEmail||peer.email,local);
    console.log('PASS: concurrent rebinds, persisted review, back and keep local email after server confirmation');
    break exercise;
  }
  if(process.env.QA_CONFLICT_ONLY==='1'){
    const id=original.accounts.find(r=>r.email==='atlas@example.com').id;
    const initial=await Promise.all([snap(a),snap(b)]);
    const ids=state=>state.accounts.map(r=>r.id).sort();
    async function changeNote(page,note){
      await openTeamAccount(page,id);
      await click(page,'编辑账号');
      const modal=page.getByRole('dialog',{name:'编辑账号'});
      await modal.getByLabel('备注',{exact:true}).fill(note);
      await click(modal,'保存账号');
      await modal.waitFor({state:'hidden'});
      assert.equal((await snap(page)).accounts.find(r=>r.id===id).notes,note);
    }
    await changeNote(a,'QA note A');
    await changeNote(b,'QA note B');
    await command(a,'sync');
    await command(b,'sync');
    await command(a,'sync');
    await command(b,'sync');
    for(const [index,page] of [a,b].entries()){
      const state=await snap(page);
      assert.deepEqual(ids(state),ids(initial[index]));
      assert.equal(state.accounts.find(r=>r.id===id).notes,'QA note B');
      const alt=state.devices.accounts[id].alternative;
      if(page===b)assert.equal(alt.notes,'QA note A');
      else assert.equal(alt,null);
    }
    await b.reload();
    await b.getByRole('heading',{name:'ChatGPT 账号簿'}).waitFor();
    await desk(b);
    await b.locator('.wb-target').filter({hasText:'atlas@example.com'}).click();
    await b.getByText('查看最近一次同步冲突的另一版资料').click();
    await b.locator('.wb-profile details').getByText('QA note A',{exact:false}).waitFor();
    console.log('PASS: concurrent notes, no extra identities on either device, local-only team conflict details after resync');
    break exercise;
  }
  if(process.env.QA_DISTRIBUTION_ONLY==='1'){
    const id=original.accounts.find(r=>r.email==='atlas@example.com').id;
    await command(a,'access',{id:before.devices.device,external:true,end:Math.floor(Date.now()/1000)+3600});
    await command(b,'heartbeat');
    assert.equal((await snap(b)).accounts.length,second.accounts.length);
    await checkDistribution(a,b,id,'atlas@example.com','随身电脑');
    await command(a,'access',{id:before.devices.device,external:false,end:Math.floor(Date.now()/1000)+3600});
    await pull(b);
    const k6=(await snap(b)).devices;
    assert(k6.end&&!k6.external);
    assert.equal(Object.keys(k6.accounts).length,2);
    await command(a,'access',{id:before.devices.device,end:null});
    await pull(b);
    assert.equal(Object.keys((await snap(b)).devices.accounts).length,2);
    assert.equal((await snap(b)).accounts.length,second.accounts.length+2);
    console.log('PASS: promotion reloads the complete book at unchanged version');
    const c=await start('C');
    await desk(a);
    await click(a,'配对新设备');
    await a.locator('.wb-options button').filter({hasText:'K2'}).click();
    await click(a,'生成配对码');
    const guestCode=await a.getByLabel('配对码',{exact:true}).inputValue();
    await click(a.locator('.wb-dialog'),'关闭');
    await enroll(c,'临时电脑',guestCode,true);
    const joined=(await snap(c)).devices;
    assert.equal(joined.external,true);
    assert.deepEqual(joined.accounts,{});
    await pull(b);
    await machine(b,'临时电脑').click();
    await b.getByRole('button',{name:/^分发账号/}).click();
    const panel=b.locator('.wb-dialog');
    for(const email of ['atlas@example.com','haven@example.com']){
      await panel.getByLabel('搜索分发账号').fill(email);
      await panel.getByRole('checkbox').check();
    }
    await click(panel,'核对分发');
    await click(panel,'确认保存');
    await panel.waitFor({state:'hidden'});
    await b.locator('.sync-pending').waitFor({state:'hidden'});
    await command(a,'heartbeat');
    assert.equal((await snap(a)).devices.grants[joined.device].length,2);
    await command(a,'access',{id:joined.device,external:true,end:Math.floor(Date.now()/1000)+7200});
    await command(c,'heartbeat');
    await command(c,'heartbeat');
    assert.equal(Object.keys((await snap(c)).devices.accounts).length,2);
    // Put only synthetic identity data in C's isolated CODEX_HOME. Never
    // start or stop the real Codex desktop from this multi-device smoke.
    const full=await snap(c);
    const active=full.accounts.find(r=>r.email==='haven@example.com');
    const remaining=full.accounts.find(r=>r.email==='atlas@example.com');
    assert(active&&remaining);
    const jwt=claims=>'fixture.'+Buffer.from(JSON.stringify(claims)).toString('base64url')+'.mock';
    const desktopAuth=join(dir,'C','default-codex','auth.json');
    const session=space=>JSON.stringify({auth_mode:'chatgpt',tokens:{account_id:space,
      id_token:jwt({email:active.email}),access_token:jwt({'https://api.openai.com/auth':{chatgpt_user_id:'user-haven',chatgpt_account_id:space}})}});
    await writeFile(desktopAuth,session('qa-space-b'));
    const preview=()=>invoke(c,'desktop_authorization',{id:remaining.id});
    assert.equal((await preview()).outgoing.number,active.number);
    await command(b,'heartbeat');
    const prior=(await snap(b)).devices;
    await command(b,'distribute',{id:joined.device,expected:prior.grants[joined.device],accounts:[id],version:prior.version});
    await command(c,'heartbeat');
    const partial=await snap(c);
    assert.deepEqual(Object.keys(partial.devices.accounts),[remaining.id]);
    assert(!partial.accounts.some(r=>r.id===active.id));
    assert(partial.accounts.some(r=>r.email==='k2-haven@example.com'));
    const source=(await preview()).outgoing;
    assert.equal(source.withdrawn,true);
    assert(!source.issue);
    await writeFile(desktopAuth,session('wrong-workspace'));
    assert((await preview()).outgoing.issue);
    await writeFile(desktopAuth,session('qa-space-b'));
    assert.equal((await preview()).outgoing.withdrawn,true);
    await assert.rejects(()=>invoke(c,'quick_desktop',{request:{action:'switch',id:active.id,attempt:randomUUID(),
      editVersion:active.editVersion,vaultGeneration:partial.vaultGeneration,automatic:false,waitForIdle:false}}),/已不存在/);
    console.log('PASS: partial revocation, switch-out preview, workspace mismatch and stale target denial');
    await command(b,'suspend',{id:joined.device,suspended:true});
    await assert.rejects(()=>command(c,'heartbeat'),/冻结/);
    const admin=(await snap(b)).devices;
    await command(b,'distribute',{id:joined.device,expected:admin.grants[joined.device],accounts:[],version:admin.version});
    await command(a,'heartbeat');
    assert.deepEqual((await snap(a)).devices.grants[joined.device]??[],[]);
    await command(b,'suspend',{id:joined.device,suspended:false});
    await command(c,'sync');
    assert.deepEqual((await snap(c)).devices.accounts,{});
    assert(!(await snap(c)).accounts.some(r=>r.id===remaining.id||r.id===active.id));
    assert((await snap(c)).accounts.some(r=>r.email==='k2-atlas@example.com'));
    console.log('PASS: new K2 joins empty, K7 multi-select, cached heartbeat, revocation while suspended');
    break exercise;
  }
  if(stabilityOnly){
    const id=original.accounts.find(r=>r.email==='atlas@example.com').id;
    const row=async p=>(await snap(p)).accounts.find(r=>r.id===id);
    await openTeamAccount(a,id);
    async function edit(note){
      await click(a,'编辑账号');
      const modal=a.getByRole('dialog',{name:'编辑账号'});
      await modal.getByLabel('备注',{exact:true}).fill(note);
      await click(modal,'保存账号');
      await modal.waitFor({state:'hidden'});
      assert.equal((await row(a)).notes,note);
    }
    transfers.length=0;
    await edit('first draft');
    await edit('coalesced draft');
    const savedAt=Date.now();
    await until(()=>transfers.some(t=>t.delta||t.snapshot),'automatic shared edit upload');
    assert(Date.now()-savedAt<6000,'background upload should not require a 30s wait');
    await command(b,'sync');
    assert.equal((await row(b)).notes,'coalesced draft');
    assert.equal(transfers.filter(t=>t.delta||t.snapshot).length,1);
    console.log('PASS: two edits sent as one automatic upload after the quiet period');
    unavailable=true;
    await edit('saved offline');
    await a.evaluate(()=>window.dispatchEvent(new Event('online')));
    await until(()=>failedPulls>=2,'interrupted background pull and retry');
    await sleep(1000);
    assert.equal(await a.locator('.device-alert').count(),0);
    assert.equal((await row(a)).notes,'saved offline');
    await stop(aProcess);
    const reopened=await start('A',true);
    assert.equal((await row(reopened)).notes,'saved offline');
    await until(()=>failedPulls>=4,'restart while service is offline');
    await sleep(1000);
    unavailable=false;
    await reopened.evaluate(()=>window.dispatchEvent(new Event('online')));
    await until(async()=>{await command(b,'sync');return (await row(b)).notes==='saved offline';},'reconnect reconciles offline edits');
    console.log('PASS: local edit survives outage, restart, and reconnect');
    const end=Math.floor(Date.now()/1000)+600;
    await command(reopened,'access',{id:before.devices.device,primary:false,end});
    await command(b,'heartbeat');
    assert.equal((await snap(b)).devices.end,end);
    await command(reopened,'suspend',{id:before.devices.device,suspended:true});
    // Simulate an unresponsive data request while the independent heartbeat
    // discovers the suspension. It must not wait out the 180-second timeout.
    holdNext=true;
    const slow=command(b,'sync').then(()=>false,()=>true);
    await until(()=>release,'stalled pull');
    const timeout=setTimeout(()=>release(),10000);
    const started=Date.now();
    try{
      await assert.rejects(()=>command(b,'heartbeat'),/冻结/);
      assert(await slow);
      assert(Date.now()-started<10000,'suspension interrupts stalled sync');
    }finally{clearTimeout(timeout);release();}
    assert((await snap(b)).devices.suspended);
    await command(reopened,'suspend',{id:before.devices.device,suspended:false});
    assert((await command(b,'heartbeat')).resume);
    await command(b,'sync');
    assert.equal((await row(b)).notes,'saved offline');
    console.log('PASS: heartbeat freezes team access and detects restoration');
    break exercise;
  }
  if(deltaOnly){
    const id=original.accounts.find(r=>r.email==='atlas@example.com').id;
    const initial=Math.max(...transfers.map(t=>t.snapshot??0));
    assert(initial>40,'non-empty baseline snapshot');
    const other=original.accounts.find(r=>r.email==='haven@example.com').id;
    await openTeamAccount(a,id);
    await click(a,'编辑账号');
    const modal=a.getByRole('dialog',{name:'编辑账号'});
    await modal.getByLabel('备注',{exact:true}).fill('concurrent edit A');
    await click(modal,'保存账号');
    await modal.waitFor({state:'hidden'});
    transfers.length=0;
    pausePrepare=true;
    const pending=command(a,'sync');
    await until(()=>!!resumePrepare,'first client preparing its write');
    try{
      await command(b,'renumber',{account:other,number:'GPT-917'});
    }finally{resumePrepare();}
    await pending;
    await command(b,'sync');
    const merged=await Promise.all([snap(a),snap(b)]);
    for(const state of merged){
      assert.equal(state.accounts.find(r=>r.id===id).notes,'concurrent edit A');
      assert.equal(state.accounts.find(r=>r.id===other).number,'GPT-917');
    }
    assert.equal(merged[0].devices.version,merged[1].devices.version);
    assert.equal(staleTurns,1);
    assert.equal(conflictReplies,0);
    assert.equal(transfers.filter(t=>t.delta).length,2);
    assert(!transfers.some(t=>t.snapshot||t.download));
    console.log('PASS: concurrent edits converged with two deltas, one preflight rebase and no 409');
    if(!process.env.ACCOUNT_DESK_SMOKE_PEER && !process.env.ACCOUNT_DESK_SMOKE_SERVER){
      // A K8 invitation must compact existing rows. Let B commit another
      // delta while A is waiting for its turn to write that snapshot.
      transfers.length=0;
      const issued=issuedInvitations, missed=staleTurns;
      resumePrepare=undefined;
      pausePrepare=true;
      const pairing=command(a,'pair',{primary:true,end:null});
      await until(()=>!!resumePrepare,'pairing preflight');
      try{
        await command(b,'renumber',{account:other,number:'GPT-916'});
      }finally{resumePrepare();}
      assert.equal((await pairing).code.length,43);
      assert.equal(staleTurns,missed+1);
      assert.equal(issuedInvitations,issued+1);
      assert.equal(transfers.filter(t=>t.snapshot).length,1);
      assert(transfers.some(t=>t.queued&&t.received===1&&!t.download));
      await command(a,'cancel');
      await command(b,'sync');
      for(const book of await Promise.all([snap(a),snap(b)])){
        assert.equal(book.accounts.find(r=>r.id===other).number,'GPT-916');
      }
      console.log('PASS: K8 pairing recovered after a competing write, one snapshot and one invitation');
      assert.equal((await command(b,'heartbeat')).changed,false,'unchanged claims digest');
      unavailable=true;
      try{
        for(const quiet of [true,true,false]){
          const missed=await command(b,'heartbeat');
          assert.equal(missed.kind,'network');
          assert.equal(missed.quiet,quiet);
        }
      }finally{unavailable=false;}
      assert.equal((await command(b,'heartbeat')).changed,false);
      console.log('PASS: quiet retries for two missed heartbeats, third warns, connection recovers');
    }
    transfers.length=0;
    const beforeEdit=await snap(b);
    await command(a,'renumber',{account:id,number:'GPT-918'});
    const pulse=await command(b,'heartbeat');
    const afterPulse=await snap(b);
    assert(pulse.cursor[0]>beforeEdit.devices.version);
    if(!process.env.ACCOUNT_DESK_SMOKE_PEER)assert.equal(pulse.changed,true);
    if(!process.env.ACCOUNT_DESK_SMOKE_PEER && !process.env.ACCOUNT_DESK_SMOKE_SERVER){
      const heartbeat=transfers.find(t=>t.compact&&t.version===pulse.cursor[0]);
      assert(heartbeat&&!heartbeat.registry&&!heartbeat.claims&&!heartbeat.download&&heartbeat.received===undefined);
    }
    assert.equal(afterPulse.devices.version,beforeEdit.devices.version);
    assert.equal(afterPulse.accounts.find(r=>r.id===id).number,beforeEdit.accounts.find(r=>r.id===id).number);
    await command(b,'sync');
    assert.equal((await snap(b)).accounts.find(r=>r.id===id).number,'GPT-918');
    const edit=transfers.find(t=>t.delta);
    assert(edit&&transfers.some(t=>t.received===1&&!t.download));
    await lose(a,'withdraw',{account:id},'sync');
    await command(a,'sync');
    await command(b,'sync');
    assert(!(await snap(b)).devices.accounts[id]);
    assert.equal((await snap(a)).devices.version,(await snap(b)).devices.version);
    assert.equal(transfers.filter(t=>t.delta).length,2);
    assert(!transfers.some(t=>t.snapshot||t.download));
    console.log('PASS: encrypted edit, withdrawal, lost acknowledgement, no snapshot replay', {
      initial, edit:edit.delta, withdrawal:transfers.filter(t=>t.delta)[1].delta
    });
    transfers.length=0;
    await command(a,'pair',{primary:false,end:null});
    assert.equal(transfers.filter(t=>t.snapshot).length,1);
    await command(a,'cancel');
    await command(b,'sync');
    assert(!(await snap(b)).devices.accounts[id]);
    assert.equal((await snap(a)).devices.version,(await snap(b)).devices.version);
    console.log('PASS: issuing a new invitation checkpoints the withdrawal before pairing');
    if(!process.env.ACCOUNT_DESK_SMOKE_PEER && !process.env.ACCOUNT_DESK_SMOKE_SERVER){
      // A one-row book is smaller than a patch. Exercise a new snapshot
      // first, then a two-row book where a retry only needs the last delta.
      for(const [name,first,last] of [['atlas','GPT-919','GPT-920'],['lumen','GPT-921','GPT-922']]){
        const local=(await snap(b)).accounts.find(row=>row.email==='second-'+name+'@example.com');
        const baseline=await command(a,'renumber',{account:other,number:first});
        transfers.length=0;
        const missed=staleTurns;
        resumePrepare=undefined;
        pausePrepare=true;
        const publishing=command(b,'publish',{partial:true,versions:{[local.id]:local.editVersion}});
        await until(()=>!!resumePrepare,'publish preflight');
        try{
          await command(a,'renumber',{account:other,number:last});
        }finally{resumePrepare();}
        const published=await publishing;
        assert.equal(published.decisions[local.id],'published');
        assert.equal(staleTurns,missed+1);
        assert.equal(transfers.filter(t=>t.delta||t.snapshot).length,2,'one renumber and one publication');
        const resumed=transfers.find(t=>t.queued&&t.known===baseline.version);
        assert(resumed,JSON.stringify({baseline:baseline.version,transfers}));
        if(name==='atlas')assert(resumed.download&&resumed.received===0);
        else assert(resumed.received===1&&!resumed.download);
        await command(a,'sync');
        for(const book of await Promise.all([snap(a),snap(b)])){
          assert.equal(book.accounts.find(row=>row.id===other).number,last);
          assert.equal(book.accounts.filter(row=>row.email===local.email&&book.devices.accounts[row.id]).length,1);
        }
      }
      console.log('PASS: one publication per selection despite competing edits, both checkpoint and delta recovery');
    }
    break exercise;
  }
  assert.equal(before.accounts.filter(r=>r.email==='haven@example.com').length,2);
  assert.equal(await b.locator('.wb-inbox').count(),0);
  assert.equal(await b.locator('.wb-group').count(),0);
  const email='haven@example.com',mine=second.accounts.find(r=>r.email===email).id,first=original.accounts.find(r=>r.email===email).id;
  await assert.rejects(()=>command(b,'publish',{versions:{[mine]:before.accounts.find(r=>r.id===mine).editVersion}}),/同名/);
  if(process.env.QA_MONITOR_ONLY==='1') {
    assert.equal(before.devices.monitorLeases,true);
    const first=original.accounts.find(r=>r.email==='atlas@example.com').id;
    // Just a synthetic presence marker. No login or user account is opened.
    for(const name of ['A','B']){
      const folder=join(dir,name,'desktop-local');
      await mkdir(folder,{recursive:true});
      await writeFile(join(folder,first+'.dpapi'),'mock-indicator-only');
    }
    const account=async p=>(await snap(p)).accounts.find(r=>r.id===first);
    await Promise.all([command(a,'heartbeat'),command(b,'heartbeat')]);
    for(const p of [a,b])assert(!((await account(p)).monitor?.mine));
    console.log('PASS: saved authorization alone cannot acquire a quota lease');
    await verifyDesktop(a,'A',first);
    await verifyDesktop(b,'B',first);
    await Promise.all([command(a,'heartbeat'),command(b,'heartbeat')]);
    await Promise.all([command(a,'heartbeat'),command(b,'heartbeat')]);
    const current=await Promise.all([account(a),account(b)]);
    assert.equal(current.filter(r=>r.monitor.mine).length,1);
    assert.equal(current[0].monitor.device,current[1].monitor.device);
    assert(current[0].monitor.until>Date.now()/1000);
    const [owner,peer]=current[0].monitor.mine?[a,b]:[b,a];
    const ctx=await snap(peer);
    const target=await account(peer);
    for(const cmd of ['refresh_saved_desktop','refresh_subscription']){
      await assert.rejects(()=>invoke(peer,cmd,{automatic:true,id:first,editVersion:target.editVersion,
        vaultGeneration:ctx.vaultGeneration}),/监控分配已变化/);
    }
    console.log('PASS: simultaneous offers from two clients, single grant, peer blocks quota and subscription dispatch');
    // Both clients have isolated CODEX_HOME directories. Only the local policy changes.
    const setIdentity = async (p,enabled) => invoke(p,'set_main_identity',{
      id:first, vaultGeneration:(await snap(p)).vaultGeneration, enabled,
    });
    await setIdentity(owner,true);
    const routeArgs = {id:first,vaultGeneration:(await snap(owner)).vaultGeneration};
    const missing = await account(owner);
    assert.equal(missing.requiresFixedEgress,true);
    assert.equal(missing.hasFixedEgress,false);
    for(const cmd of ['refresh_saved_desktop','refresh_subscription']){
      await assert.rejects(()=>invoke(owner,cmd,{...routeArgs,automatic:false,editVersion:missing.editVersion}),/固定出口/);
    }
    await command(owner,'heartbeat');
    await command(peer,'heartbeat');
    assert.equal((await account(peer)).monitor.mine,true);
    assert.equal((await account(peer)).requiresFixedEgress,false);
    assert.equal((await account(owner)).monitor.mine,false);
    await invoke(owner,'set_account_egress',{...routeArgs,url:'http://127.0.0.1:18101'});
    assert.equal((await account(owner)).hasFixedEgress,true);
    await setIdentity(peer,true);
    await command(peer,'heartbeat');
    await command(owner,'heartbeat');
    assert.equal((await account(owner)).monitor.mine,true);
    assert.equal((await account(peer)).hasFixedEgress,false);
    await setIdentity(peer,false);
    await setIdentity(owner,false);
    await invoke(owner,'set_account_egress',{...routeArgs,url:''});
    await command(peer,'heartbeat');
    console.log('PASS: missing route blocks manual reads and transfers monitoring, local route restores eligibility');
    await invoke(owner,'save_settings',{settings:{...(await snap(owner)).settings,desktopMonitor:false}});
    await command(owner,'heartbeat');
    await command(peer,'heartbeat');
    assert.equal((await account(peer)).monitor.mine,true);
    assert.equal((await account(owner)).monitor.mine,false);
    console.log('PASS: disabling monitoring transfers the grant to the other client');
    await nav(peer,'设置');
    const section=peer.locator('#pref-1');
    await section.scrollIntoViewIfNeeded();
    assert(await section.getByRole('checkbox',{name:/团队协同监控/}).isChecked());
    assert(await section.getByRole('checkbox',{name:/智能调整监控频率/}).isChecked());
    await section.screenshot({path:join(dir,'monitor-settings.png'),animations:'disabled'});
    console.log('PASS: monitoring preferences enabled on a paired client');
    await invoke(owner,'save_settings',{settings:{...(await snap(owner)).settings,desktopMonitor:true}});
    await command(owner,'heartbeat');
    assert.equal((await account(owner)).monitor.mine,false);
    await invoke(peer,'lock');
    await until(async()=>{
      await command(owner,'heartbeat');
      return (await account(owner)).monitor.mine;
    },'release on lock');
    console.log('PASS: locking a client releases the grant before lease expiry');
    break exercise;
  }
  assert.equal(before.devices.deviceRolesV2,true);
  assert.equal(before.devices.accounts[first].canManage,true);
  const originalNumber=before.accounts.find(r=>r.id===first).number;
  await command(b,'renumber',{account:first,number:'GPT-918'});
  await pull(a);
  const editedByK7=await snap(a);
  assert.equal(editedByK7.accounts.find(r=>r.id===first).number,'GPT-918');
  assert.equal(editedByK7.devices.accounts[first].manager,editedByK7.devices.device);
  await command(b,'renumber',{account:first,number:originalNumber});
  await publish(b,[email],true);
  await b.locator('.wb-group').filter({hasText:'haven@example.com'}).waitFor();
  assert.deepEqual(await b.locator('.wb-modes button').allTextContents(),['设备工作台','服务器连接']);
  await b.screenshot({path:join(dir,'inline-claim.png')});
  assert.equal((await snap(b)).devices.accounts[first].localClaim,true);
  assert.equal(await b.getByRole('button',{name:'提交审批'}).count(),0);
  await click(b,'取消本机认领');
  await b.locator('.wb-inbox').waitFor({state:'detached'});
  assert(!(await snap(b)).devices.accounts[first].candidate);
  await publish(b,[email],true);
  await browsers.pop().close();
  await stop(children.pop());
  b=await start('B',true);
  await pull(b);
  await click(b,'处理同名账号');
  assert.equal((await snap(b)).devices.accounts[first].localClaim,true);
  await pull(a);
  const held=await snap(a);
  assert.equal(held.devices.accounts[first].canManage,true);
  assert.deepEqual(held.devices.accounts[first].claim.pending,[]);
  assert(!held.devices.accounts[first].claim.history.some(e=>e.kind==='request'));
  assert.equal(await a.locator('.wb-inbox').count(),0);
  assert.equal(Object.keys(held.devices.accounts).length,2);
  assert.equal(held.accounts.filter(r=>r.email===email).length,1);
  assert.equal((await snap(b)).accounts.filter(r=>r.email===email).length,2);
  assert(!held.accounts.find(r=>r.id===first).hasPassword);
  assert(held.accounts.find(r=>r.id===first).notes!==second.accounts.find(r=>r.id===mine).notes);
  assert.equal(await b.getByText(/密码不同/).count(),1);
  assert.equal(await b.getByRole('button',{name:'改编号'}).count(),0);
  await b.getByRole('radio').last().check();
  await click(b,'确认合并');
  await until(async()=> (await snap(b)).accounts.filter(r=>r.email===email).length===1,'single team account');
  await pull(a);await pull(b);
  await b.locator('.wb-inbox').waitFor({state:'detached'});
  await a.locator('.wb-inbox').waitFor({state:'detached'});
  const result=await snap(b);
  assert.equal(result.devices.accounts[mine].claim.history.some(e=>e.kind==='request'),legacyClaims);
  assert.equal(result.devices.accounts[mine].manager,result.devices.device);
  assert.equal(result.devices.accounts[mine].origin,held.devices.device);
  assert.equal(result.accounts.find(r=>r.id===mine).number,original.accounts.find(r=>r.id===first).number);
  assert.equal((await snap(a)).devices.accounts[first].manager,result.devices.device);
  assert((await snap(a)).accounts.find(r=>r.id===first).hasPassword);
  assert.equal((await snap(a)).accounts.find(r=>r.id===first).notes,second.accounts.find(r=>r.id===mine).notes);
  await a.screenshot({path:join(dir,'workbench.png')});
  await b.locator('.wb-target').filter({hasText:email}).click();
  await click(b,'只看认领与移交');
  await b.getByText(/完成认领/).first().waitFor();
  assert.equal(await b.locator('.wb-target .fingerprint-indicator,.wb-target .wb-tags,.wb-target .wb-note').count(),0);
  assert.match(await machine(b,'空闲归属').locator('small').innerText(),/^\d+ 个账号$/);
  await b.screenshot({path:join(dir,'account-history.png')});
  console.log('PASS: duplicate blocked before upload, K7 claims once, first source retained, timeline and per-device IDs');
  const personal=original.accounts.find(r=>r.email==='lumen@example.com');
  await publish(a,[personal.email]);
  await pull(b);
  assert((await snap(b)).devices.accounts[personal.id]);
  await desk(a);
  await a.locator('.wb-target').filter({hasText:personal.email}).click();
  await click(a,'从团队移除');
  await click(a,'确认从团队移除');
  await a.locator('.wb-dialog').waitFor({state:'hidden'});
  await pull(b);
  await pull(a);
  const av=await snap(a),bv=await snap(b);
  assert.equal(av.accounts.find(r=>r.id===personal.id).number,personal.number);
  assert(!av.devices.accounts[personal.id]);
  assert(av.devices.primary&&!bv.devices.primary);
  assert.equal(av.devices.devices.length,2);
  assert.equal(Object.keys(av.devices.accounts).length,2);
  assert.equal(new Set(av.accounts.filter(r=>r.deviceName).map(r=>r.number)).size,2);
  assert.deepEqual(av.accounts.filter(r=>r.deviceName).map(r=>r.email).sort(),bv.accounts.filter(r=>r.deviceName).map(r=>r.email).sort());
  assert.equal(bv.accounts.length,second.accounts.length+1);
  assert.equal(av.accounts.length,original.accounts.length);
  assert(!JSON.stringify(av.devices).includes(code));
  assert(!av.accounts.some(a=>a.email==='second-atlas@example.com'));
  assert(!bv.accounts.some(a=>a.email==='lumen@example.com'));
  console.log('PASS: pairing uploads nothing, stale selection blocked, only checked records transfer, private duplicate cannot trigger a claim');
  const imported=bv.accounts.find(r=>r.id===original.accounts[0].id);
  assert(imported.hasPassword&&imported.hasTotp&&!imported.linkProfile&&!imported.observed);
  assert.equal(imported.deviceName,'书房电脑');
  assert(!('password' in imported||'totp' in imported));
  assert(av.accounts.find(r=>r.id===imported.id).linkProfile);
  await desk(b);
  assert.equal(await b.getByRole('button',{name:'配对新设备'}).count(),0);
  assert.equal(await b.getByRole('button',{name:'管理权限'}).count(),0);
  await machine(b,'本机').click();
  await click(b,'本机资料');
  const rename=b.getByLabel('设备名称',{exact:true});
  await rename.fill('出差电脑A');
  assert(await b.getByRole('button',{name:'保存资料'}).isDisabled());
  await assert.rejects(()=>command(b,'rename',{name:'出差电脑A'}),/12 个 UTF-8 字节/);
  await rename.fill('出差电脑');
  assert(await b.getByRole('button',{name:'保存资料'}).isEnabled());
  console.log('PASS: desktop enforces 12 UTF-8 bytes when creating, pairing and renaming');
  const swatch=b.locator('.wb-color-swatch[aria-pressed="false"]').nth(2);
  const colorOf=locator=>locator.evaluate(node=>getComputedStyle(node).getPropertyValue('--number-color').trim());
  const chosen=(await swatch.getAttribute('aria-label')).split(' ').at(-1).toLowerCase();
  await swatch.click();
  const colorPreview=b.locator('.wb-color-preview .team-number');
  assert.equal(await colorOf(colorPreview),chosen);
  assert.equal(await colorPreview.textContent(),'出差电脑 001');
  await click(b,'恢复自动颜色');
  assert.notEqual(await colorOf(colorPreview),chosen);
  await swatch.click();
  await b.screenshot({path:join(dir,'device-color.png'),animations:'disabled'});
  await click(b,'保存资料');
  await b.locator('.wb-dialog').waitFor({state:'hidden'});
  await b.locator('.wb-fleet').filter({hasText:'出差电脑'}).waitFor();
  await command(a,'sync');
  assert((await snap(a)).devices.devices.some(d=>d.name==='出差电脑'&&d.color===chosen));
  console.log('PASS: two independent encrypted books, primary-only controls, sources, local bindings preserved');
  await invoke(b,'mark_accounts',{ids:[imported.id],availability:'unavailable'});
  await command(b,'sync');
  await command(a,'sync');
  assert.equal((await snap(a)).accounts.find(r=>r.id===imported.id).availability,'unavailable');
  await until(async()=> !(await snap(a)).accounts.find(r=>r.id===imported.id).linkProfile,'unavailable disconnects managed CLI');
  const freezeUntil=Math.floor(Date.now()/1000)+3600;
  await invoke(b,'mark_accounts',{ids:[imported.id],availability:'frozen',freezeUntil});
  await command(b,'sync');
  await command(a,'sync');
  const frozenAccount=(await snap(a)).accounts.find(r=>r.id===imported.id);
  assert.equal(frozenAccount.availability,'frozen');
  assert.equal(frozenAccount.freezeUntil,freezeUntil);
  const timeline=await invoke(a,'account_history',{id:imported.id,vaultGeneration:av.vaultGeneration});
  assert(timeline.some(e=>e.kind==='frozen'&&e.actor===bv.devices.device));
  assert.equal(timeline.filter(e=>e.kind==='unavailable'&&e.actor===bv.devices.device).length,1);
  await invoke(a,'mark_accounts',{ids:[imported.id],availability:'available'});
  await command(a,'sync');
  await command(b,'sync');
  const thawed=(await snap(b)).accounts.find(r=>r.id===imported.id);
  assert.equal(thawed.availability,'available');
  assert(!thawed.freezeUntil);
  console.log('PASS: account freeze reminder syncs and clears only after manual release');
  await verifyDesktop(a,'A',imported.id);
  await command(b,'sync');
  const activePeer=(await snap(b)).devices.devices.find(d=>d.id===av.devices.device);
  assert.equal(activePeer.login?.account,imported.id,'verified login is separately reported');
  await pull(b);
  const updated=(await snap(b)).accounts.find(r=>r.id===imported.id);
  assert.equal(updated.deviceReading?.quota.windows[0].usedPercent,32);
  assert.equal(updated.plan,'team');
  assert.equal((await snap(a)).accounts.find(r=>r.id===imported.id).plan,'team');
  console.log('PASS: desktop verification changed Pro to Team on both devices without copying a CLI link');
  assert(!updated.observed&&!updated.linkProfile);
  await nav(b,'账号枢纽');
  await b.getByLabel('账号来源',{exact:true}).selectOption(av.devices.device);
  await b.getByText('atlas@example.com',{exact:true}).first().waitFor();
  const activeRow=b.locator('tr[data-row="'+imported.id+'"]');
  await activeRow.locator('.login-chip').waitFor();
  assert.equal(await activeRow.locator('.account-number + .login-chip').textContent(),activePeer.name+'登录');
  assert.equal(await activeRow.getAttribute('data-local-login'),null);
  assert.equal(await activeRow.getAttribute('data-login-color'),await colorOf(activeRow.locator('.login-chip')));
  await b.screenshot({path:join(dir,'hub.png')});
  await b.setViewportSize({width:840,height:600});
  for(const mode of ['卡片视图','表格视图']){
    await click(b,mode);
    await activeRow.scrollIntoViewIfNeeded();
    await b.screenshot({path:join(dir,'active-'+mode+'.png'),animations:'disabled'});
    assert(await activeRow.locator('.login-chip').evaluate(el=>el.scrollWidth<=el.clientWidth),mode+' login label clipped at 840px');
    assert(await activeRow.locator('.account-labels').evaluate(el=>el.scrollWidth<=el.clientWidth+1),mode+' label overflow');
  }
  await click(b,'卡片视图');
  await b.setViewportSize({width:1320,height:900});
  await writeFile(join(dir,'A','default-codex','auth.json'),'null');
  assert.equal(await invoke(a,'monitor_desktop',{automatic:false}),null);
  await command(a,'sync');
  await pull(b);
  assert(!(await snap(b)).devices.devices.find(d=>d.id===av.devices.device).login);
  await nav(b,'账号枢纽');
  await activeRow.waitFor();
  assert.equal(await activeRow.locator('.login-chip').count(),0);
  assert((await snap(b)).accounts.find(r=>r.id===imported.id).deviceReading);
  console.log('PASS: verified device login after number, sign-out clears it without removing quota');
  await click(b,'同步本地账号');
  await b.locator('.wb-lead').filter({hasText:'同步本地账号'}).waitFor();
  await b.getByRole('heading',{name:'同步管理',exact:true}).waitFor();
  assert.equal(await b.getByRole('checkbox',{checked:true}).count(),0);
  await click(b,'返回团队账号');
  console.log('PASS: edits from both devices, verified quota without local login on receiver, source filter');
  await pull(a);
  await nav(a,'设备');
  await a.locator('.device-roster button').filter({hasText:'出差电脑'}).waitFor();
  await a.screenshot({path:join(dir,'paired.png')});
  await a.locator('.device-roster button').filter({hasText:'出差电脑'}).click();
  await a.locator('.pass-grade').getByText('K7').or(a.locator('.pass-grade').filter({hasText:'K7'})).first().waitFor();
  await click(a,'翻转工牌');await click(a,'查看工牌正面');
  const target=mine;
  await assert.rejects(()=>command(b,'renumber',{account:target,number:av.accounts.find(r=>r.id===imported.id).number}),/占用/);
  await desk(b);
  await b.locator('.wb-target').filter({hasText:email}).click();
  await click(b,'改编号');
  await b.getByLabel('团队编号').fill('GPT-912');
  await click(b,'保存编号');
  await until(async()=> (await snap(b)).accounts.find(r=>r.id===target).number==='GPT-912','renumber through workbench');
  await pull(a);
  const managed=await snap(a);
  assert.equal(managed.accounts.find(r=>r.id===first).number,'GPT-912');
  assert.equal(managed.devices.accounts[first].manager,bv.devices.device);
  assert.equal(managed.devices.accounts[first].canManage,true);
  assert.equal(managed.accounts.find(r=>r.id===first).deleteLocked,true);
  await a.locator('.wb-target').filter({hasText:email}).click();
  await a.screenshot({path:join(dir,'primary-controls.png')});
  await nav(a,'账号枢纽');
  await a.locator('.detailed-filters summary').click();
  await click(a,'恢复默认');
  await a.keyboard.press('Escape');
  const managedRow=a.locator('tr[data-row="'+first+'"]');
  assert.equal(await managedRow.locator('.account-number').textContent(),'出差电脑 912');
  assert.equal(await colorOf(managedRow.locator('.team-number')),chosen);
  assert(await managedRow.evaluate(el=>{
    const probe=document.createElement('span');
    probe.style.color='var(--accent)';
    el.firstElementChild.append(probe);
    const match=getComputedStyle(probe).color===getComputedStyle(el).borderLeftColor;
    probe.remove();
    return match;
  }),'device color applies only to number');
  await managedRow.scrollIntoViewIfNeeded();
  await a.screenshot({path:join(dir,'team-device-number.png')});
  await managedRow.locator('.detail-col button').click();
  await click(a,'编辑账号');
  const editor=a.getByRole('dialog',{name:'编辑账号'});
  assert.equal(await editor.locator('.order-strip span').first().textContent(),'出差电脑 912');
  const field=editor.locator('input').first();
  assert.equal(await field.inputValue(),managed.devices.accounts[first].personalNumber);
  await editor.getByLabel('团队编号').fill('GPT-913');
  await click(editor,'改号');
  await click(editor,'确认改号');
  await until(async()=> (await snap(a)).accounts.find(r=>r.id===first).number==='GPT-913','K8 directly renumbers K7 account');
  await pull(b);
  const edited=await snap(b);
  assert.equal(edited.accounts.find(r=>r.id===target).number,'GPT-913');
  const teamRow=edited.devices.accounts[target];
  assert.equal(teamRow.manager,bv.devices.device);
  assert.equal(teamRow.origin,av.devices.device);
  assert.equal(teamRow.claim.history.at(-1).kind,'number');
  assert.equal(teamRow.claim.history.at(-1).actor,av.devices.device);
  assert(!teamRow.claim.history.some(e=>e.kind==='transfer'));
  await editor.locator('.team-controls input:enabled').waitFor();
  assert.equal(await editor.getByLabel('团队编号').inputValue(),'GPT-913');
  assert.equal(await editor.getByText('撤销修改',{exact:true}).count(),0);
  await a.screenshot({path:join(dir,'team-editor.png')});
  await field.fill('GPT-915');
  await click(editor,'保存账号');
  await editor.waitFor({state:'hidden'});
  assert.equal((await snap(a)).devices.accounts[first].personalNumber,'GPT-915');
  assert.equal((await snap(a)).accounts.find(r=>r.id===first).number,'GPT-913');
  await click(a,'关闭');
  await desk(a);
  await a.locator('.wb-target').filter({hasText:email}).click();
  await click(a,'从团队移除');
  await click(a,'确认从团队移除');
  await until(async()=>!(await snap(a)).devices.accounts[first],'K8 directly withdraws K7 account');
  await pull(b);
  assert(!(await snap(b)).devices.accounts[target]);
  console.log('PASS: K8 renumbers and withdraws a K7-managed account without takeover, preserving the steward, source and audit actor');
  // The test command does not refresh React. Pull via the UI before selecting a restored row.
  await pull(a);
  assert.equal((await snap(b)).accounts.find(r=>r.id===mine).number,second.accounts.find(r=>r.id===mine).number);
  assert.equal((await snap(a)).accounts.find(r=>r.id===first).number,'GPT-915');
  assert(!(await snap(a)).accounts.find(r=>r.id===first).hasPassword);
  await publish(a,[email]);
  await desk(a);
  await machine(a,'出差电脑').click();
  await a.locator('.wb-context').waitFor();
  assert.equal(await a.locator('.wb-panel').count(),1);
  await a.locator('.dt-launch').click();
  await a.locator('.dt-panel .dt-scroll').waitFor();
  await a.screenshot({path:join(dir,'selected-device.png')});
  await a.keyboard.press('Escape');
  await click(a,'管理权限');
  await a.locator('.wb-options button').filter({hasText:'K6'}).click();
  await click(a,'保存权限');
  await a.locator('.wb-dialog').waitFor({state:'hidden'});
  await pull(b);
  await nav(b,'设备');
  await b.locator('.pass-grade').filter({hasText:'K6'}).waitFor();
  await assert.rejects(()=>command(b,'renumber',{account:first,number:'GPT-999'}));
  await assert.rejects(()=>command(b,'review',{account:first,id:bv.devices.device,approve:true}));
  await publish(b,[email],true);
  const draft=(await snap(b)).devices;
  assert.equal(draft.accounts[first].localClaim,true);
  assert.equal(await b.getByRole('button',{name:'确认合并'}).count(),0);
  await command(b,'sync');
  await pull(a);
  assert.deepEqual((await snap(a)).devices.accounts[first].claim.pending,[]);
  assert.equal(await a.locator('.wb-inbox').count(),0);
  await assert.rejects(()=>command(b,'resolve',{decision:{account:first,candidate:mine,source:first,manager:draft.device,version:draft.version}}),/审批/);
  await click(b,'提交审批');
  await until(async()=> (await snap(b)).devices.accounts[first].claim?.pending.length,'pending claim');
  assert.equal((await snap(b)).devices.accounts[first].localClaim,false);
  await pull(a);
  await click(a,'处理同名账号');
  await click(a,'同意');
  await until(async()=> (await snap(a)).devices.accounts[first].claim?.approved.includes(bv.devices.device),'approval');
  await pull(b);await click(b,'处理同名账号');
  await b.getByRole('radio').first().check();
  await click(b,'确认合并');
  await until(async()=> (await snap(b)).devices.accounts[mine]?.manager===bv.devices.device,'K6 confirmed');
  assert(!(await snap(b)).accounts.find(r=>r.id===mine).hasPassword);
  assert.equal((await snap(b)).devices.accounts[mine].canManage,true);
  await command(b,'renumber',{account:mine,number:'GPT-981'});
  await pull(a);
  assert.equal((await snap(a)).accounts.find(r=>r.id===first).number,'GPT-981');
  const owned=await snap(b);
  await command(b,'resolve',{decision:{account:mine,source:mine,manager:av.devices.device,version:(await snap(b)).devices.version}});
  assert.equal((await snap(b)).devices.accounts[mine].canManage,false);
  await assert.rejects(()=>command(b,'withdraw',{account:mine}));
  await assert.rejects(()=>command(b,'renumber',{account:mine,number:'GPT-982'}));
  await pull(a);
  await command(a,'resolve',{decision:{account:first,source:first,manager:owned.devices.device,version:(await snap(a)).devices.version}});
  await pull(b);
  await command(b,'withdraw',{account:mine});
  await pull(a);
  assert(!(await snap(a)).devices.accounts[first]);
  await publish(a,[email,personal.email]);
  await command(a,'resolve',{decision:{account:personal.id,source:personal.id,manager:owned.devices.device,version:(await snap(a)).devices.version}});
  await pull(b);
  const current=await snap(b);
  const k6Email='k6-test@example.com';
  await invoke(b,'record_rebind',{id:personal.id,editVersion:current.accounts.find(r=>r.id===personal.id).editVersion,
    email:k6Email,vaultGeneration:current.vaultGeneration});
  await command(b,'sync');
  assert.equal((await snap(b)).accounts.find(r=>r.id===personal.id).email,k6Email);
  await command(a,'sync');
  const receiving=await snap(a);
  const rebound=receiving.accounts.find(r=>r.id===personal.id);
  // The source still has a historical link, so the new email stays pending there.
  assert.equal(rebound.pendingEmail,k6Email);
  assert.equal(rebound.email,personal.email);
  await assert.rejects(()=>command(a,'acceptEmail',{account:personal.id,email:k6Email,edit:rebound.editVersion,version:receiving.devices.version}),/清理旧邮箱的历史关联/);
  await command(b,'withdraw',{account:personal.id});
  await pull(b);
  console.log('PASS: K6 manages its own number, email, transfer and withdrawal, loses rights after transfer');
  await pull(a);
  assert.equal((await snap(a)).devices.accounts[first].canManage,true);
  await command(a,'suspend',{id:bv.devices.device,suspended:true});
  await assert.rejects(()=>command(b,'heartbeat'),/冻结/);
  const frozen=await snap(b);
  assert(frozen.devices.suspended);
  assert.deepEqual(frozen.devices.accounts,{});
  assert(!frozen.accounts.some(row=>row.deviceName||row.id===first));
  assert(frozen.accounts.length>0);
  await b.getByRole('heading',{name:'团队库访问已冻结'}).waitFor();
  await command(a,'suspend',{id:bv.devices.device,suspended:false});
  await click(b,'立即同步');
  await machine(b,'全部设备').waitFor();
  assert((await snap(b)).devices.accounts[first]);
  console.log('PASS: K6 suspension hides shared rows, keeps pairing and resumes without a new code');
  await command(a,'access',{id:bv.devices.device,end:Math.floor(Date.now()/1000)+15});
  await pull(b);
  await command(a,'suspend',{id:bv.devices.device,suspended:true});
  await click(b,'立即同步');
  await b.getByRole('heading',{name:'团队库访问已冻结'}).waitFor();
  await until(async()=> !(await snap(b)).devices,'contract expiry clears pairing');
  const localOnly=async()=>{
    await b.getByRole('heading',{name:'个人空间',exact:true}).waitFor();
    const s=await snap(b);
    assert.equal(s.devices,null);
    assert.deepEqual(s.accounts.map(r=>r.id).sort(),second.accounts.map(r=>r.id).sort());
    assert.deepEqual(s.accounts.map(r=>r.number).sort(),second.accounts.map(r=>r.number).sort());
    assert(s.accounts.every(r=>!r.deviceName&&!r.deviceReading));
    for(const original of second.accounts){
      const r=s.accounts.find(a=>a.id===original.id);
      for(const key of ['number','email','notes','hasPassword','hasTotp','linkProfile'])assert.equal(r[key],original[key],key);
    }
    assert.equal((await snap(a)).accounts.length,av.accounts.length);
  };
  await localOnly();
  await pull(a);
  await until(async()=> (await snap(a)).devices.devices.length===1,'expired device removed');
  console.log('PASS: K7 global numbering, K6 ownership checks, claim approval, automatic expiry retaining only the local book');
  const nextCode=await issue(a);
  await nav(b,'设备');await enroll(b,'出差电脑',nextCode,true);
  await pull(a);await pull(b);
  const leader=(await snap(a)).devices.device;
  await publish(b,[email],true);
  await b.getByRole('radio').first().check();
  await b.getByLabel('同步后的管理设备').selectOption(leader);
  await b.locator('.toast').waitFor({state:'hidden'});
  await b.screenshot({path:join(dir,'keep-manager.png')});
  await click(b,'确认合并');
  await until(async()=> (await snap(b)).accounts.filter(r=>r.email===email).length===1,'link without transfer');
  await pull(a);await pull(b);
  for(const [client,id] of [[a,first],[b,mine]]){
    const state=await snap(client);
    const entry=state.devices.accounts[id];
    assert.equal(entry.manager,leader);
    assert.equal(entry.canManage,true);
    assert.equal(entry.claim.history.at(-1).kind,'link');
    assert.deepEqual(entry.claim.pending,[]);
    assert.equal(state.accounts.filter(r=>r.email===email).length,1);
    assert.equal(state.devices.devices.length,2);
    for(const peer of state.devices.devices)assert.equal(peer.performance?.days.length,7);
  }
  console.log('PASS: K7 links without taking over, K8 stays manager, encrypted device reports reach both clients');
  await pull(a);
  await nav(a,'账号枢纽');
  await a.locator('tr[data-row="'+first+'"] .detail-col button').click();
  await click(a,'编辑账号');
  for(const manager of ['idle',leader]){
    await editor.getByLabel('管理设备').selectOption(manager);
    await click(editor,'移交');
    await click(editor,'确认移交');
    await until(async()=> (await snap(a)).devices.accounts[first].manager===manager,'transfer through account editor');
    await editor.locator('.team-controls input:enabled').waitFor();
    assert.equal(await editor.getByLabel('管理设备').inputValue(),manager);
    assert.equal(await editor.getByText('撤销修改',{exact:true}).count(),0);
    await pull(b);
    assert.equal((await snap(b)).devices.accounts[mine].manager,manager);
  }
  await click(editor,'取消');
  await click(a,'关闭');
  console.log('PASS: team color, idle ownership and reassignment reach the other device');
  await pull(a);
  await machine(a,'出差电脑').click();
  await click(a,'管理权限');
  await click(a,'移除设备');
  await click(a,'确认移除');
  await until(async()=> (await snap(a)).devices.devices.length===1,'removal');
  await nav(b,'账号枢纽');
  if((await snap(b)).devices)await assert.rejects(()=>command(b,'sync'),/本机已被移除，已返回个人空间/);
  await localOnly();
  await nav(a,'同步管理');
  await enroll(b,'出差电脑',await issue(a),true);
  await pull(a);
  await command(a,'access',{id:(await snap(b)).devices.device,end:null,primary:true});
  await pull(b);
  assert((await snap(b)).devices.primary);
  await assert.rejects(()=>command(b,'remove',{id:leader}));
  await machine(b,'书房电脑').click();
  await click(b,'管理权限');
  assert.deepEqual(await b.locator('.wb-options b').allTextContents(),['K8 主设备','K7 辅助设备','K6 临时设备','K2 外部设备']);
  await b.locator('.wb-options button').filter({hasText:'K7'}).click();
  await click(b,'保存权限');
  await b.locator('.wb-dialog').waitFor({state:'hidden'});
  await pull(a);
  assert.equal((await snap(a)).devices.primary,false);
  await command(b,'access',{id:leader,primary:true,end:null});
  await pull(a);
  assert.equal((await snap(a)).devices.primary,true);
  console.log('PASS: K8 peer demotion and restoration reach the other client');
  await verifyDesktop(b,'B',imported.id);
  await b.locator('.local-login-status').click();
  await nav(b,'账号枢纽');
  const ownRow=b.locator('tr[data-row="'+imported.id+'"]');
  await ownRow.locator('.login-chip').filter({hasText:'本机登录'}).waitFor({timeout:9000});
  await pull(a);
  await nav(a,'账号枢纽');
  const consuming=a.locator('tr[data-row="'+imported.id+'"]');
  await consuming.locator('.login-chip').filter({hasText:'出差电脑登录'}).waitFor({timeout:9000});
  assert.notEqual(await colorOf(consuming.locator('.account-number')),await colorOf(consuming.locator('.login-chip')));
  assert.equal(await ownRow.getAttribute('data-login-color'),await consuming.getAttribute('data-login-color'));
  await consuming.scrollIntoViewIfNeeded();
  await a.screenshot({path:join(dir,'remote-login.png')});
  console.log('PASS: login matches on both screens and differs from manager color');
  const old=await snap(a);
  const newEmail='updated-atlas@example.com';
  await invoke(a,'record_rebind',{id:imported.id,editVersion:old.accounts.find(r=>r.id===imported.id).editVersion,
    email:newEmail,vaultGeneration:old.vaultGeneration});
  await command(a,'sync');
  await command(b,'sync');
  const pendingRebind=(await snap(b)).accounts.find(r=>r.id===imported.id);
  assert.equal(pendingRebind.pendingEmail,newEmail);
  assert.equal(pendingRebind.email,imported.email);
  await invoke(a,'mark_accounts',{ids:[first],availability:'available'});
  await command(a,'sync');await command(b,'sync');
  const waiting=await snap(b);
  assert.equal(waiting.accounts.find(r=>r.email===email).availability,'available');
  await command(b,'acceptEmail',{account:imported.id,email:newEmail,edit:pendingRebind.editVersion,version:waiting.devices.version});
  const accepted=(await snap(b)).accounts.find(r=>r.id===imported.id);
  assert.equal(accepted.email,newEmail);
  assert(!accepted.pendingEmail && !accepted.observed);
  console.log('PASS: a protected rebind waits for confirmation while other rows sync');
  await nav(b,'同步管理');
  await click(b,'服务器连接');
  if(lostReplies){
    await lose(b,'detach',{},'leave');
    assert((await snap(b)).devices.primary);
    await assert.rejects(()=>command(b,'sync'),/已断开团队空间/);
    console.log('PASS: primary leave recovered on next sync after a lost reply');
  }else{
    await click(b,'断开连接');
    await click(b,'确认断开');
  }
  await localOnly();
  await command(a,'sync');
  assert.equal((await snap(a)).devices.devices.length,1);
  assert.equal((await snap(a)).accounts.length,av.accounts.length);
  console.log('PASS: active disconnect prunes remote rows, keeps local IDs and numbers, returns to personal space and unregisters');

  console.log('PASS: removal blocks future sync, local data retained');

  const beforeCompact=await snap(a);
  const targetRow=beforeCompact.accounts.find(row=>beforeCompact.devices.accounts[row.id]?.canManage);
  assert(targetRow,'a manageable team account is required');
  await command(a,'renumber',{account:targetRow.id,number:'GPT-909'});
  const marked=await snap(a);
  await invoke(a,'set_account_archived',{id:targetRow.id,team:true,editVersion:marked.accounts.find(row=>row.id===targetRow.id).editVersion,archived:true,reason:'模拟归档原因',vaultGeneration:marked.vaultGeneration});
  await command(a,'sync');
  // The team archive has its own revision, before the CLI renumber transaction.
  const archivedVersion=(await snap(a)).devices.version;
  assert.equal(archivedVersion,marked.devices.version+1,'archive sync commits one revision');
  await invoke(a,'trust_device',{trusted:true});
  const aData=join(dir,'A');
  const runCli=apply=>promisify(execFile)(desktop,['--renumber-team','--data-dir',aData,...(apply?['--apply']:[])],{
    windowsHide:true,encoding:'utf8',timeout:30000,env:{...process.env,NO_PROXY:'127.0.0.1,localhost'},
  });
  await assert.rejects(()=>runCli(true),error=>/账号簿已打开/.test(error.stderr));
  await stop(aProcess);
  const encryptedBefore=await readFile(join(aData,'accounts.vault'));
  const preview=await runCli(false);
  assert(preview.stdout.includes('团队同步版本 '+archivedVersion+' ·'));
  assert.match(preview.stdout,/GPT-909 → GPT-\d+/);
  assert.deepEqual(await readFile(join(aData,'accounts.vault')),encryptedBefore);
  const applied=await runCli(true);
  assert.match(applied.stdout,/已同步 \d+ 个团队编号/);
  const compacted=await start('A',true);
  const afterCompact=await snap(compacted);
  const compactedRows=afterCompact.accounts.filter(row=>afterCompact.devices.accounts[row.id]);
  assert.equal(compactedRows.find(row=>row.id===targetRow.id).archiveReason,'模拟归档原因');
  const numbers=compactedRows.map(row=>row.number).sort((a,b)=>a.localeCompare(b,'zh-CN',{numeric:true}));
  assert.deepEqual(numbers,compactedRows.map((_,index)=>'GPT-'+String(index+1).padStart(3,'0')));
  assert(afterCompact.accounts.find(row=>row.id===targetRow.id).archivedAt);
  assert.equal(afterCompact.devices.version,archivedVersion+1);
  console.log('PASS: archive sync and CLI renumber each commit one revision, preview is read-only and team archive is preserved');
}finally{
  fixture.close();
  for (const browser of browsers)await browser.close();
  for (const child of children.reverse())await stop(child);
}

async function checkDistribution(a,b,id,email,name){
  await pull(b);
  const guest=(await snap(b)).devices;
  assert.deepEqual(guest.accounts,{});
  assert.equal(await b.getByRole('button',{name:'同步本地账号'}).count(),0);
  await assert.rejects(()=>command(b,'distribute',{id:guest.device,accounts:[id],expected:[],version:guest.version}),/K2/);
  await assert.rejects(()=>command(b,'publish',{versions:{[id]:'test'}}),/K2/);
  const assign=async checked=>{
    await pull(a);
    await machine(a,name).click();
    await a.getByRole('button',{name:/^分发账号/}).click();
    const modal=a.locator('.wb-dialog');
    await modal.getByLabel('搜索分发账号').fill(email);
    await modal.getByRole('checkbox').setChecked(checked);
    if(checked){
      await modal.getByLabel('搜索分发账号').clear();
      await a.locator('.toast').first().waitFor({state:'hidden'});
      await a.screenshot({path:join(dir,'k2-distribution.png')});
    }
    await click(modal,'核对分发');
    await click(modal,'确认保存');
    await modal.waitFor({state:'hidden'});
    await a.locator('.sync-pending').waitFor({state:'hidden'});
    assert.deepEqual((await snap(a)).devices.grants[guest.device]??[],checked?[id]:[]);
  };
  await assign(true);
  await pull(b);
  const after=await snap(b);
  assert.deepEqual(Object.keys(after.devices.accounts),[id]);
  assert.equal(after.devices.accounts[id].canManage,false);
  assert.equal(after.devices.accounts[id].manager,(await snap(a)).devices.device);
  await assert.rejects(()=>command(b,'withdraw',{account:id}),/K2/);
  await assert.rejects(()=>command(b,'renumber',{account:id,number:'GPT-998'}),/K2/);
  const archive = async (page, archived) => {
    const current = await snap(page);
    const row = current.accounts.find(r=>r.id===id);
    assert.equal(row.archiveScope,page===a?'team':'readOnly');
    return invoke(page,'set_account_archived',{id,team:true,archived,
      reason:archived?'分发测试':null,editVersion:row.editVersion,vaultGeneration:current.vaultGeneration});
  };
  await archive(a,true);
  await command(a,'sync');
  await pull(b);
  const shared = (await snap(b)).accounts.find(r=>r.id===id);
  assert(shared.teamArchived && shared.archiveReason==='分发测试');
  await assert.rejects(()=>archive(b,false),/管理权限/);
  await archive(a,false);
  await command(a,'sync');
  await pull(b);
  const restored = (await snap(b)).accounts.find(r=>r.id===id);
  assert.equal(restored.archivedAt,null);
  assert.equal(restored.archiveReason,null);
  console.log('PASS: K2 receives team archives, cannot restore, and receives owner restores');
  await command(a,'renumber',{account:id,number:'GPT-981'});
  await pull(b);
  assert.equal((await snap(b)).accounts.find(a=>a.id===id).number,'GPT-981');
  await assign(false);
  await command(b,'heartbeat');
  assert.deepEqual((await snap(b)).devices.accounts,{});
  assert(!(await snap(b)).accounts.some(a=>a.id===id));
  await assign(true);
  await pull(b);
  assert.deepEqual(Object.keys((await snap(b)).devices.accounts),[id]);
  console.log('PASS: K2 defaults to empty, explicit UI grant, encrypted refresh, heartbeat revocation and re-grant');
}
