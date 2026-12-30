import assert from 'node:assert/strict';
import {existsSync, readFileSync, readdirSync, writeFileSync, mkdirSync} from 'node:fs';
import {join, resolve, sep} from 'node:path';
import {fileURLToPath} from 'node:url';

export function prepare(data) {
  const root=resolve(fileURLToPath(new URL('../.qa', import.meta.url)));
  assert(resolve(data).startsWith(root+sep+'desktop-'));
  assert.equal(readFileSync(join(data,'codex-path.txt'),'utf8'),process.execPath);
  const trap="require('node:fs').writeFileSync("+JSON.stringify(join(data,'unexpected-rpc'))+",'1')";
  for(const name of readdirSync(join(data,'codex'))){
    assert.match(name,/^[a-f0-9-]{36}$/);
    writeFileSync(join(data,'codex',name,'app-server'),trap);
  }
  mkdirSync(join(data,'default-codex'),{recursive:true});
  writeFileSync(join(data,'default-codex','app-server'),trap);
}

export async function verify(page,data){
  const button=name=>page.getByRole('button',{name,exact:true});
  const invoke=(cmd,args={})=>page.evaluate(([cmd,args])=>window.__TAURI_INTERNALS__.invoke(cmd,args),[cmd,args]);
  const initial=await invoke('snapshot');
  assert(!('codexPath' in initial));
  const row=n=>initial.accounts.find(a=>a.number==='GPT-00'+n);
  assert(row(1).desktopSaved && row(1).linkProfile);
  assert(!row(3).desktopSaved && row(3).linkProfile);
  const args=n=>({id:row(n).id,vaultGeneration:initial.vaultGeneration,editVersion:row(n).editVersion});
  assert.equal(await invoke('monitor_desktop',{automatic:false}),null);
  await assert.rejects(invoke('refresh_saved_desktop',{...args(1),automatic:true}),/监控分配/);
  await assert.rejects(invoke('refresh_saved_desktop',{...args(3),automatic:false}),/授权/);
  await assert.rejects(invoke('run_fingerprint_test',{id:row(3).id,generation:initial.vaultGeneration}),/授权/);
  await assert.rejects(invoke('refresh_saved_desktop',{...args(1),automatic:false,vaultGeneration:initial.vaultGeneration+1}),/锁定/);
  assert(!existsSync(join(data,'unexpected-rpc')));
  console.log('PASS: no executable discovery, missing desktop authorization cannot fall back to old bindings, scope and stale generation enforced');
  // Intercept all browser/model/usage operations before opening a dialog.
  await page.evaluate(()=>{
    const real=window.fetch.bind(window);
    const reply=value=>new Response(JSON.stringify(value),{headers:{'Content-Type':'application/json','Tauri-Response':'ok'}});
    window.pendingProbes={}; window.checked=[]; window.cancelled=[];
    window.fetch=async(url,options)=>{
      const cmd=String(url).split('/').pop();
      if(cmd==='fresh_default') {
        window.freshNow=JSON.parse(options.body).options;
        return reply('模拟立即换新');
      }
      if(cmd==='desktop_authorization')return reply({supported:true,current:false,saved:!!window.canSwitch,instance:false,valid:!!window.canSwitch});
      if(cmd==='quick_desktop'){
        window.authorization=JSON.parse(options.body).request;
        if(window.authorization.action==='switch')return reply(window.restoreSwitch ? {outcome:'restored',message:'模拟恢复原账号'} : '模拟换号完成');
        await new Promise(resolve=>{window.finishAuth=resolve;});
        return reply('已授权');
      }
      if(cmd==='cancel_codex_login'){window.cancelled.push('auth');window.finishAuth();return reply(true);}
      if(cmd==='refresh_saved_desktop'){
        const {id}=JSON.parse(options.body);
        window.checked.push(id);
        if(window.simulateWait)window.waitingAccount=id;
        return reply(true);
      }
      if(cmd==='snapshot' && window.waitingAccount){
        const book=await (await real(url,options)).json();
        const row=book.accounts?.find(a=>a.id===window.waitingAccount);
        if(row)row.upstreamRetryAt=Math.floor(Date.now()/1000)+900;
        return reply(book);
      }
      if(cmd==='run_fingerprint_test'){
        const {id}=JSON.parse(options.body);
        await new Promise(resolve=>{window.pendingProbes[id]=resolve;});
        delete window.pendingProbes[id];
        return reply(null);
      }
      if(cmd==='cancel_fingerprint_test'){
        const {id}=JSON.parse(options.body);
        window.cancelled.push(id);window.pendingProbes[id]();return reply(true);
      }
      return real(url,options);
    };
  });
  await button('账号枢纽').click();
  await page.locator('.detailed-filters summary').click();
  await button('恢复默认').click();
  await page.keyboard.press('Escape');
  // Use the same client entry points, but never touch the real Codex profile.
  const fresh=button('盯冻按钮');
  const modal=page.getByRole('dialog',{name:'盯冻按钮',exact:true});
  const slider=modal.getByRole('slider',{name:'清理强度'});
  const selectMode=name=>modal.getByRole('radio',{name,exact:true}).check();
  const hold=name=>button(name).click({delay:2120});
  await fresh.click();
  assert.equal(await slider.inputValue(),'0');
  await slider.press('End');
  assert(await modal.getByRole('radio',{name:'立即换新'}).isChecked());
  assert(await modal.getByRole('radio',{name:'每次换号'}).isDisabled());
  await modal.getByRole('button',{name:'Cookie',exact:true}).click();
  assert(await modal.getByRole('radio',{name:'下次换号'}).isChecked());
  assert.equal(await slider.inputValue(),'2');
  await modal.screenshot({path:join(data,'..','global-fresh.png'),animations:'disabled'});
  await button('打开保护罩').click();
  await button('下次换号时换新').waitFor();
  await modal.screenshot({path:join(data,'..','global-fresh-open.png'),animations:'disabled'});
  await button('下次换号时换新').click();
  assert.equal(await page.locator('.fresh-trigger').getAttribute('data-active'),'false');
  await hold('下次换号时换新');
  await button('取消下次换新').waitFor();
  await modal.screenshot({path:join(data,'..','global-fresh-running.png')});
  await page.keyboard.press('Escape');
  await page.evaluate(()=>{window.canSwitch=true;window.restoreSwitch=true;});
  await button('查看 GPT-001 详情').click();
  await button('一键切换').click();
  const once=page.getByRole('checkbox',{name:/本次按新设备切换/});
  await once.waitFor();
  assert(await once.isChecked());
  await button('确认切换').click();
  await page.getByText('模拟恢复原账号',{exact:true}).waitFor();
  assert.deepEqual(await page.evaluate(()=>window.authorization.fresh),{cache:true,installation:true,cookies:true,storage:false});
  assert.equal(await page.locator('.fresh-trigger').getAttribute('data-active'),'true');
  await page.evaluate(()=>{window.restoreSwitch=false;});
  await button('确认切换').click();
  await page.getByRole('dialog',{name:'账号详情'}).waitFor();
  await page.keyboard.press('Escape');
  await fresh.waitFor();
  assert.equal(await fresh.getAttribute('data-active'),'false');
  await fresh.click();
  await selectMode('每次换号');
  await slider.press('Home');
  await button('打开保护罩').click();
  await hold('启用每次换新');
  await button('关闭自动换新').waitFor();
  await page.keyboard.press('Escape');
  await fresh.click();
  assert(await modal.getByRole('radio',{name:'每次换号'}).isChecked());
  await button('关闭自动换新').click();
  await selectMode('立即换新');
  await button('打开保护罩').click();
  await hold('确认立即换新');
  await button('返回待机').waitFor();
  assert.deepEqual(await page.evaluate(()=>window.freshNow),{cache:false,installation:true,cookies:false,storage:false});
  await page.keyboard.press('Escape');
  await modal.waitFor({state:'hidden'});
  await page.evaluate(()=>{window.canSwitch=false;});
  console.log('PASS: global fresh options, simulated immediate reset, restored switch, one-shot consumption and recurring mode');
  // A disabled switch must explain the same cause to pointer and assistive users.
  await button('查看 GPT-005 详情').click();
  await button('标记不可用').click();
  await page.getByRole('dialog').getByText('不可用',{exact:true}).first().waitFor();
  await page.keyboard.press('Escape');
  await button('仪表盘').click();
  const serial=page.locator('.pass-mount .pass-front .pass-id small');
  await serial.waitFor();
  for(let i=0;i<initial.accounts.length && await serial.textContent()!=='GPT-005';i++){
    await button('下一张账号卡').click();
  }
  assert.equal(await serial.textContent(),'GPT-005');
  await button('翻转账号卡').focus();
  await page.keyboard.press('Space');
  const quick=button('快捷切换账号');
  await quick.waitFor();
  assert(await quick.isDisabled());
  const reason=await quick.getAttribute('data-hint');
  assert.match(reason,/已停用/);
  assert.equal(await quick.getAttribute('aria-description'),reason,'missing disabled switch description');
  console.log('PASS: disabled quick switch exposes the same reason in the hint and accessible description');
  await button('账号枢纽').click();
  await button('查看 GPT-003 详情').click();
  assert(await button('发送指纹测试').isDisabled());
  await button('授权 Codex').click();
  await page.waitForFunction(()=>!!window.finishAuth);
  assert.equal(await page.evaluate(()=>window.authorization.action),'authorize');
  assert.equal(await page.evaluate(()=>window.authorization.fresh),undefined);
  await button('转到后台').click();
  for(const n of [1,2]){
    await button('查看 GPT-00'+n+' 详情').click();
    await button('发送指纹测试').click();
    await button('取消测试').waitFor();
    if(n===1)await button('刷新额度').click();
    await page.keyboard.press('Escape');
  }
  await page.waitForFunction(()=>Object.keys(window.pendingProbes).length===2 && window.checked.length===1);
  assert.deepEqual(await page.evaluate(()=>window.checked),[row(1).id]);
  await button('查看 GPT-001 详情').click();
  await button('取消测试').click();
  await page.waitForFunction(()=>Object.keys(window.pendingProbes).length===1);
  await page.keyboard.press('Escape');
  assert.deepEqual(await page.evaluate(()=>window.cancelled),[row(1).id]);
  await button('查看 GPT-003 号授权').click();
  await button('取消操作').click();
  await page.waitForFunction(()=>window.cancelled.includes('auth'));
  assert.deepEqual(await page.evaluate(()=>Object.keys(window.pendingProbes)),[row(2).id]);
  await page.evaluate(()=>Object.values(window.pendingProbes).forEach(resolve=>resolve()));
  assert(!existsSync(join(data,'unexpected-rpc')));
  console.log('PASS: two single fingerprint tests and quota sampling during background authorization, independent cancellation');
  await page.keyboard.press('Escape');
  await button('查看 GPT-001 详情').click();
  await page.evaluate(()=>{window.simulateWait=true;});
  const detail=page.getByRole('dialog',{name:'账号详情'});
  const action=name=>detail.getByRole('button',{name,exact:true});
  await action('刷新额度').click();
  await detail.getByText(/上游要求等待，.*后可重试/).first().waitFor();
  for(const name of ['刷新额度','刷新订阅','一键切换','发送指纹测试']){
    assert(await action(name).isDisabled(),name);
  }
  assert(await action('解除本机授权').isEnabled());
  await page.keyboard.press('Escape');
  await button('查看 GPT-002 详情').click();
  assert(await action('刷新额度').isEnabled());
  assert(await action('发送指纹测试').isEnabled());
  console.log('PASS: synthetic retry deadline blocks online actions, retains cleanup and leaves other accounts available');
}
