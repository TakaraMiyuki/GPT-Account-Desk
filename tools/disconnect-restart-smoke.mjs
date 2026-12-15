import assert from 'node:assert/strict';
import {existsSync, readFileSync, writeFileSync} from 'node:fs';
import {join,resolve,dirname,sep} from 'node:path';
import {fileURLToPath} from 'node:url';
import {chromium} from 'playwright-core';

const [phase,data,port,stage] = process.argv.slice(2);
const scripts = dirname(fileURLToPath(import.meta.url));
const qa = resolve(scripts,'../.qa');
assert(resolve(data).startsWith(qa+sep+'desktop-restart-'));
assert.equal(readFileSync(join(data,'codex-path.txt'),'utf8'),process.execPath);
const master = readFileSync(join(scripts,'desktop-smoke.mjs'),'utf8').match(/const master = '([^']+)'/)[1];
assert(master.startsWith('Synthetic'));
const profile = readFileSync(join(data,'atlas-fixture-profile.txt'),'utf8');
assert.match(profile,/^[a-f0-9-]{36}$/);
const home = join(data,'codex',profile);
const flag = name => existsSync(join(data,name));
const pause = ms => new Promise(done=>setTimeout(done,ms));
const wait = async (predicate,name) => {
  for(let i=0;i<180;i++) { if(await predicate()) return; await pause(80); }
  throw Error('Timed out waiting for '+name);
};
if (phase==='prepare') {
  assert(!flag('events'));
  writeFileSync(join(data,'stage'),stage);
  writeFileSync(join(home,'app-server'),String.raw`
    const fs=require('node:fs');
    const stage=fs.readFileSync('../../stage','utf8');
    require('node:readline').createInterface({input:process.stdin}).on('close',()=>process.exit(0)).on('line',line=>{
      const {id,method}=JSON.parse(line);
      if (!id) return;
      fs.appendFileSync('../../events',method+'\n');
      const reply=()=>console.log(JSON.stringify({id,result:{}}));
      if (method==='initialize' && stage==='before-logout') return;
      if (method!=='account/logout') return reply();
      const timer=setInterval(()=>{
        if (!fs.existsSync('../../reply')) return;
        clearInterval(timer);reply();
      },40);
    });`);
  process.exit(0);
}
assert.equal(resolve(process.env.CODEX_HOME),join(data,'default-codex'));
const endpoint='http://127.0.0.1:'+port;
await wait(async()=>{try{return (await (await fetch(endpoint+'/json/list')).json()).some(t=>t.url.includes('tauri.localhost'));}catch{return false;}},'isolated WebView');
const browser=await chromium.connectOverCDP(endpoint);
try {
  // The debugging endpoint can report the target before Playwright sees its page.
  let page;
  await wait(()=>{
    page=browser.contexts().flatMap(c=>c.pages()).find(tab=>tab.url().includes('tauri.localhost'));
    return !!page;
  },'isolated Tauri page');
  const invoke=(cmd,args)=>page.evaluate(([name,a])=>window.__TAURI_INTERNALS__.invoke(name,a),[cmd,args]);
  const events=()=>flag('events')?readFileSync(join(data,'events'),'utf8').trim().split(/\r?\n/):[];
  const expected=stage==='before-logout'?['initialize']:['initialize','account/logout'];
  const row=async()=> (await invoke('snapshot')).accounts.find(item=>item.number==='GPT-001');
  if (phase==='finish') {
    await wait(async()=> await page.evaluate(()=>window.fixtureDone===true),'operation end');
    assert(!existsSync(home));
    assert(await page.evaluate(()=>window.fixtureFailed===true));
    if(stage==='after-cleanup') assert.equal((await invoke('snapshot')).phase,'locked');
    else assert((await row()).pendingDisconnect);
  } else {
    const gate=page.getByLabel('主密码',{exact:true});
    await gate.fill(master);
    await page.getByRole('button',{name:'解锁',exact:true}).click();
    await page.locator('.local-login-status').waitFor();
    const book=await invoke('snapshot');
    assert.equal(book.codexPath,process.execPath);
    assert.deepEqual(book.settings.autoRefreshAccounts,[]);
    const target=await row();
    if (phase==='begin') {
      assert.equal(target.linkProfile,profile);
      writeFileSync(join(data,'neighbors'),JSON.stringify(book.accounts.slice(1).map(a=>a.linkProfile)));
      await page.evaluate(args=>{
        window.__TAURI_INTERNALS__.invoke('disconnect_codex',args)
          .then(()=>{window.fixtureFailed=false;},()=>{window.fixtureFailed=true;})
          .finally(()=>{window.fixtureDone=true;});
      },{id:target.id,profile});
      await wait(()=>events().length>=expected.length,'paused mock CLI');
      assert((await row()).pendingDisconnect);
      if(stage==='after-cleanup') await invoke('lock');
    } else {
      assert.equal(phase,'verify');
      assert(!target.observed);
      if(['before-logout','during-logout'].includes(stage)) {
        assert(target.pendingDisconnect && target.linkProfile===profile && existsSync(home));
        await assert.rejects(invoke('disconnect_codex',{id:target.id,profile}),/状态已变化/);
        await invoke('disconnect_codex',{id:target.id,profile,recovery:target.pendingDisconnect});
      }
      const done = await row();
      assert(!done.linkProfile && !done.observed && !done.pendingDisconnect && !existsSync(home));
      const neighbors=JSON.parse(readFileSync(join(data,'neighbors'),'utf8'));
      assert.deepEqual(book.accounts.slice(1).map(a=>a.linkProfile),neighbors);
      for(const id of neighbors.filter(Boolean)) assert(existsSync(join(data,'codex',id)));
      assert(!flag('default-codex/local-launches.txt'));
    }
  }
  assert.deepEqual(events(),expected);
} finally { await browser.close(); }
