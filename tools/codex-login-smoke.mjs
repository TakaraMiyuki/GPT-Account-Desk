import assert from 'node:assert/strict';
import { mkdir, readdir, writeFile } from 'node:fs/promises';
import { resolve, join } from 'node:path';
import { chromium } from 'playwright-core';

const [mode, dataDir, endpoint, output] = process.argv.slice(2);
const data = resolve(dataDir);
const profileRoot = join(data, 'codex');
const master = 'Synthetic quota regression vault!42';

if (mode === 'preload') {
  const fixture = String.raw`
import('node:fs').then(async fs => {
  const {createInterface} = await import('node:readline');
  let loginTimer;
  createInterface({input:process.stdin}).on('line', line => {
    const {id,method} = JSON.parse(line);
    if (!id) return;
    if (method === 'account/login/start') {
      fs.writeFileSync('request-received.txt', 'pending');
      if (!fs.existsSync('../simulate-automatic-login')) return;
      // Accepted as an authorization link, but outside the browser autofill path.
      console.log(JSON.stringify({id,result:{loginId:'synthetic-login',authUrl:'https://auth.openai.com/fixture?state=synthetic'}}));
      loginTimer = setInterval(() => {
        if (!fs.existsSync('complete-login.txt')) return;
        clearInterval(loginTimer);
        console.log(JSON.stringify({method:'account/login/completed',params:{loginId:'synthetic-login',success:true}}));
      }, 100);
      return;
    }
    if (method === 'account/login/cancel') clearInterval(loginTimer);
    let result = {};
    if (method === 'account/read') {
      const email=fs.readFileSync('complete-login.txt','utf8');
      result = {account:{type:'chatgpt',email,planType:'plus'},userId:email==='atlas@example.com'?'user_fixture_0':email.split('@')[0]};
    }
    if (method === 'account/rateLimits/read') {
      if(fs.existsSync('reject-replacement')) {
        console.log(JSON.stringify({id,error:{code:-32603,message:'refresh_token_invalidated'}}));
        return;
      }
      if(fs.existsSync('switch-after-quota')) fs.writeFileSync('complete-login.txt','other@example.com');
      result = {rateLimits:{limitId:'codex',planType:'plus',primary:{usedPercent:10,windowDurationMins:300}}};
    }
    console.log(JSON.stringify({id,result}));
  });
});
`;
  await writeFile(join(data,'qa-login-preload.cjs'), `
const {existsSync,writeFileSync} = require('node:fs');
const {resolve,basename,dirname} = require('node:path');
const root = ${JSON.stringify(profileRoot)};
const directory = resolve(process.cwd());
const desktopLogin = dirname(directory) === resolve(root,'../desktop-local') && basename(directory).startsWith('login-');
if ((dirname(directory) === root || desktopLogin) && basename(process.argv[1] || '') === 'app-server' && !existsSync('app-server')) {
  writeFileSync('package.json', '{"type":"commonjs"}');
  writeFileSync('app-server', ${JSON.stringify(fixture)});
}
`);
  process.exit(0);
}

const browser = await chromium.connectOverCDP(endpoint);
const page = browser.contexts().flatMap(context => context.pages()).find(item => item.url().includes('tauri.localhost'));
assert(page);
page.setDefaultTimeout(14_000);
await mkdir(output,{recursive:true});
const button = name => page.getByRole('button',{name,exact:true});
const details = page.getByRole('dialog',{name:'账号详情'});
const card = details.getByRole('region',{name:'重置卡'});
const originalProfiles = await readdir(profileRoot);
// The login fixture may be running a development build older than the latest release.
const reminder = page.getByRole('dialog',{name:/^发现新版本 v/});
await page.addLocatorHandler(reminder,()=>reminder.getByRole('button',{name:'稍后再说',exact:true}).click());

await page.getByRole('heading',{name:'解锁账号库'}).waitFor();
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await button('账号枢纽').click();
await page.locator('tbody tr').filter({hasText:'atlas@example.com'}).getByText('已连接',{exact:true}).waitFor();

async function waitForRequest() {
  await page.locator('button:enabled').filter({hasText:'取消登录'}).waitFor();
  for (let i = 0; i < 50; i++) {
    const profiles = (await readdir(profileRoot)).filter(name => !accounts.includes(name));
    for (const profile of profiles) {
      if ((await readdir(join(profileRoot,profile)).catch(() => [])).includes('request-received.txt')) return join(profileRoot,profile);
    }
    await new Promise(resolve => setTimeout(resolve,100));
  }
  throw new Error('The synthetic callback never started');
}

await button('查看 GPT-004 详情').click();
await details.locator('.cli-options summary').click();
await details.getByRole('button',{name:'连接 Codex',exact:true}).waitFor();
const accounts = await readdir(profileRoot);
assert.equal(accounts.length,originalProfiles.length-1);
const accountId = email => page.evaluate(async email => {
  const snapshot = await window.__TAURI_INTERNALS__.invoke('snapshot');
  return snapshot.accounts.find(account => account.email === email).id;
}, email);
const blockedId = await accountId('mira@example.com');
assert(await button('连接 Codex').isDisabled());
for (const automatic of [false,true]) {
  const error = await page.evaluate(async ({id, automatic}) => {
    try {
      await window.__TAURI_INTERNALS__.invoke('connect_codex', {id,attempt:crypto.randomUUID(),privateWindow:true,automatic});
      return '';
    } catch (reason) { return String(reason); }
  }, {id:blockedId,automatic});
  assert.match(error,/手动标记为不可用/);
}
assert.deepEqual((await readdir(profileRoot)).sort(),accounts.sort());
const paused = await page.evaluate(async id => {
  const snapshot = await window.__TAURI_INTERNALS__.invoke('refresh_accounts', {ids:[id],automatic:false});
  return snapshot.accounts.find(account => account.id === id);
}, blockedId);
assert(!paused.linkProfile && !paused.observed);
await button('确认可用').click();
await details.getByLabel('用无痕窗口打开授权').waitFor();
assert(await button('连接 Codex').isEnabled());
await page.keyboard.press('Escape');
await button('查看 GPT-001 详情').click();
await details.locator('.cli-options summary').click();
await details.getByLabel('用无痕窗口打开授权').waitFor();
assert(await details.getByLabel('用无痕窗口打开授权').isChecked());
await details.getByRole('button',{name:'刷新',exact:true}).click();
await card.waitFor();
assert(await card.evaluate(el => {
  // The model fingerprint section sits between the connection panel and reset card.
  const connection = el.parentElement.querySelector('.connection-panel');
  return Boolean(connection && (connection.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING));
}));
await card.scrollIntoViewIfNeeded();
await page.screenshot({path:join(output,'codex-reset-card.png'),animations:'disabled'});
await button('重新连接').click();
await waitForRequest();
await details.getByText('正在准备 Codex 授权…',{exact:true}).waitFor();
await page.screenshot({path:join(output,'cancel-codex-login.png'),animations:'disabled'});
await button('取消登录').click();
await button('取消登录').waitFor({state:'hidden'});
await details.getByText('已取消 Codex 登录。',{exact:true}).waitFor().catch(async error => {
  console.error('Cancellation result:', await details.locator('.toast').allTextContents());
  throw error;
});
await details.getByText('已连接',{exact:true}).waitFor();
assert.equal(await card.locator('.reset-card-count').textContent(),'2张');
assert.deepEqual((await readdir(profileRoot)).sort(),accounts.sort());
await page.keyboard.press('Escape');

await button('查看 GPT-005 详情').click();
await details.locator('.cli-options summary').click();
await details.getByLabel('用无痕窗口打开授权').uncheck();
await button('连接 Codex').click();
await waitForRequest();
await page.keyboard.press('Escape');
await button('取消登录').waitFor({state:'hidden'});
await details.getByText('已取消 Codex 登录。',{exact:true}).waitFor();
await details.getByText('未连接',{exact:true}).waitFor();
assert.equal(await details.getByRole('region',{name:'重置卡'}).count(),0);
assert.deepEqual((await readdir(profileRoot)).sort(),accounts.sort());

const automatic = button('自动连接 Codex CLI');
assert(await automatic.isDisabled());
await button('编辑账号').click();
await page.getByLabel('密码',{exact:true}).fill('synthetic CLI fixture password');
await button('保存账号').click();
await details.locator('.cli-options:not([open]) summary').click();
await automatic.waitFor();
assert(await automatic.isEnabled());
await writeFile(join(profileRoot,'simulate-automatic-login'),'');

await automatic.click();
await waitForRequest();
const havenId = await accountId('haven@example.com');
await page.evaluate(id => window.__TAURI_INTERNALS__.invoke('mark_accounts', {ids:[id],availability:'unavailable'}),havenId);
await automatic.waitFor();
await details.getByText('不可用',{exact:true}).waitFor();
assert(await automatic.isDisabled());
assert(await button('连接 Codex').isDisabled());
assert.deepEqual((await readdir(profileRoot)).filter(name => name !== 'simulate-automatic-login').sort(),accounts.sort());
await button('确认可用').click();

await automatic.click();
await waitForRequest();
await details.getByText('请在无痕窗口继续授权。若窗口未打开，可以复制链接。',{exact:true}).waitFor();
await button('复制授权链接').waitFor();
await button('取消登录').click();
await details.getByText('已取消 Codex 登录。',{exact:true}).waitFor();
assert.deepEqual((await readdir(profileRoot)).filter(name => name !== 'simulate-automatic-login').sort(),accounts.sort());

await automatic.click();
const rejectedProfile = await waitForRequest();
await writeFile(join(rejectedProfile,'complete-login.txt'),'wrong@example.com');
await details.getByText(/浏览器授权邮箱为 wrong@example.com/).waitFor();
await details.getByText('未连接',{exact:true}).waitFor();
assert.deepEqual((await readdir(profileRoot)).filter(name => name !== 'simulate-automatic-login').sort(),accounts.sort());

await automatic.click();
const linkedProfile = await waitForRequest();
await writeFile(join(linkedProfile,'complete-login.txt'),'haven@example.com');
await details.getByText('已绑定 Codex 账号，请查看额度与连接状态。',{exact:true}).waitFor();
await details.getByText('已连接',{exact:true}).waitFor();

const savedPlan = () => page.evaluate(async id=>
  (await window.__TAURI_INTERNALS__.invoke('snapshot')).accounts.find(row=>row.id===id).plan, havenId);
assert.equal(await savedPlan(),'plus');

// Keep the successful fixture out of the list of new attempts.
accounts.push((await readdir(profileRoot)).find(name=>join(profileRoot,name)===linkedProfile));
for (const [flag,notice] of [['reject-replacement',/拒绝刷新授权/],['switch-after-quota',/登录已变化/]]) {
  await automatic.click();
  const attempt = await waitForRequest();
  await writeFile(join(attempt,flag),'1');
  await writeFile(join(attempt,'complete-login.txt'),'haven@example.com');
  await details.getByText(notice).waitFor();
  const current = await page.evaluate(async id=>
    (await window.__TAURI_INTERNALS__.invoke('snapshot')).accounts.find(row=>row.id===id).linkProfile, havenId);
  assert.equal(join(profileRoot,current),linkedProfile);
  assert.equal(await savedPlan(),'plus');
  assert.deepEqual((await readdir(profileRoot)).filter(name=>name!=='simulate-automatic-login').sort(),accounts.sort());
}
console.log('PASS: rejected and changed replacement authorizations preserve the original profile');

console.log('PASS: unavailable accounts reject CLI login and cancel pending authorization, manual and automatic login cancellation, identity checks');
process.exit(0);
