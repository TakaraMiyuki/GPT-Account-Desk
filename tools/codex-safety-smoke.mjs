// No real profile, login URL, external model or Desktop switch is used.
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, readdirSync, unlinkSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

function assertSynthetic(data) {
  const qa = resolve(dirname(fileURLToPath(import.meta.url)), '../.qa');
  assert(resolve(data).startsWith(qa + sep + 'desktop-'));
  assert.equal(readFileSync(join(data,'codex-path.txt'),'utf8'),process.execPath);
}
export function prepare(data) {
  assertSynthetic(data);
  const profiles = join(data,'codex');
  for (const name of readdirSync(profiles)) {
    assert.match(name,/^[a-f0-9-]{36}$/);
    const path = join(profiles,name,'app-server');
    const original = readFileSync(path,'utf8');
    const hook = String.raw`
    const mode = fs.existsSync('case') ? fs.readFileSync('case','utf8') : '';
    fs.appendFileSync('../../rpc.jsonl',JSON.stringify([scenario.index,method])+'\n');
    if(method==='account/logout') {
      if(mode==='slow') {
        fs.writeFileSync('inside-logout','1');
        const signal=new Int32Array(new SharedArrayBuffer(4));
        for(let i=0;i<1200&&!fs.existsSync('release');i++) Atomics.wait(signal,0,0,25);
      }
      if(mode==='ambiguous') return console.log(JSON.stringify({id,error:{code:-32603,message:'unavailable'}}));
    }
    if(method==='account/read' && mode==='refresh-failure') {
      console.error('Failed to refresh token status=503 Service Unavailable');
      return console.log(JSON.stringify({id,error:{code:-32603,message:'workspace routing discovery unauthorized (401)'}}));
    }
    if(method==='account/read' && ['missing','other','multi','first-workspace','next-workspace','duplicate'].includes(mode)) {
      const userId=mode==='missing'?undefined:mode==='other'?'synthetic_changed_id':mode==='duplicate'?'user_fixture_0':'user_fixture_'+scenario.index;
      const workspaces=mode==='multi'?['first','next']:undefined;
      const workspaceId=mode.endsWith('-workspace')?mode.split('-')[0]:undefined;
      return console.log(JSON.stringify({id,result:{account:{type:'chatgpt',email:scenario.email},userId,workspaces,workspaceId}}));
    }
    if(method==='account/rateLimits/read' && mode==='quota') {
      return console.log(JSON.stringify({id,error:{code:-32603,message:'401 Unauthorized'}}));
    }
    if(method==='account/rateLimits/read' && mode==='changed-during-check') {
      fs.writeFileSync('case','other');
      const primary={usedPercent:99,windowDurationMins:300};
      return console.log(JSON.stringify({id,result:{rateLimits:{planType:'pro',primary}}}));
    }
    `;
    assert(original.includes('let result = {};'));
    writeFileSync(path,original.replace('let result = {};',hook+'\nlet result = {};'));
  }
}

export async function verify(page,data,master) {
  assertSynthetic(data);
  const invoke = (cmd,args) => page.evaluate(([name,params])=>window.__TAURI_INTERNALS__.invoke(name,params),[cmd,args]);
  const snap = () => invoke('snapshot');
  const start = await snap();
  assert.equal(start.codexPath,process.execPath);
  assert.equal(start.accounts.length,5);
  assert(start.accounts.every(row => row.email.endsWith('@example.com')));
  const id = index => start.accounts[index].id;
  const get = async index => (await snap()).accounts.find(row => row.id === id(index));
  const folder = i => join(data,'codex',start.accounts[i].linkProfile);
  const touch = (i,mode) => writeFileSync(join(folder(i),'case'),mode);
  const rpc = join(data,'rpc.jsonl');
  const events = method => !existsSync(rpc) ? [] : readFileSync(rpc,'utf8').trim().split(/\r?\n/).map(line=>JSON.parse(line))
    .filter(([,call])=>call===method).map(([index])=>index);
  const wait = async (fn,reason) => {
    for(let i=0;i<180;i++) { if(await fn()) return; await page.waitForTimeout(80); }
    throw Error(reason);
  };
  const button = (name,scope=page) => scope.getByRole('button',{name,exact:true});
  const select = name => page.getByRole('combobox',{name,exact:true});
  const detail = page.getByRole('dialog',{name:'账号详情',exact:true});
  const refresh = (indexes,automatic=false) => invoke('refresh_accounts',{ids:indexes.map(id),automatic});
  const check = async (i,mode) => {touch(i,mode);await refresh([i]);return (await get(i)).observed;};
  const unlock = async () => {
    await page.getByLabel('主密码',{exact:true}).fill(master);
    await button('解锁').click();
    await page.locator('.local-login-status').waitFor();
  };
  const lock = async () => {
    await button('锁定账号库').click();
    await page.getByLabel('主密码',{exact:true}).waitFor();
  };
  const saveSettings = async () => {
    for (let attempt = 0; attempt < 80; attempt++) {
      const save = button('保存设置');
      if (await save.count() && await save.isEnabled()) {
        try { await save.click({timeout: 500}); return; } catch {}
      }
      await page.waitForTimeout(100);
    }
    throw Error('settings save button did not become clickable');
  };
  const stats = {};
  await page.waitForTimeout(900);
  assert.deepEqual(start.settings.autoRefreshAccounts,[]);
  await refresh([0,1,2,3],true);
  assert.deepEqual(events('initialize'),[]);
  await button('设置').click();
  await page.getByText(/未选择账号，后台检查为零/).waitFor();
  const tempRow=page.locator('.settings-row').filter({hasText:'Codex 临时实例'});
  await button('清理临时实例',tempRow).click();
  await button('取消',tempRow).click();
  await button('清理临时实例',tempRow).click();
  await button('确认清理',tempRow).click();
  await tempRow.getByText(/已清理 0 个临时实例/).waitFor({timeout:5000});
  const targets = page.getByRole('group',{name:'指定后台检查账号'});
  await targets.getByRole('checkbox',{name:/GPT-001/}).check();
  await saveSettings();
  await wait(async()=> (await get(0)).observed.state==='connected','only selected target should refresh');
  assert.deepEqual(events('initialize'),[0]);
  await refresh([0,1,2,3],true);
  assert.deepEqual(events('initialize'),[0]);
  await targets.getByRole('checkbox',{name:/GPT-001/}).uncheck();
  await saveSettings();
  await wait(async()=>(await snap()).settings.autoRefreshAccounts?.length===0,'empty scope');
  await select('Codex 代理变量').selectOption('off');
  await saveSettings();
  await button('保存设置').waitFor({state:'detached'});
  await page.locator('.proxy-report').scrollIntoViewIfNeeded();
  await page.screenshot({path:join(data,'settings.png'),animations:'disabled'});
  await page.getByText(/当前来源 · 已关闭传递/).waitFor();
  await lock();await unlock();
  assert.deepEqual((await snap()).settings.autoRefreshAccounts,[]);
  assert.equal((await snap()).settings.codexProxy,'off');
  assert.deepEqual(events('initialize'),[0]);
  await refresh([1,2,3]);
  assert.equal((await get(3)).observed.state,'reauth');
  await refresh([3]);
  assert.deepEqual(events('initialize').sort(),[0,1,2,3]);
  stats.selection = {empty:0,single:1,manual:[1,2,3],repeatedRejection:0};
  console.log('PASS: empty and selected scopes, manual refresh, saved proxy mode and lock recovery');

  await button('账号枢纽').click();
  // The legacy fixture has a saved tag filter showing only the first account.
  await page.locator('.detailed-filters summary').click();
  await button('恢复默认',page.getByRole('region',{name:'详细筛选',exact:true})).click();
  await page.keyboard.press('Escape');
  // Use an unlinked account for switch guards. Disabling a linked one
  // would log it out before the identity and interrupted-logout tests.
  assert(!(await get(4)).linkProfile);
  await button('查看 GPT-005 详情').click();
  const toggle = button('授权 Codex',detail);
  const guard = {id:id(4),editVersion:(await get(4)).editVersion,vaultGeneration:(await snap()).vaultGeneration,tasksConfirmed:false};
  const refused = async expected => {
    const reason = await invoke('switch_desktop_account',guard).then(()=>'',e=>String(e));
    assert.match(reason,expected);
  };
  const quickRefused = async expected => {
    const request = {...guard, editVersion:(await get(4)).editVersion, action:'switch',
      attempt:crypto.randomUUID(), waitForIdle:false, automatic:false};
    const reason = await invoke('quick_desktop',{request}).then(()=>'',e=>String(e));
    assert.match(reason,expected);
  };

  const checkAccessRow=async count=>{
    const buttons=detail.locator('.dossier-access button');
    assert.equal(await buttons.count(),count);
    assert(await buttons.evaluateAll(nodes=>nodes.every(b=>
      b.offsetTop===nodes[0].offsetTop && Math.abs(b.offsetWidth-nodes[0].offsetWidth)<=1 &&
      b.scrollWidth<=b.clientWidth+1
    )), 'Desktop access actions must fit in one equal-width row');
  };
  await refused(/任务状态/);
  await checkAccessRow(2);
  await button('管理本机授权',detail).click();
  const prompt = page.getByRole('dialog',{name:'自动切换 Codex 账号'});
  await prompt.waitFor();
  assert(await button('取消',prompt).evaluate(b=>b===document.activeElement));
  await prompt.getByText('高级选项',{exact:true}).click();
  assert(await button('退出并自动登录',prompt).isDisabled());
  assert(await button('授权 Codex',prompt).isEnabled());
  await prompt.getByText('首次需授权',{exact:true}).waitFor();
  assert(await prompt.getByRole('checkbox',{name:/本次使用临时空白实例/}).isDisabled());
  assert(await button('导入 auth.json',prompt).isEnabled());
  assert(await button('授权 Codex',prompt).isEnabled());
  await page.screenshot({path:join(data,'prompt.png'),animations:'disabled'});
  await button('取消',prompt).click();
  // A marker exercises removal even if an old DPAPI cache cannot be decoded.
  // Neither a default session nor an independent window is started here.
  const localDir=join(data,'desktop-local');
  mkdirSync(localDir,{recursive:true});
  const cached=join(localDir,id(4)+'.dpapi');
  writeFileSync(cached,'mock-indicator-only');
  await button('管理本机授权',detail).click();
  await button('解除本机授权',prompt).click();
  const revoke=page.getByRole('dialog',{name:'解除本机授权',exact:true});
  await button('返回',revoke).click();
  assert(existsSync(cached));
  await button('解除本机授权',prompt).click();
  await button('确认解除',revoke).click();
  await wait(async()=>!existsSync(cached),'manual revoke must clear the cache');
  await revoke.getByText(/已解除该账号的本机桌面授权/).waitFor();
  await button('关闭',revoke).last().click();
  writeFileSync(cached,'mock-indicator-only');
  await button('冻结账号',detail).click();
  await button('确认冻结').click();
  await detail.getByText('冻结中',{exact:true}).waitFor();
  await wait(async()=>!existsSync(cached),'freeze without a CLI must clear the cache');
  assert(!(await get(4)).desktopRevokePending);
  await button('解除冻结',detail).click();
  await wait(async()=> (await get(4)).availability!=='frozen','thaw after revoke');
  assert(!(await get(4)).desktopSaved);
  // An unrecognizable file must remain intact, with the account frozen and a
  // visible retry action. Never probe a real desktop process in this test.
  const isolated=join(localDir,'instances',id(4),'home');
  mkdirSync(isolated,{recursive:true});
  const unknown=join(isolated,'auth.json');
  writeFileSync(unknown,'unrecognized-fixture');
  await button('冻结账号',detail).click();
  await button('确认冻结').click();
  await detail.getByText(/本机桌面授权待解除/).waitFor();
  assert((await get(4)).desktopRevokePending);
  await checkAccessRow(3);
  await button('解除本机授权',detail).click();
  await button('确认解除',revoke).click();
  await prompt.getByText(/本机授权未完全解除/).waitFor();
  assert.equal(readFileSync(unknown,'utf8'),'unrecognized-fixture');
  await button('取消',prompt).click();
  unlinkSync(unknown);
  await button('解除冻结',detail).click();
  await wait(async()=> (await get(4)).availability!=='frozen','thaw after pending cleanup');
  console.log('PASS: manual revoke, cancellation, freeze without CLI and unresolved authorization retry');
  await button('标记不可用',detail).click();
  await detail.getByText('不可用',{exact:true}).waitFor();
  assert(await toggle.isDisabled());
  await refused(/已停用/);
  await quickRefused(/停用/);
  await button('管理本机授权',detail).click();
  await prompt.waitFor();
  await prompt.getByText('高级选项',{exact:true}).click();
  assert(await button('授权 Codex',prompt).isDisabled());
  assert(await button('授权并打开',prompt).isDisabled());
  await button('取消',prompt).click();
  console.log('PASS: browser fallback requires task confirmation and blocks disabled accounts in UI and Rust');
  await refresh([4]);
  assert.deepEqual(events('initialize').sort(),[0,1,2,3]);
  await page.keyboard.press('Escape');
  await button('仪表盘').click();
  const serial = page.locator('.pass-mount .pass-front .pass-id small');
  await serial.waitFor();
  for(let i=0;i<start.accounts.length && await serial.textContent()!=='GPT-005';i++) {
    await button('下一张账号卡').click();
  }
  assert.equal(await serial.textContent(),'GPT-005');
  await button('翻转账号卡').focus();
  await page.keyboard.press('Space');
  const quick = button('快捷切换账号');
  await quick.waitFor();
  assert(await quick.isDisabled());
  assert.match(await quick.getAttribute('aria-description'),/已停用/);
  assert.equal(await prompt.count(),0);
  await button('账号枢纽').click();
  await button('查看 GPT-005 详情').click();
  await button('确认可用',detail).click();
  await wait(async()=>await toggle.isEnabled(),'restore availability');
  await refused(/已更改/);
  await page.keyboard.press('Escape');
  assert.deepEqual(events('account/logout'),[]);
  assert(!existsSync(join(data,'default-codex','local-launches.txt')));
  stats.guards = ['unknown','disabled-detail','disabled-shortcut','disabled-backend','stale','cancelled'];
  console.log('PASS: disabled detail, shortcut and backend, stale target, cancel focus, no actual Desktop action');
  await checks();
  writeFileSync(join(data,'safety-results.json'),JSON.stringify(stats,null,2));
  async function checks() {
    const timestamp = new Date().toISOString();
    for (const [name,creator,amount] of [['old','user_fixture_0',1111],['new','synthetic_changed_id',2222]]) {
      const cases = [
        {timestamp,type:'session_meta',payload:{id:'qa_'+name,account_scoped:true,creator_user_id:creator}},
        {timestamp,type:'token_usage_record',payload:{response_id:'qa_output_'+name,model:'fixture-only',
          usage:{input_tokens:amount,cached_input_tokens:0,output_tokens:0}}},
      ];
      writeFileSync(join(data,'fixture-sessions-mixed','rollout-qa-'+name+'.jsonl'),cases.map(item=>JSON.stringify(item)).join('\n')+'\n');
    }
    async function totals() {
      const report = await invoke('local_usage',{mode:'force',query:{from:null,account:null,unassigned:false,model:null,hourly:false,page:0}});
      return [report.files,report.totals.requests,report.totals.tokens,report.accounts[id(0)]?.tokens,
        report.unassigned.tokens,report.accounts[id(2)]?.tokens];
    }
    stats.before = await totals();
    assert.deepEqual(stats.before,[6,7,6833,2311,4442,80]);
    for (const mode of ['other','missing','multi']) {
      const before = events('account/rateLimits/read').length;
      const observation = await check(0,mode);
      assert.equal(observation.state,'identityMismatch');
      assert.equal(observation.userId,'user_fixture_0');
      assert.equal(events('account/rateLimits/read').length,before);
      assert.deepEqual(await totals(),stats.before);
    }
    assert.equal((await check(0,'first-workspace')).state,'connected');
    assert.equal((await check(0,'next-workspace')).state,'identityMismatch');
    stats.after = await totals();
    assert.deepEqual(stats.after,stats.before);
    assert.equal((await check(0,'first-workspace')).state,'connected');
    assert.equal((await check(1,'duplicate')).state,'identityMismatch');
    assert.equal((await check(1,'')).state,'connected');
    const previous = (await get(1)).observed;
    const switched = await check(1,'changed-during-check');
    assert.equal(switched.state,'identityMismatch');
    assert.match(switched.detail,/登录已变化/);
    for (const field of ['userId','plan','lastSuccessAt','onlineVerifiedAt','quota']) {
      assert.deepEqual(switched[field],previous[field]);
    }
    const stillPaused = await check(1,'quota');
    assert.equal(stillPaused.state,'identityMismatch');
    assert.equal((await check(1,'')).state,'connected');
    const recovered = (await get(1)).observed;
    const denied = await check(1,'quota');
    assert.equal(denied.state,'unreachable');
    assert.match(denied.detail,/额度请求被拒绝/);
    assert.equal(denied.lastSuccessAt,recovered.lastSuccessAt);
    assert.deepEqual(denied.quota,recovered.quota);
    const mixed = await check(2,'refresh-failure');
    assert.equal(mixed.state,'unreachable');
    assert.match(mixed.detail,/刷新服务暂不可用|工作区路由/);
    const prior = events('initialize').length;
    await refresh([1,2,3],true);
    assert.equal(events('initialize').length,prior);
    assert.equal((await check(2,'')).state,'connected');
    stats.usageCases = ['changed','missing','ambiguous','workspace','duplicate','changed-during-check','recovered'];
    console.log('PASS: stable 6-file/7-request accounting, quota-only rejection and temporary refresh');

    const local = join(data,'default-codex');
    const limits = {planType:'plus',primary:{usedPercent:19,windowDurationMins:300,resetsAt:Math.floor(Date.now()/1000)+3600}};
    const beforeLogin = {email:'haven@example.com',userId:'user_haven',limits};
    const setLogin = value => writeFileSync(join(local,'login.json'),JSON.stringify(value));
    setLogin({...beforeLogin,switchTo:{email:'other@example.com',userId:'user_other'}});
    const status = page.locator('.local-login-status');
    await status.click();
    await status.getByText(/登录已变化/).waitFor();
    assert.equal((await get(4)).observed,null);
    assert.equal(await page.locator('[data-local-login=true]').count(),0);
    setLogin({email:beforeLogin.email,limits});
    await status.click();
    await status.getByText('GPT-005',{exact:true}).waitFor();
    assert.equal((await get(4)).observed.identityUnverified,true);
    await page.locator('tbody tr').filter({hasText:'haven@example.com'}).getByText('仅匹配邮箱',{exact:true}).waitFor();
    assert.equal(await page.locator('[data-local-login=true]').count(),0);
    setLogin(beforeLogin);
    await status.click();
    await status.getByText('GPT-005',{exact:true}).waitFor();
    await page.locator('[data-local-login=true]').first().waitFor();
    assert.equal((await get(4)).observed.userId,'user_haven');
    assert.equal(readFileSync(join(local,'local-launches.txt'),'utf8'),'xxx');
    console.log('PASS: no stale identity persisted, highlight only after explicit verified check');

    // Lock the vault while the mock app-server is processing account/logout.
    await button('查看 GPT-001 详情').click();
    touch(0,'slow');
    await detail.locator('.cli-options summary').click();
    await button('断开 Codex',detail).click();
    await button('断开连接',page.getByRole('dialog',{name:'断开 Codex'})).click();
    await wait(()=>existsSync(join(folder(0),'inside-logout')),'pending logout');
    const intent = await get(0);
    assert(intent.pendingDisconnect && !intent.observed);
    await page.keyboard.press('Escape');
    await lock();
    writeFileSync(join(folder(0),'release'),'1');
    await wait(()=>!existsSync(folder(0)),'logout and cleanup');
    await unlock();
    const finished = await get(0);
    assert(!finished.linkProfile && !finished.pendingDisconnect && !finished.observed);
    assert.deepEqual(events('account/logout'),[0]);
    assert(existsSync(folder(1)));
    console.log('PASS: lock during logout, absent profile reconciled on unlock, neighbor preserved');

    // A failed logout may have reached the server. Require local-only confirmation.
    touch(1,'ambiguous');
    const disconnect = recovery => invoke('disconnect_codex',{id:id(1),profile:start.accounts[1].linkProfile,recovery});
    await assert.rejects(disconnect(null),/无法确认断开/);
    await lock(); await unlock();
    const pending = await get(1);
    assert(pending.pendingDisconnect && !pending.observed && existsSync(folder(1)));
    await assert.rejects(disconnect(null),/状态已变化/);
    const launches = events('initialize').length;
    await refresh([1]);
    assert.equal(events('initialize').length,launches);
    await button('账号枢纽').click();
    await button('查看 GPT-002 详情').click();
    await button('清理本地关联',detail).click();
    await button('仅清理本地关联').click();
    await wait(async()=>!(await get(1)).linkProfile,'manual cleanup');
    assert(!existsSync(folder(1)) && existsSync(folder(2)) && existsSync(folder(3)));
    assert.deepEqual(events('account/logout'),[0,1]);
    stats.logoutTargets = events('account/logout');
    assert.equal(readFileSync(join(local,'local-launches.txt'),'utf8'),'xxx');
    stats.localStarts = 3;
    console.log('PASS: interrupted logout is never replayed, explicit cleanup leaves adjacent profiles intact');
  }
}
