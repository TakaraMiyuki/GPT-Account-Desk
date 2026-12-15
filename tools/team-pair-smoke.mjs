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

const server = resolve(process.env.ACCOUNT_DESK_SMOKE_SERVER ?? 'server/target/debug/account-desk-server.exe');
const desktop = resolve(process.env.ACCOUNT_DESK_SMOKE_CLIENT ?? 'src-tauri/target/release/account-desk.exe');
const dir = resolve('.qa', 'pair-' + randomUUID());
await mkdir(dir, {recursive:true});
const config = join(dir,'local.toml');
const teamKey = randomBytes(32).toString('base64');
const children = [], browsers = [];
const cohort=process.argv.includes('--cohort');
const ids=cohort?Array.from({length:21},()=>randomUUID()):null;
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
    env:{...env,QA_TEAM_ACCOUNT_IDS:ids?JSON.stringify(ids):'',TEAM_SERVER_URL:url,TEAM_ID:teamId,TEAM_TOKEN:token,TEAM_KEY:publisher?teamKey:'',TEAM_JOIN_FIXTURE:publisher?'0':'1'}});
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
  const upgrade = page.getByRole('dialog',{name:/^发现新版本 v/});
  await page.addLocatorHandler(upgrade,()=>click(upgrade,'稍后再说'));
  await page.getByLabel('主密码',{exact:true}).fill('Synthetic quota regression vault!42');
  await page.getByRole('button',{name:'解锁',exact:true}).click();
  await page.getByRole('heading',{name:'ChatGPT 账号簿'}).waitFor();
  if (publisher) {
    await teamPage(page);
    await page.getByRole('button',{name:/发布预览/}).click();
    assert.equal((await invoke(page,'read_team')).accounts.length,0);
    await click(page,'选择全部拟新增');
    await page.getByRole('button',{name:cohort?/确认发布 21/:/确认发布 5/}).click();
    await click(page,'确认执行');
  }
  if (!publisher && !cohort) {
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
    for (const label of ['同步我的登录标记','共享全部账号','发送加密凭据','按需访问团队凭据']) {
      assert(await advanced.getByRole('switch',{name:label,exact:true}).isChecked());
    }
    // Keep this client receive-only for the remainder of the pair test.
    await advanced.getByRole('switch',{name:'共享全部账号'}).uncheck();
    await advanced.getByRole('switch',{name:'发送加密凭据'}).uncheck();
    await advanced.getByText('高级设置',{exact:true}).click();
    await click(modal,'确认加入');
    await modal.waitFor({state:'hidden'});
    await page.getByRole('region',{name:'团队成员',exact:true}).getByRole('button',{name:new RegExp(name+'（我）')}).waitFor();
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
  if(cohort&&!publisher) {
    const dest=await invoke(page,'preview_team_invite',{value:code});
    await invoke(page,'join_team',{value:code,name,requestId:randomUUID(),preferences:{shareAll:true,shareUsage:true,uploadSecrets:false,autoImport:false}});
    assert(dest.teamId===teamId);
  }
  let last;
  const snap=await until(async()=>{
    const result=await invoke(page,'snapshot');
    last=result.team;
    return result.team?.usageSupported && result.team.streaming &&
      result.accounts.length>=2 && result.accounts.slice(0,cohort?21:2).every(a=>a.team || a.teamUsageId) ? {...result,accounts:result.accounts.map(a=>({...a,team:a.team??result.team.accounts.find(r=>r.remoteId===a.teamUsageId)}))} : null;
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
  if(cohort){
   const c=await start('Third',teamId,false,await invite(a.page));
   for(const client of [a,b,c]){
     assert.equal(client.accounts.length,21);
     assert(client.accounts.every(row=>row.linkProfile));
     const view=await refreshed(client,v=>v.workspace?.members.length===3&&v.accounts.length===21);
     const {settings}=await invoke(client.page,'snapshot');
     if (client !== a) await invoke(client.page,'save_settings',{settings:{...settings,autoRefreshMinutes:5}});
     assert.equal((await invoke(client.page,'snapshot')).settings.autoRefreshMinutes,5);
     assert.equal(view.diagnostics.profiles,0);
     await invoke(client.page,'refresh_accounts',{automatic:true,ids:client.accounts.map(row=>row.id)});
     assert.equal((await invoke(client.page,'read_team')).diagnostics.profiles,0);
     assert.equal(new Set(client.accounts.map(x=>x.team.remoteId)).size,21);
   }
   for (const client of [a,b,c]) {
     await teamPage(client.page);
     const roster=client.page.getByRole('region',{name:'团队成员',exact:true});
     await roster.getByRole('button',{name:/Third/}).waitFor();
     for(const name of ['Lin','Zhou','Third']) assert.equal(await roster.getByRole('button',{name:new RegExp(name)}).count(),1);
     const cards=client.page.getByRole('region',{name:'共享账号',exact:true}).getByRole('button',{name:/^团队账号 GPT-/});
     await cards.nth(20).waitFor();
     assert.equal(await cards.count(),21);
     const groupBy=client.page.getByLabel('分组方式');
     await groupBy.selectOption('author');
     assert.equal(await cards.count(),21);
     await groupBy.selectOption('assignee');
   }
   await a.page.screenshot({path:join(dir,'directory.png'),scale:'css'});
   const status=a.page.getByRole('region',{name:'团队同步状态'});
   const toggle=status.getByRole('button',{name:'连接详情'});
   const facts=status.locator('dl');
   assert.equal(await facts.isVisible(),false);
   await status.screenshot({path:join(dir,'summary.png'),scale:'css'});
   await toggle.click();
   await facts.getByText('服务器',{exact:true}).waitFor();
   assert.equal(await toggle.getAttribute('aria-expanded'),'true');
   await status.screenshot({path:join(dir,'connection.png'),scale:'css'});
   // Exercise the container breakpoint without resizing the user's desktop.
   await status.evaluate(node=>{node.style.inlineSize='480px';});
   await status.screenshot({path:join(dir,'connection-narrow.png'),scale:'css'});
   assert(await status.evaluate(node=>node.scrollWidth<=node.clientWidth
      && node.querySelector('.team-status-sync').getBoundingClientRect().top>=
        node.querySelector('.team-status-lead').getBoundingClientRect().bottom));
   await status.evaluate(node=>{node.style.removeProperty('inline-size');});
   await toggle.click();
   assert.equal(await facts.isVisible(),false);
   await a.page.getByRole('button',{name:'成员与设备'}).click();
   const members=a.page.getByRole('dialog',{name:'成员与设备'});
   await members.waitFor();
   assert.equal(await members.locator('.ws-row').count(),3);
   await a.page.screenshot({path:join(dir,'members.png')});
   await click(members,'关闭');
   await a.page.evaluate(async()=>{
     const call=window.__TAURI_INTERNALS__.invoke;
     const ids=(await call('snapshot')).accounts.map(a=>a.id);
     // Force every profile due on 240 scheduler ticks (one hour of decisions).
     for(let i=0;i<240;i++)await call('refresh_accounts',{automatic:true,ids});
   });
   const done=await invoke(a.page,'read_team');
   assert.equal(done.diagnostics.profiles,0);
   assert.equal(done.accounts.length,21);
   console.log('PASS: 3 members, 21 shared profiles, keyless legacy association, 240 forced automatic ticks, zero profile checks');
   console.log(dir);
  }else{
  assert.notEqual(a.user,b.user);
  assert.notEqual(a.accounts[0].id,b.accounts[0].id);
  const first=a.accounts[0].team.remoteId, second=a.accounts[1].team.remoteId;
  assert.equal(first,b.accounts[0].team.remoteId);
  assert.equal((await invoke(b.page,'read_team')).accounts.length,5);
  const workspace=async c=>(await invoke(c.page,'read_team')).workspace;
  assert.equal((await workspace(b)).members.length,2);
  assert.equal((await workspace(b)).directory[first].level,2);
  const command=async(c,kind,props={})=>invoke(c.page,'workspace_action',{action:{kind,...props}});
  const request=async(c,kind,value='',target=b.user)=>command(c,kind,{accountId:first,version:(await workspace(c)).directory[first].version,value,target});
  await request(b,'claim');
  await until(async()=> (await workspace(a)).directory[first].claims.includes(b.user),'claim notification');
  await request(a,'assign');
  await until(async()=> (await workspace(b)).directory[first].assignee===b.user,'claim resolved');
  await assert.rejects(invoke(b.page,'workspace_copy',{id:first,field:'email'}),/未授权/);
  await until(async()=> (await workspace(a)).directory[first].assignee===b.user,'owner updated');
  await request(a,'access','3');
  await until(async()=> (await workspace(b)).directory[first].level===3,'read permission');
  await invoke(a.page,'local_codex_identity',{force:true});
  await until(async()=> (await workspace(b)).activity.some(row=>row.userId===a.user),'verified desktop sign-in');
  console.log('PASS: directory, approval, claim, separate access and verified desktop presence');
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
  await a.page.locator('.local-login-status').click();
  await until(async()=> (await local()).observed?.quota?.windows[0].usedPercent===17,'team desktop detection');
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
    await b.page.locator('.hub-team .team-usage').filter({hasText:'Lin近期选择'}).first().waitFor();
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
  await dialog.getByText(/其他成员近期选择或登录过此账号/).waitFor();
  assert(await dialog.getByRole('button',{name:'退出并自动登录'}).isDisabled());
  await dialog.getByRole('checkbox',{name:/我已确认/}).check();
  assert(await dialog.getByRole('button',{name:'退出并自动登录'}).isEnabled());
  await dialog.getByRole('button',{name:'取消'}).click();

  await b.page.keyboard.press('Escape');
  const added='new-personal@example.com';
  const extra=await invoke(a.page,'import_accounts',{input:added+'----fixture-password----',commit:true,options:null});
  const personal=extra.snapshot.accounts.find(row=>row.email===added);
  await command(a,'approve',{ids:[personal.id],versions:{[personal.id]:personal.editVersion}});
  await until(async()=> (await invoke(b.page,'read_team')).accounts.length===6,'directory-only addition');
  assert(!(await invoke(b.page,'snapshot')).accounts.some(row=>row.email===added));
  const hubSummary=b.page.locator('.ws-hub summary');
  if(await hubSummary.count()) await hubSummary.click();
  await b.page.locator('.ws-hub .ws-tile button').first().click();
  const remoteDetail=b.page.getByRole('dialog',{name:/团队详情/});
  await remoteDetail.waitFor();
  assert.equal(await remoteDetail.getByRole('button',{name:'一键登录'}).count(),0);
  await b.page.keyboard.press('Escape');
  const directoryOnly=(await invoke(b.page,'read_team')).accounts.find(row=>
    !b.accounts.some(local=>local.team?.remoteId===row.remoteId));
  assert(directoryOnly?.hasSecret);
  const sharedId=directoryOnly.remoteId;
  await until(async()=> (await workspace(a)).directory[sharedId],'published team ID');
  // A dirty draft must not silently borrow the newer revision from another device.
  await b.page.locator('.ws-hub .ws-tile-info').first().click();
  const tagInput=remoteDetail.getByRole('textbox',{name:'团队标记内容'});
  await tagInput.fill('本地草稿');
  const setRemoteTag=async value=>command(a,'tag',{
    accountId:sharedId,version:(await workspace(a)).directory[sharedId].version,value,
  });
  await setRemoteTag('远端标记');
  const reloadTag=remoteDetail.getByRole('button',{name:'载入最新标记'});
  await reloadTag.waitFor();
  assert.equal(await tagInput.inputValue(),'本地草稿');
  for(const name of ['保存标记','撤销标记']) assert(await remoteDetail.getByRole('button',{name}).isDisabled());
  await reloadTag.click();
  assert.equal(await tagInput.inputValue(),'远端标记');
  await tagInput.fill('双方确认');
  await remoteDetail.getByRole('button',{name:'保存标记'}).click();
  await until(async()=> (await workspace(a)).directory[sharedId]?.tag==='双方确认','saved reconciled tag');
  await b.page.keyboard.press('Escape');
  console.log('PASS: concurrent tag editing preserves the draft, rejects stale writes and reconciles');
  const allow=async value=>command(a,'access',{accountId:sharedId,version:(await workspace(a)).directory[sharedId].version,value,target:b.user});
  await allow('3');
  await invoke(a.page,'mark_team_usage',{id:personal.id});
  await refreshed(b,v=>v.usage.some(m=>m.accountId===sharedId)&&v.workspace.directory[sharedId].level===3);
  const tile=b.page.locator('.ws-hub .ws-tile').first();
  await tile.getByRole('button',{name:/一键登录 GPT-/}).click();
  const teamLogin=b.page.getByRole('dialog',{name:'一键登录团队账号'});
  await teamLogin.getByText(/其他成员近期选择或登录过此账号/).waitFor();
  const proceed=teamLogin.getByRole('button',{name:'退出并自动登录'});
  assert(await proceed.isDisabled());
  assert(await teamLogin.getByRole('button',{name:'取消'}).evaluate(button=>button===document.activeElement));
  await teamLogin.getByRole('checkbox').check();
  assert(await proceed.isEnabled());
  assert(!(await teamLogin.innerText()).includes('fixture-password'));
  await teamLogin.screenshot({path:join(dir,'team-login.png'),scale:'css'});
  await teamLogin.getByRole('button',{name:'取消'}).click();
  // Exercise the native command only with a deliberately invalid device.
  // Do not launch an actual browser or sign out the desktop during smoke tests.
  await assert.rejects(invoke(b.page,'switch_team_desktop_account',{
    id:sharedId,revision:directoryOnly.revision,device:'invalid-test-device'
  }),/团队账号或权限已变化/);
  const number=(await workspace(b)).directory[sharedId].number;
  await teamPage(b.page);
  await click(b.page,'团队账号 GPT-'+String(number).padStart(3,'0'));
  await remoteDetail.getByRole('button',{name:'一键登录',exact:true}).click();
  await teamLogin.waitFor();
  await allow('2');
  await teamLogin.getByText(/访问权限已变化/).waitFor();
  assert(await proceed.isDisabled());
  await teamLogin.getByRole('button',{name:'取消'}).click();
  await b.page.keyboard.press('Escape');
  assert(!(await invoke(b.page,'snapshot')).accounts.some(row=>row.email===added));
  await mark(a,0);
  console.log('PASS: authorized team-only switch entry, warning, cancellation and live revocation, no local copy');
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
  assert.equal(remapped.accounts[0].team?.remoteId??remapped.accounts[0].teamUsageId,first);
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
  await command(b,'leave');
  const afterLeave=await invoke(b.page,'snapshot');
  assert(!afterLeave.team.configured&&!afterLeave.team.accounts.length);
  assert.equal(afterLeave.accounts.length,5);
  assert(!afterLeave.accounts.some(row=>row.email===added));
  console.log('PASS: no personal import and clean departure');
  console.log('PASS: two vaults, selective sync, shared marker, soft warning, switching, lock, restart, restored backup, role change, independent device revocation');
  }
} finally {
  for (const browser of browsers) await browser.close().catch(()=>{});
  for (const child of children.reverse()) await stop(child);
}
