// Two independent synthetic vaults, one loopback server, no real account sign-in.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { createDecipheriv, hkdfSync, randomBytes, randomUUID } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { chromium } from 'playwright-core';

const server = resolve('server/target/debug/account-desk-server.exe');
const desktop = resolve('src-tauri/target/release/account-desk.exe');
const dir = resolve('.qa', 'pair-' + randomUUID());
await mkdir(dir, {recursive:true});
const config = join(dir,'local.toml');
const teamKey = randomBytes(32).toString('base64');
const children = [], browsers = [];
async function port() {
  const socket = createServer().listen(0,'127.0.0.1');
  await once(socket,'listening');
  const number = socket.address().port;
  await new Promise(done => socket.close(done));
  return number;
}
const address = '127.0.0.1:' + await port();
const url = 'http://' + address;
const admin = (...args) => execFileSync(server,['--config',config,'admin',...args],{windowsHide:true,encoding:'utf8'});
const field = (result,name) => result.match(new RegExp('^'+name+': (.+)$','m'))[1].trim();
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
async function serve(path = config) {
  const child = launch(server,['--config',path,'serve']);
  await until(async()=> (await fetch(url+'/readyz').catch(()=>null))?.ok,'server');
  return child;
}
const invoke = (page,cmd,args = {}) => page.evaluate(([cmd,args]) => window.__TAURI_INTERNALS__.invoke(cmd,args), [cmd,args]);
const teamPage=page=>page.getByRole('navigation',{name:'主要导航'}).getByRole('button',{name:'团队',exact:true}).click();
const click=(view,name)=>view.getByRole('button',{name,exact:true}).click();
async function invite(page) {
  await teamPage(page);
  await click(page,'邀请成员');
  const modal=page.getByRole('dialog',{name:'邀请成员'});
  await click(modal,'生成邀请码');
  const field=modal.getByRole('textbox',{name:'邀请码',exact:true});
  await field.or(modal.getByRole('alert')).waitFor({timeout:8000});
  if (await modal.getByRole('alert').count()) throw new Error(await modal.getByRole('alert').innerText());
  await field.waitFor();
  const first=await field.inputValue();
  await click(modal,'撤销');
  await click(modal,'确认撤销');
  await click(modal,'生成邀请码');
  await field.waitFor();
  const code=await field.inputValue();
  assert(code!==first && code.startsWith('acbi1.'));
  await click(modal,'完成');
  return code;
}
async function start(name,teamId,publisher,code) {
  const data = join(dir,name);
  const token = publisher?field(admin('token-create','--team',teamId,'--name',name,'--role','owner'),'token'):'';
  const debugPort = await port();
  const endpoint = 'http://127.0.0.1:'+debugPort;
  const env = {...process.env,NO_PROXY:'127.0.0.1,localhost',CODEX_HOME:join(data,'default-codex'),
    WEBVIEW2_USER_DATA_FOLDER:join(data,'webview'),
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-address=127.0.0.1 --remote-debugging-port='+debugPort};
  execFileSync(process.execPath,['tools/desktop-smoke.mjs','team-live-fixture',data],{windowsHide:true,
    env:{...env,TEAM_SERVER_URL:url,TEAM_ID:teamId,TEAM_TOKEN:token,TEAM_KEY:publisher?teamKey:'',TEAM_JOIN_FIXTURE:publisher?'0':'1'}});
  const configPath=join(data,'team-config.json');
  if (publisher) {
    const settings=JSON.parse(await readFile(configPath,'utf8'));
    await writeFile(configPath,JSON.stringify({...settings,shareAll:true,uploadSecrets:true,autoImport:false,shareUsage:true}));
  }
  launch(desktop,['--data-dir',data],env);
  await until(async()=> {
    const response=await fetch(endpoint+'/json/list').catch(()=>null);
    return response?.ok && (await response.json()).some(tab=>tab.url.includes('tauri.localhost'));
  },name+' WebView');
  const browser=await chromium.connectOverCDP(endpoint);
  browsers.push(browser);
  const page=await until(()=>browser.contexts().flatMap(c=>c.pages()).find(p=>p.url().includes('tauri.localhost')),name+' ready page');
  await page.getByLabel('主密码',{exact:true}).fill('Synthetic quota regression vault!42');
  await page.getByRole('button',{name:'解锁',exact:true}).click();
  await page.getByRole('heading',{name:'ChatGPT 账号簿'}).waitFor();
  if (!publisher) {
    await teamPage(page);
    await click(page,'加入团队');
    const modal=page.getByRole('dialog',{name:'加入团队'});
    await modal.getByLabel('邀请码',{exact:true}).fill(code);
    await click(modal,'下一步');
    await modal.getByText(url,{exact:true}).waitFor();
    await modal.getByLabel('团队显示名',{exact:true}).fill(name);
    const advanced=modal.locator('details.team-advanced');
    assert.equal(await advanced.getAttribute('open'),null);
    await advanced.getByText('高级设置',{exact:true}).click();
    for (const label of ['同步我的登录标记','共享全部账号','发送加密凭据','自动导入完整账号']) {
      assert(await advanced.getByRole('switch',{name:label,exact:true}).isChecked());
    }
    // Keep this client receive-only for the remainder of the pair test.
    await advanced.getByRole('switch',{name:'共享全部账号'}).uncheck();
    await advanced.getByRole('switch',{name:'发送加密凭据'}).uncheck();
    await advanced.getByText('高级设置',{exact:true}).click();
    await click(modal,'确认加入');
    await modal.waitFor({state:'hidden'});
    await page.getByText('成员 '+name,{exact:true}).waitFor();
    const view=await invoke(page,'read_team');
    assert(view.teamId===teamId && view.role==='member' && !view.credentialsConfigured);
    assert(view.autoImport && !view.shareAll && !view.uploadSecrets && view.shareUsage);
    assert.equal(view.excluded.length,0);
    assert.deepEqual(view.usageLinks,{});
    assert(!/acbi1\.|acb_|inv_/.test(await readFile(configPath,'utf8')));
    assert.equal(await page.getByRole('button',{name:'邀请成员'}).count(),0);
    const input={enabled:true,serverUrl:url,teamId,deviceLabel:'QA',teamKey,
      shareAll:false,autoImport:true,uploadSecrets:false,shareUsage:true};
    await assert.rejects(invoke(page,'save_team_config',{input}),/凭据共享范围/);
    await invoke(page,'save_team_config',{input:{...input,credentialConsent:true}});
    console.log('PASS: issue, revoke, join, customize defaults and confirm receipt of encrypted records');
  }
  let last;
  const snap=await until(async()=>{
    const result=await invoke(page,'snapshot');
    last=result.team;
    return result.team?.usageSupported && result.team.streaming &&
      result.accounts.length>=2 && result.accounts.slice(0,2).every(a=>a.team) ? result : null;
  },name+' linked accounts').catch(error=>{
    console.error({error:last?.lastError,conflicts:last?.conflicts.length,linked:last?.accounts.length});
    throw error;
  });
  return {page,accounts:snap.accounts,user:snap.team.userId};
}
const mark=(client,index)=>invoke(client.page,'mark_team_usage',{id:client.accounts[index].id});
async function refreshed(client,predicate) {
  await invoke(client.page,'sync_team_now');
  let last;
  return until(async()=>{
    const view=await invoke(client.page,'read_team');
    last=view;
    return predicate(view) ? view : null;
  },'updated team snapshot').catch(error=>{
    console.error({member:client.user,connected:last?.connected,marks:last?.usage,error:last?.lastError,
      lastSyncAt:last?.lastSyncAt,retryAt:last?.retryAt});
    throw error;
  });
}
try {
  await writeFile(config,'bind = "'+address+'"\ndatabase = '+JSON.stringify(join(dir,'pair.sqlite'))+
    '\ntoken_pepper = "'+randomBytes(32).toString('hex')+'"\n');
  const teamId=field(admin('team-create','--name','QA'),'team_id');
  const service=await serve();
  const a=await start('Lin',teamId,true);
  const b=await start('Zhou',teamId,false,await invite(a.page));
  assert.notEqual(a.user,b.user);
  assert.notEqual(a.accounts[0].id,b.accounts[0].id);
  const first=a.accounts[0].team.remoteId, second=a.accounts[1].team.remoteId;
  assert.equal(first,b.accounts[0].team.remoteId);
  assert(a.user && b.user && first && second);
  // Allow startup quota observations and the subscription snapshot to settle.
  await sleep(3500);
  // An idle stream must not trigger the old five-second polling loop.
  const idle=(await invoke(b.page,'read_team')).lastSyncAt;
  await sleep(process.argv.includes('--check-idle') ? 44000 : 5600);
  const quiet=await invoke(b.page,'read_team');
  assert(quiet.streaming && quiet.lastSyncAt===idle,'unexpected sync on an idle stream');
  if (process.argv.includes('--check-idle')) {
    const next=await until(async()=>{
      const v=await invoke(b.page,'read_team');
      return v.streaming && v.lastSyncAt>idle ? v : null;
    },'one-minute reconciliation');
    console.log('Idle sync timestamps separated by '+(next.lastSyncAt-idle)+' s');
  }
  // Haven has no isolated CLI profile on either device.
  const local = async () => (await invoke(a.page,'snapshot')).accounts.find(row=>row.email==='haven@example.com');
  const haven = await local();
  assert(!haven.linkProfile && haven.team);
  assert.equal(haven.observed?.quota.windows[0].usedPercent,17);
  assert.equal(haven.quotaConsumption.week,38);
  const totals=await invoke(a.page,'account_usage_totals',{mode:'force'});
  assert.equal(totals[haven.id].tokens,812);
  const report=await invoke(a.page,'local_usage',{mode:'refresh',query:{from:null,account:null,unassigned:false,model:null,hourly:false,page:0}});
  assert.equal(report.logs.find(row=>row.input===701).accountId,haven.id);
  assert.equal(report.logs.find(row=>row.input===23).accountId,null);
  assert.equal(report.logs.filter(row=>row.input===701).length,1);
  const loginFile=join(dir,'Lin','default-codex','login.json');
  const login=JSON.parse(await readFile(loginFile,'utf8'));
  login.limits.primary.usedPercent=29;
  await writeFile(loginFile,JSON.stringify(login));
  await a.page.locator('.local-login-status').click();
  await until(async()=> (await local()).quotaConsumption.short===29,'desktop usage increment');
  await until(async()=> (await invoke(b.page,'read_team')).accounts.find(row=>row.remoteId===haven.team.remoteId)
    ?.latest?.quota?.windows[0].usedPercent===29,'quota update on peer');
  login.limits.primary.usedPercent=91;
  login.switchTo={email:'outside@example.com'};
  await writeFile(loginFile,JSON.stringify(login));
  const mismatch=await invoke(a.page,'local_codex_identity',{force:true});
  assert(mismatch.quotaError);
  assert.equal((await local()).quotaConsumption.short,29);
  console.log('PASS: desktop-only quota, scoped tokens, refresh, team propagation and switch protection');
  const time=Date.now();
  await mark(a,0);
  await until(async()=>{
    const v=await invoke(b.page,'read_team');
    return v.streaming && v.usage.some(m=>m.userId===a.user && m.accountId===first);
  },'automatic marker notification');
  console.log('SSE marker visible without manual refresh in '+(Date.now()-time)+' ms');
  await b.page.getByRole('navigation',{name:'主要导航'}).getByRole('button',{name:'账号枢纽'}).click();
  for (const layout of ['表格视图','卡片视图']) {
    await b.page.getByRole('button',{name:layout}).click();
    await b.page.locator('.hub-team .team-usage').filter({hasText:'Lin使用中'}).first().waitFor();
    await b.page.locator('.hub-team .hub-source').filter({hasText:'Lin'}).first().waitFor();
  }
  await b.page.getByRole('button',{name:'查看 GPT-005 详情'}).click();
  const details=b.page.getByRole('dialog',{name:'账号详情'});
  await details.getByText('团队额度 · Lin',{exact:true}).waitFor();
  await details.getByRole('progressbar',{name:/剩余 71%/}).waitFor();
  assert.equal(await details.getByRole('button',{name:'断开 Codex'}).count(),0);
  await b.page.keyboard.press('Escape');
  await b.page.getByRole('button',{name:/haven@example\.com/}).first().click();
  const receipt=b.page.getByRole('dialog',{name:'账号用量收据'});
  await receipt.getByText(/团队当前窗口/).first().waitFor();
  await receipt.getByText('29%',{exact:true}).first().waitFor();
  await b.page.keyboard.press('Escape');
  await b.page.getByRole('button',{name:'查看 GPT-001 详情'}).click();
  await b.page.getByRole('button',{name:'自动切换 Codex 账号'}).click();
  const dialog=b.page.getByRole('dialog',{name:'自动切换 Codex 账号'});
  await dialog.getByText(/该账号可能正在被使用/).waitFor();
  assert(await dialog.getByRole('button',{name:'退出并自动登录'}).isEnabled());
  await dialog.getByRole('button',{name:'取消'}).click();

  // Keep Zhou's form open while Lin changes the same account on the server.
  await b.page.getByRole('button',{name:'编辑账号',exact:true}).click();
  const editor=b.page.getByRole('dialog',{name:'编辑账号'});
  await editor.getByRole('textbox',{name:'备注',exact:true}).fill('stale edit');
  const updateStatus=async availability=>{
    const changedAt=Date.now();
    const result=await invoke(a.page,'mark_accounts',{ids:[a.accounts[0].id],availability});
    const source=result.accounts.find(row=>row.id===a.accounts[0].id);
    const oldRevision=source.team.revision;
    // No explicit sync on either side. Exercise both the edit timer and SSE.
    const received=await until(async()=>{
      const snap=await invoke(b.page,'snapshot');
      const row=snap.accounts.find(item=>item.id===b.accounts[0].id);
      return row?.availability===availability && row.team.revision>oldRevision ? row : null;
    },'cross-client manual status '+availability);
    console.log('Automatic '+availability+' change visible after '+(Date.now()-changedAt)+' ms');
    assert.equal(received.unavailableSince,source.unavailableSince);
    assert.equal(received.reviewConfirmed,source.reviewConfirmed);
    return received;
  };
  const changed=await updateStatus('unavailable');
  assert(changed.unavailableSince);
  await editor.getByRole('button',{name:'保存账号'}).click();
  await editor.getByText(/编辑期间账号已更新/).waitFor();
  const afterSave=(await invoke(b.page,'snapshot')).accounts.find(row=>row.id===b.accounts[0].id);
  assert.equal(afterSave.availability,'unavailable');
  assert.equal(afterSave.notes,changed.notes);
  await editor.getByRole('button',{name:'取消'}).click();
  assert.equal((await updateStatus('available')).reviewConfirmed,true);
  console.log('PASS: concurrent editor rejected stale save and preserved remote manual status');
  await mark(b,0);
  await refreshed(a,v=>v.usage.filter(m=>m.accountId===first).length===2);
  await mark(a,1);
  const split=v=>v.usage.length===2 && v.usage.some(m=>m.userId===a.user && m.accountId===second)
    && v.usage.some(m=>m.userId===b.user && m.accountId===first);
  await refreshed(b,split);
  const manual={id:b.accounts[0].id,remoteId:second};
  await invoke(b.page,'set_team_usage_link',manual);
  await mark(b,0);
  await refreshed(a,v=>v.usage.filter(m=>m.accountId===second).length===2);
  const remapped=await invoke(b.page,'snapshot');
  assert.equal(remapped.accounts[0].team.remoteId,first);
  await invoke(b.page,'set_team_usage_link',{...manual,remoteId:null});
  await mark(b,0);
  await refreshed(b,split);
  await invoke(a.page,'lock');
  await stop(service);
  await until(async()=>{
    const v=await invoke(b.page,'read_team');
    return !v.streaming && !v.connected && split(v);
  },'stream disconnected');
  const restarted=await serve();
  await b.page.evaluate(()=>window.dispatchEvent(new Event('online')));
  await until(async()=>{
    const v=await invoke(b.page,'read_team');
    return v.streaming && v.connected && split(v);
  },'automatic catch-up and resubscribe');
  const diagnostics=admin('diagnostics');
  assert.match(diagnostics,/usage_marks=2/);
  assert.match(admin('device-list','--team',teamId),/Zhou/);
  const backup=join(dir,'restore.sqlite');
  admin('db-backup','--out',backup);
  const { DatabaseSync }=await import('node:sqlite');
  const copy=new DatabaseSync(backup,{readOnly:true});
  assert.equal(copy.prepare('PRAGMA integrity_check').get().integrity_check,'ok');
  assert.equal(copy.prepare('SELECT count(*) AS n FROM member_usage').get().n,2);
  assert(copy.prepare('SELECT count(*) AS n FROM accounts WHERE secret_ciphertext IS NOT NULL').get().n>=2);
  copy.close();
  await stop(restarted);
  const restored=join(dir,'restore.toml');
  await writeFile(restored,(await readFile(config,'utf8')).replace(JSON.stringify(join(dir,'pair.sqlite')),JSON.stringify(backup)));
  await serve(restored);
  await refreshed(b,v=>v.connected && split(v));
  const restoredAdmin=(...args)=>execFileSync(server,['--config',restored,'admin',...args],{windowsHide:true,encoding:'utf8'});
  const newDevice=restoredAdmin('device-create','--user',b.user,'--label','QA spare');
  const token=field(newDevice,'token');
  const device=field(newDevice,'device_id');
  const probe=()=>fetch(url+'/v1/team',{headers:{authorization:'Bearer '+token}});
  const info=await (await probe()).json();
  assert.equal(info.userId,b.user);
  assert(split(info));
  const restoredRows=await (await fetch(url+'/v1/accounts/secrets',{method:'POST',
    headers:{authorization:'Bearer '+token,'content-type':'application/json'},body:JSON.stringify([first])})).json();
  const row=restoredRows[0];
  assert.equal(row.remoteId,first);
  const key=hkdfSync('sha256',Buffer.from(teamKey,'base64'),'account-desk-team','account-desk-aead-v1',32);
  const decipher=createDecipheriv('aes-256-gcm',key,Buffer.from(row.secret.nonce,'base64'));
  decipher.setAAD(Buffer.from(['account-desk-secret-v1',teamId,first,row.revision,row.keyVersion].join('\0')));
  const cipher=Buffer.from(row.secret.ciphertext,'base64');
  decipher.setAuthTag(cipher.subarray(-16));
  const bundle=JSON.parse(Buffer.concat([decipher.update(cipher.subarray(0,-16)),decipher.final()]));
  assert(bundle.email==='atlas@example.com' && bundle.password==='mock-login-password');
  restoredAdmin('device-revoke','--device',device);
  assert.equal((await probe()).status,401);
  restoredAdmin('member-role','--user',b.user,'--role','viewer');
  await refreshed(b,v=>v.connected && v.role==='viewer' && v.usage.length===1);
  const audit=restoredAdmin('audit','--team',teamId);
  assert(audit.includes('role.member.viewer') && audit.includes('device.revoked'));
  assert(!audit.includes(token) && !audit.includes('usage'));
  console.log('PASS: two vaults, selective sync, shared marker, soft warning, switching, lock, restart, restored backup, role change, independent device revocation');
} finally {
  for (const browser of browsers) await browser.close().catch(()=>{});
  for (const child of children.reverse()) await stop(child);
}
