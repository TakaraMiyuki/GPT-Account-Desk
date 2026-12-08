import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { argon2Sync, createCipheriv, randomBytes, randomUUID } from 'node:crypto';
import { mkdir, readdir, readFile, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { chromium } from 'playwright-core';

const [mode, dataDir, endpoint, output, appPid] = process.argv.slice(2);
const data = resolve(dataDir);
const master = 'Synthetic quota regression vault!42';

async function fixture() {
  const now = Math.floor(Date.now() / 1000);
  await mkdir(data, {recursive: true});
  const accounts = [];
  const scenarios = mode === 'pool-fixture' ? Array.from({length:8}, (_, index) => ({
    email:`pool${index}@example.com`,manualPlan:index < 3 ? 'plus' : 'pro',manualStatus:'available',
    plan:index < 3 ? 'plus' : 'pro',purchase:[0,-3,-12][index],short:[40,100,100][index] ?? 0,week:[100,100,100,99][index] ?? 0,
    cards:0,reached:index < 3 ? 'rate_limit_reached' : null,resetMinutes:180 + index * 10,weekDays:4 + (index === 3 ? 2 : index) / 24,
  })) : mode === 'ranking-fixture' ? [
    {email:'harbor@example.com', manualPlan:'plus', manualStatus:'available', plan:'plus',
      short:30, week:20, cards:0, resetMinutes:30},
    {email:'cedar@example.com', manualPlan:'plus', manualStatus:'available', plan:'plus',
      short:0, week:20, cards:0, resetMinutes:240},
    {email:'orbit@example.com', manualPlan:'pro', manualStatus:'available', plan:'pro',
      short:0, week:20, cards:1, resetMinutes:240, weekDays:1},
    {email:'ripple@example.com', manualPlan:'pro', manualStatus:'available', plan:'pro',
      short:0, week:80, cards:1, resetMinutes:240, weekDays:5},
    {email:'summit@example.com', manualPlan:'pro', manualStatus:'available', plan:'promax',
      short:20, week:90, cards:0, resetMinutes:240, weekDays:6},
    {email:'cliff@example.com', manualPlan:'pro', manualStatus:'available', plan:'promax',
      short:20, week:70, cards:0, resetMinutes:240, weekDays:6},
    {email:'fern@example.com', manualPlan:'go', manualStatus:'available', plan:'go',
      short:20, week:90, cards:0, resetMinutes:240, weekDays:6},
    {email:'oak@example.com', manualPlan:'go', manualStatus:'available', plan:'go',
      short:90, week:70, cards:0, resetMinutes:60, weekDays:6},
    {email:'birch@example.com', manualPlan:'plus', manualStatus:'available', plan:'plus',
      short:100, week:70, cards:2, reached:'rate_limit_reached'},
    {email:'drift@example.com', manualPlan:'plus', manualStatus:'available', plan:'plus',
      short:20, week:10, cards:1, network:'503 Service Unavailable'},
    {email:'rain@example.com', manualPlan:'business', manualStatus:'available', plan:'business',
      short:92, week:97, cards:1, weekDays:1},
    {email:'cloud@example.com', manualPlan:'business', manualStatus:'available', plan:'business',
      short:92, week:97, cards:1, weekDays:2 + 14 / 24},
    {email:'field@example.com', manualPlan:'business', manualStatus:'available', plan:'business',
      short:92, week:97, cards:1, weekDays:2 + 14 / 24, cardDays:[1]},
    {email:'willow@example.com', manualPlan:'edu', manualStatus:'available', plan:'edu',
      short:25, week:35, cards:2, weekDays:5, cardDays:[0.15,2.5]},
    {email:'bay@example.com', manualPlan:'edu', manualStatus:'available', plan:'edu',
      short:25, week:35, cards:0, weekDays:5},
  ] : [
    {email: 'atlas@example.com', manualPlan:'free', manualStatus:'available', plan:'pro',
      short:32, week:53, cards:2, renewal:-27},
    {email: 'lumen@example.com', manualPlan:'plus', manualStatus:'available', plan:'plus',
      short:100, week:23, cards:0, reached:'rate_limit_reached'},
    {email: 'poppy@example.com', manualPlan:'unknown', manualStatus:'unchecked', plan:'go',
      short:90, week:96, cards:null},
    {email: 'mira@example.com', manualPlan:'free', manualStatus:'available', plan:'free',
      short:0, cards:0, network:'401 Unauthorized'},
    {email: 'haven@example.com', manualPlan:'free', manualStatus:'available', purchase:-28},
  ];
  const day = (offset) => {
    const date = new Date();
    date.setDate(date.getDate() + offset);
    return [date.getFullYear(), String(date.getMonth()+1).padStart(2,'0'), String(date.getDate()).padStart(2,'0')].join('-');
  };
  for (const [index, settings] of scenarios.entries()) {
    let link = null;
    if (settings.plan) {
      const profile = randomUUID();
      const root = join(data, 'codex', profile);
      await mkdir(root, {recursive:true});
      await writeFile(join(root,'package.json'), JSON.stringify({type:'commonjs'}));
      await writeFile(join(root,'fixture.json'), JSON.stringify({...settings, index, today: day(0), yesterday: day(-1),
        resetsAt: now + (settings.resetMinutes ?? 135) * 60, resetsWeek: now + Math.round((settings.weekDays ?? 3) * 86400),
        expiries: (settings.cardDays ?? [4]).map(days => now + Math.round(days * 86400))}));
      await writeFile(join(root,'app-server'), String.raw`
const fs = require('node:fs');
const scenario = JSON.parse(fs.readFileSync('fixture.json', 'utf8'));
require('node:readline').createInterface({input: process.stdin}).on('line', line => {
  const {id, method} = JSON.parse(line);
  if (!id) return;
  let result = {};
  if (method === 'account/read') result = {account: {type:'chatgpt',email:scenario.email,planType:scenario.manualPlan},userId:'user_fixture_'+scenario.index};
  if (method === 'account/usage/read') {
    if (scenario.index === 3 || fs.existsSync('simulate-offline')) {
      console.log(JSON.stringify({id,error:{code:-32000,message:'Response unavailable'}}));
      return;
    }
    result = {summary:{lifetimeTokens: (scenario.index+1)*200000},
      dailyUsageBuckets: scenario.index === 2 ? null : [{startDate:scenario.today,tokens:(scenario.index+1)*100},
        {startDate:scenario.yesterday,tokens:(scenario.index+1)*50}]};
  }
  if (method === 'account/rateLimits/read') {
    const network = fs.existsSync('simulate-offline') ? '503 Service Unavailable' : scenario.network;
    if (network) {
      console.log(JSON.stringify({id,error:{code:-32000,message:network}}));
      return;
    }
    result = {rateLimitsByLimitId:{codex:{limitId:'codex',planType:scenario.plan,
      primary:{usedPercent:scenario.short,windowDurationMins:300,resetsAt:scenario.resetsAt},
      secondary:scenario.week === undefined ? null : {usedPercent:scenario.week,windowDurationMins:10080,resetsAt:scenario.resetsWeek},
      rateLimitReachedType:scenario.reached ?? null
    }},
    rateLimitResetCredits: scenario.cards === null ? null : {availableCount:scenario.cards,
      credits:scenario.cards ? scenario.expiries.map(expiresAt => ({status:'available',expiresAt})) : []}};
  }
  console.log(JSON.stringify({id,result}));
});
`);
      const old = now - 360;
      link = {profile,email:settings.email,online:false,observation:{state:'connected',checkedAt:old,
        lastSuccessAt:old,onlineVerifiedAt:old,email:settings.email,plan:'unknown',detail:null,
        quota:{status:'unknown',windows:[],resetCards:null,nextCardExpiry:null}}};
      if (mode === 'fixture' && index === 0) {
        link.observation.state = 'unreachable';
        link.observation.checkedAt = now - 75;
        link.observation.detail = '模拟上一次额度检查超时。';
      }
      if (mode === 'pool-fixture' && index < 3) {
        const shortReset = now + settings.resetMinutes * 60;
        const weekReset = now + Math.round(settings.weekDays * 86400);
        link.quotaHistory = [[now - 3 * 86400 + 60, 0, null, 0, weekReset],
          [now - 2 * 3600 + 60, 0, shortReset, 95, weekReset]];
      }
    }
    accounts.push({id:randomUUID(),number:'GPT-'+String(index+1).padStart(3,'0'),email:settings.email,
      previousEmail:'',plan:settings.manualPlan,availability:settings.manualStatus,rebind:['unknown','pending','changed','unchanged','unknown'][index % 5],
      rebindDate:'',renewalDate:settings.renewal === undefined ? '' : day(settings.renewal),
      ...(settings.purchase === undefined ? {} : {subscriptionPurchaseDate:day(settings.purchase)}),
      twoFactor:'none',notes:'用于验证的模拟账号',tags:mode === 'fixture' && index === 0 ? ['筛选测试'] : [],
      verifiedAt:settings.manualStatus==='unchecked'?null:now,updatedAt:now,
      password:mode === 'fixture' && index === 0 ? 'mock-login-password' : '',
      totp:mode === 'fixture' && index === 0 ? 'GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ' : '',link});
  }
  const linked = join(data, 'fixture-sessions-atlas');
  const mixed = join(data, 'fixture-sessions-mixed');
  for (const folder of [linked,mixed]) await mkdir(folder,{recursive:true});
  const at = (offset) => { const date = new Date(); date.setDate(date.getDate()+offset); return date.toISOString(); };
  const usage = (input, cached, output) => ({input_tokens:input,cached_input_tokens:cached,output_tokens:output});
  const event = (type, payload, offset) => ({timestamp:at(offset),type,payload});
  const record = (id, input, cached, output, offset, model = 'gpt-5.6-sol') =>
    event('token_usage_record',{response_id:id,model,usage:usage(input,cached,output)},offset);
  const counter = (last, cumulative, offset) =>
    event('event_msg',{type:'token_count',info:{last_token_usage:last,total_token_usage:cumulative}},offset);
  const a = record('resp_demoA',1000,200,100,0);
  const b = record('resp_demoB',2000,800,220,-2);
  const c = record('resp_demoC',80,0,20,-15,'example-unpriced-model');
  if (mode === 'fixture') {
    const managed = join(data,'codex',accounts[2].link.profile,'archived_sessions');
    await mkdir(managed,{recursive:true});
    await writeFile(join(managed,'rollout-managed.jsonl'),JSON.stringify(record('resp_managed',30,0,15,-60))+'\n');
  }
  const owned = event('session_meta',{id:'shared_scoped_fixture',account_scoped:true,creator_user_id:'user_fixture_2'},-61);
  if (mode === 'fixture') {
    await writeFile(join(mixed,'rollout-scoped.jsonl'),[owned,record('resp_scoped',20,0,15,-61)].map(entry => JSON.stringify(entry)).join('\n')+'\n');
  }
  const rows = [event('turn_context',{model:'gpt-5.6-sol'},0),a,
    counter(usage(1000,200,100),usage(1000,200,100),0),b,
    counter(usage(2000,800,220),usage(3000,1000,320),-2),
    c,counter(usage(80,0,20),usage(3080,1000,340),-15)];
  await writeFile(join(linked,'rollout-synthetic-a.jsonl'),rows.map(x=>JSON.stringify(x)).join('\n')+'\n');
  await writeFile(join(mixed,'rollout-synthetic-b.jsonl'),[b].map(x=>JSON.stringify(x)).join('\n')+'\n');
  const usageSources = mode === 'empty-fixture' ? [] : [
    {id:randomUUID(),accountId:accounts[0].id,folder:linked},
    {id:randomUUID(),accountId:null,folder:mixed}
  ];
  const clear = Buffer.from(JSON.stringify({accounts,usageSources,manualOrder:false,hasCustomOrder:false,
    ...(mode === 'fixture' ? {accountFilters:{query:'旧搜索',plan:'plus',availability:'available',rebind:'native',
      detailed:{availabilities:['unchecked','available'],tags:['筛选测试'],connections:['connected']}}} : {}),
    settings:{lockMinutes:5,reviewDays:30,autoRefreshMinutes:0}}));
  const nonce = randomBytes(12);
  const salt = randomBytes(16);
  const key = argon2Sync('argon2id', {message:Buffer.from(master),nonce:salt,parallelism:1,tagLength:32,memory:65536,passes:3});
  const header = Buffer.concat([Buffer.from('ACCOUNT-DESK\x01'),salt,nonce]);
  const cipher = createCipheriv('aes-256-gcm',key,nonce);
  cipher.setAAD(header);
  const encrypted = Buffer.concat([header,cipher.update(clear),cipher.final(),cipher.getAuthTag()]);
  await writeFile(join(data,'accounts.vault'),encrypted);
  await writeFile(join(data,'codex-path.txt'),process.execPath);
  await writeFile(join(data,'atlas-fixture-profile.txt'),accounts[0].link.profile);
  if (mode === 'pool-fixture') {
    const quote = {price:6.50,source:{id:'16688-demo',name:'模拟商家',url:'https://example.com/'},selfHosted:false};
    const sample = {time:now-60,lowest:quote.price,sources:{overall:quote,marketplace:quote}};
    const current = {...sample,stale:false,offers:[],offerCount:1,inStockCount:1};
    await writeFile(join(data,'priceai-snapshots.json'),JSON.stringify({etag:null,snapshot_id:'pool-demo',view:{checkedAt:now,current,history:[sample]}}));
    const instant = offset => new Date((now + offset) * 1000).toISOString();
    const latest = {id:'radar-fixture',type:'regular',announced_at:instant(-300),observed:true,text:'模拟 Radar 额度重置',url:'https://x.com/example/status/123'};
    const card = {...latest,id:'radar-card-fixture',type:'banked',text:'模拟 Radar 重置卡'};
    await writeFile(join(data,'prodclub-radar.json'),JSON.stringify({checked_at:now,data:{
      fetched_at:instant(-10),latest_reset:latest,scheduled_reset:{...latest,url:null,scheduled_for:instant(185 * 60)},
      resets:[latest,card],stats:{total:2,avg_interval_days:6},watch:null,
    }}));
  }
  if (mode === 'fixture') {
    const quote = (price, id, name) => ({price,source:{id,name,url:'https://example.com/' + id}});
    const initial = {overall:quote(8,'16688-old','渠道原')};
    const switched = {...initial,overall:quote(8,'16688-new','渠道新')};
    const gap = {overall:quote(6,'direct-gap','卡网渠道'),marketplace:quote(9,'16688-board','平台商家')};
    const latest = {overall:quote(10,'a','渠道甲')};
    const current = {time:now - 60,lowest:10,sources:latest,offerCount:18,inStockCount:13,stale:false,offers:[
      {id:'a',merchant:'渠道甲',title:'模拟 Plus 商品一',price:10,available:true,stock:12,selfHosted:true},
      {id:'b',merchant:'渠道乙',title:'模拟 Plus 商品二',price:11,available:true,stock:null,selfHosted:false,source:quote(11,'b','渠道乙').source},
      {id:'c',merchant:'渠道丙',title:'模拟 Plus 商品三',price:20,available:true,stock:4,selfHosted:false},
      {id:'d',merchant:'渠道丁',title:'模拟 Plus 商品四',price:12,available:false,stock:0,selfHosted:false}
    ]};
    const history = [
      {time:now-2*86400,lowest:17},
      {time:now-7200,lowest:8,sources:initial},
      {time:now-6900,lowest:8,sources:initial},
      {time:now-5400,lowest:8,sources:switched},
      {time:now-3600,lowest:6,sources:gap},
      {time:now-1800,lowest:8,sources:switched},
      {time:now-120,lowest:10,sources:{...latest,marketplace:quote(11,'b','渠道乙')}},
      {time:current.time,lowest:10,sources:latest}
    ];
    await writeFile(join(data,'priceai-snapshots.json'),JSON.stringify({etag:null,snapshot_id:'demo',view:{checkedAt:now,current,history}}));
  }
  if (mode === 'market-fixture') {
    const history = [];
    const start = Math.floor((now - 64 * 900) / 900) * 900;
    for (let index = 0; index < 64; index += 1) {
      const baseline = 10 + 10 * Math.exp(-((index - 26) ** 2) / 115) + index * .035 + Math.sin(index * .31) * 1.35;
      const merchant = index % 5 < 2 ? '模拟渠道甲' : '模拟渠道乙';
      const source = {id:merchant,name:merchant,url:'https://example.com/quote'};
      for (let slot = 0; slot < 3 + index % 3; slot += 1) {
        const lowest = Number((baseline + Math.sin(index * 1.04 + slot * .83) * (slot ? .65 : 1.3)).toFixed(2));
        history.push({time:start + index * 900 + slot * 170,lowest,sources:{
          overall:{price:lowest,source,selfHosted:index >= 23 && index < 28}
        }});
      }
    }
    const current = {...history.at(-1),offers:[],offerCount:0,inStockCount:0,stale:false};
    await writeFile(join(data,'priceai-snapshots.json'),JSON.stringify({etag:null,snapshot_id:'market-demo',view:{checkedAt:now,current,history}}));
  }
}



if (mode.endsWith('fixture')) { await fixture(); process.exit(0); }
const browser = await chromium.connectOverCDP(endpoint);
const page = browser.contexts().flatMap(context => context.pages()).find(item => item.url().includes('tauri.localhost'));
assert(page);
page.setDefaultTimeout(14000);
const button = name => page.getByRole('button',{name,exact:true});
const heading = name => page.getByRole('heading',{name,exact:true});
const card = title => page.getByRole('region',{name:'用量概览'}).locator('.stat-card').filter({hasText:title}).locator('strong');
const logs = page.getByRole('table',{name:'请求日志'}).locator('tbody tr');
const dialog = page.getByRole('dialog',{name:'账号详情'});
const reset = dialog.getByRole('region',{name:'重置卡'});
const screenshot = name => page.screenshot({path:join(output,name),fullPage:true,animations:'disabled'});

if (mode === 'ranking') await page.clock.install();
await heading('解锁账号库').waitFor();
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await heading('仪表盘').waitFor();
const firstNavigation = page.getByRole('navigation',{name:'主要导航'}).getByRole('button').first();
assert.equal((await firstNavigation.textContent()).trim(),'仪表盘');
assert.equal(await firstNavigation.getAttribute('aria-current'),'page');
if (mode === 'update') {
  await button('设置与备份').click();
  const panel = page.getByRole('region',{name:'应用更新',exact:true});
  const currentVersion = (await panel.getByText(/^当前版本 v/).textContent()).split(' v').at(-1);
  await panel.getByRole('status').filter({hasText:/已是最新版本|发现新版本/}).waitFor({timeout:24000});
  const frame = page.getByRole('banner',{name:'账号簿窗口'});
  assert.equal(await frame.locator('[data-tauri-drag-region]').count(),1);
  assert.equal(await frame.locator('[data-tauri-drag-region]').textContent(),'');
  await frame.locator('.window-controls').getByText('已解锁',{exact:true}).waitFor();
  assert.equal(await page.getByRole('button',{name:'锁定',exact:true}).count(),0);
  assert.equal(await page.getByRole('button',{name:'锁定账号库',exact:true}).count(),1);
  await frame.getByRole('button',{name:'最大化窗口'}).click();
  await frame.getByRole('button',{name:'还原窗口'}).click();
  await frame.getByRole('button',{name:'最大化窗口'}).waitFor();
  await frame.getByRole('button',{name:'最小化窗口'}).waitFor();
  await frame.getByRole('button',{name:'关闭账号簿'}).waitFor();
  await page.evaluate(currentVersion => {
    const fetch = window.fetch.bind(window);
    const result = (value, status = 'ok') => new Response(JSON.stringify(value), {
      headers:{'Content-Type':'application/json','Tauri-Response':status}
    });
    window.fetch = async (url, options) => {
      if (url === 'http://ipc.localhost/check_update') {
        return result({currentVersion,available:{version:'9.9.9',notes:'模拟版本说明',canInstall:true}});
      }
      if (url === 'http://ipc.localhost/install_update') {
        await new Promise(resolve => setTimeout(resolve,650));
        if (JSON.parse(options.body).version === '9.9.9') return result('模拟下载中断','error');
      }
      return fetch(url,options);
    };
  },currentVersion);
  await panel.getByRole('button',{name:'检查更新'}).click();
  const reminder = page.getByRole('dialog',{name:'发现新版本 v9.9.9',exact:true});
  await reminder.getByRole('button',{name:'稍后再说'}).click();
  await reminder.waitFor({state:'hidden'});
  await panel.getByText('发现新版本 v9.9.9',{exact:true}).waitFor();
  await panel.getByRole('button',{name:'检查更新'}).click();
  await panel.getByText('发现新版本 v9.9.9',{exact:true}).waitFor();
  assert.equal(await reminder.count(),0);
  await button('账号枢纽').click();
  await button('新版本 v9.9.9').click();
  await panel.getByRole('button',{name:'更新并重启'}).click();
  await page.getByRole('dialog',{name:'应用更新'}).waitFor();
  await panel.getByRole('alert').filter({hasText:'模拟下载中断'}).waitFor();
  assert.equal(await page.getByRole('dialog',{name:'应用更新'}).count(),0);
  await screenshot('app-update-preview.png');
  console.log('PASS: window maximize and restore, dismissible update reminder, download progress, and retry after failure');
  await browser.close();
  process.exit(0);
}
if (mode === 'live-radar') {
  const radar = page.getByRole('region',{name:'Codex 重置雷达'});
  await radar.getByText(/来源更新于/).waitFor({timeout:20_000});
  const saved = JSON.parse(await readFile(join(data,'prodclub-radar.json'),'utf8'));
  assert(saved.data.resets.length > 0);
  assert(saved.data.resets.every(entry => entry.id && Number.isFinite(Date.parse(entry.announced_at))));
  assert(saved.data.resets.every(entry => !Object.hasOwn(entry,'text')));
  await radar.getByRole('region',{name:'重置点阵日历'}).waitFor();
  await radar.getByText('历史平均间隔',{exact:true}).waitFor();
  console.log(`PASS: loaded and cached ${saved.data.resets.length} live ProdClub entries`);
  await browser.close();
  process.exit(0);
}
if (mode === 'market') {
  await button('价格监控').click();
  const chart = page.getByRole('img',{name:'最低报价 K 线图'});
  await chart.waitFor();
  await button('15 分钟').click();
  await page.getByText('MA20',{exact:true}).waitFor();
  await chart.press('ArrowRight');
  assert.match(await page.locator('.usage-chart-caption').textContent(), /开.*高.*低.*模拟渠道/);
  await button('15 分钟').focus();
  await chart.hover({position:{x:450,y:160}});
  await chart.locator('..').locator('..').screenshot({path:join(output,'price-market-preview.png'),animations:'disabled'});
  await button('日 K').click();
  await chart.waitFor();
  await page.getByRole('checkbox',{name:'过滤自建卡网'}).check();
  await chart.waitFor();
  await button('分时').click();
  await page.getByRole('img',{name:'最低报价折线图'}).waitFor();
  console.log('PASS: candlestick periods, moving-average legend, OHLC with merchant, and intraday view');
  await browser.close();
  process.exit(0);
}
if (mode === 'pool') {
  await button('使用价值').click();
  const plus = page.getByRole('table',{name:'Plus 账号得分',exact:true});
  await plus.getByRole('row').filter({hasText:'GPT-001'}).getByText(/观察期.*剩/).waitFor();
  await plus.getByRole('row').filter({hasText:'GPT-002'}).getByText(/^\d+ 天$/).waitFor();
  const observedRow = plus.getByRole('row').filter({hasText:'GPT-001'});
  await observedRow.locator('summary').click();
  assert.equal(Number.parseFloat(await observedRow.getByText('观察期加分',{exact:true}).locator('..').locator('dd').textContent()),0);
  assert(Number.parseFloat(await observedRow.locator('summary strong').textContent()) <= 10);
  await button('仪表盘').click();
  const plusStatus = page.locator('details.pool-plan[aria-label="Plus 账号池"]');
  await plusStatus.getByText('建议扩容',{exact:true}).click();
  await plusStatus.getByText(/建议先增配 2–3 个 Plus 账号/).waitFor();
  const proStatus = page.locator('details.pool-plan[aria-label="Pro 账号池"]');
  await proStatus.getByText('采集中',{exact:true}).waitFor();
  await proStatus.getByText('500%',{exact:true}).waitFor();
  await proStatus.getByText('401%',{exact:true}).waitFor();
  const resets = page.getByRole('region',{name:'额度重置预报'});
  const globalNode = resets.getByRole('button',{name:/全员重置预告/});
  await globalNode.waitFor();
  const nodes = resets.getByRole('list').getByRole('button');
  assert.equal(await nodes.count(),6);
  const list = resets.getByRole('list');
  assert(await list.evaluate(el => el.scrollHeight === el.clientHeight * 2));
  const meter = page.getByRole('meter',{name:'五小时窗额度余量'});
  await meter.waitFor();
  assert.deepEqual(await meter.evaluate(el => [el.value, el.max]),[560,800]);
  const weekMeter = page.getByRole('meter',{name:'周窗额度余量'});
  const shortCard = page.getByRole('region',{name:'五小时窗额度',exact:true});
  assert.equal(await shortCard.locator('.pool-usable strong').textContent(),'406.4%');
  await globalNode.click();
  assert.equal(await globalNode.getAttribute('aria-pressed'),'true');
  assert.equal(await meter.evaluate(el => el.value),800);
  assert.equal(await weekMeter.evaluate(el => el.value),800);
  assert.equal(await shortCard.locator('.pool-usable strong').textContent(),'800%');
  await button('返回实时').click();
  assert.equal(await meter.evaluate(el => el.value),560);
  await nodes.first().click();
  assert.equal(await meter.evaluate(el => el.value),600);
  assert.equal(await weekMeter.evaluate(el => el.value),401);
  assert.equal(await shortCard.locator('.pool-usable strong').textContent(),'406.4%');
  await list.hover();
  await page.mouse.wheel(0,500);
  await page.waitForFunction(() => document.querySelector('.pool-resets ol').scrollTop > 0);
  await nodes.last().click();
  assert.equal(await nodes.last().getAttribute('aria-pressed'),'true');
  assert.equal(await meter.evaluate(el => el.value),800);
  assert.equal(await weekMeter.evaluate(el => el.value),800);
  assert.equal(await shortCard.locator('.pool-usable strong').textContent(),'800%');
  await screenshot('pool-reset-preview.png');
  await button('返回实时').click();
  assert.equal(await meter.evaluate(el => el.value),560);
  const rating = page.getByRole('region',{name:'Plus 大盘评级'});
  await rating.getByText(/补仓机会 · \d+ \/ 100/).waitFor();
  await rating.getByText(/6\.50/).waitFor();
  const radar = page.getByRole('region',{name:'Codex 重置雷达'});
  const resetTime = radar.locator('.radar-primary');
  await resetTime.getByText('全员重置预告',{exact:true}).waitFor();
  await resetTime.getByText(/^距预告时间 /).waitFor();
  await radar.getByText('距上次重置',{exact:true}).waitFor();
  await radar.getByText('6 天',{exact:true}).waitFor();
  const calendar = radar.getByRole('region',{name:'重置点阵日历'});
  const eventDay = calendar.getByRole('button',{name:/2 条重置记录/});
  await eventDay.click();
  assert.equal(await eventDay.getAttribute('data-type'),'both');
  assert.equal(await calendar.locator('.radar-week').count(),53);
  assert(await calendar.locator('.radar-week').evaluateAll(weeks => weeks.every((week, index) => {
    const cell = week.querySelector('.radar-day').getBoundingClientRect();
    if (Math.abs(cell.width - week.getBoundingClientRect().width) > .1) return false;
    return index === weeks.length - 1 || weeks[index + 1].getBoundingClientRect().left - cell.right >= 2;
  })));
  assert.equal(await calendar.getByRole('button',{name:'查看原文'}).count(),2);
  assert.equal(await radar.getByText('模拟 Radar 额度重置',{exact:true}).count(),0);
  assert.equal(await radar.getByText('模拟 Radar 重置卡',{exact:true}).count(),0);
  await screenshot('pool-dashboard.png');
  await page.setViewportSize({width:770,height:850});
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert(await calendar.locator('.radar-calendar-scroll').evaluate(el => el.scrollWidth > el.clientWidth));
  await screenshot('pool-dashboard-narrow.png');
  await button('查看价格监控').click();
  await heading('价格监控').waitFor();
  const radarCache = join(data,'prodclub-radar.json');
  const snapshot = JSON.parse(await readFile(radarCache,'utf8'));
  snapshot.data.scheduled_reset.scheduled_for = new Date(Date.now() - 3600_000).toISOString();
  await writeFile(radarCache, JSON.stringify(snapshot));
  await button('查看仪表盘大盘评级').click();
  await heading('仪表盘').waitFor();
  await resetTime.getByText('预告时间已过 · 等待确认',{exact:true}).waitFor();
  await resets.getByText('预告时间已过 · 等待确认',{exact:true}).waitFor();
  await button('查看价格监控').click();
  snapshot.data.scheduled_reset = null;
  await writeFile(radarCache, JSON.stringify(snapshot));
  await button('查看仪表盘大盘评级').click();
  await resetTime.getByText('已重置',{exact:true}).waitFor();
  await resetTime.getByText(/\d+ 分钟前/).waitFor();
  assert.equal(await resets.getByText('全员重置预告',{exact:true}).count(),0);
  console.log('PASS: quota forecast, PriceAI rating, 53-week radar grid, upcoming, overdue, and completed reset states');
  await browser.close();
  process.exit(0);
}
if (mode === 'ranking') {
  await button('使用价值').click();
  const plus = page.getByRole('table',{name:'Plus 账号得分',exact:true}).locator('tbody tr');
  await plus.nth(1).waitFor();
  const order = name => page.getByRole('table',{name:name + ' 账号得分',exact:true}).locator('tbody td:first-child strong').allTextContents();
  assert.deepEqual(await order('Plus'),['GPT-001','GPT-002','GPT-009']);
  await plus.first().locator('summary').click();
  await plus.first().getByText('优先消耗即将重置的短窗',{exact:true}).waitFor();
  assert.deepEqual(await order('Pro'),['GPT-004','GPT-003']);
  const pro = page.getByRole('table',{name:'Pro 账号得分',exact:true}).locator('tbody tr');
  await pro.first().getByText('优先清周额度 · 有卡可续',{exact:true}).waitFor();
  await pro.first().locator('summary').click();
  await pro.first().locator('dl').getByText('25 分',{exact:true}).waitFor();
  assert.deepEqual(await order('Pro Max'),['GPT-006','GPT-005']);
  assert.deepEqual(await order('Go'),['GPT-007','GPT-008']);
  assert.deepEqual(await order('Business'),['GPT-013','GPT-012','GPT-011']);
  assert.deepEqual(await order('Edu'),['GPT-014','GPT-015']);
  assert.equal(await page.getByRole('region',{name:'建议等待',exact:true}).count(),0);
  const breakdown = async (account, label) => {
    const row = page.getByRole('row').filter({hasText:account});
    await row.locator('summary').click();
    return Number.parseFloat(await row.getByText(label,{exact:true}).locator('..').locator('dd').textContent());
  };
  assert((await breakdown('GPT-011','用卡续航机会')) < (await breakdown('GPT-012','用卡续航机会')));
  assert((await breakdown('GPT-013','卡临期价值')) > 0);
  assert((await breakdown('GPT-014','用卡续航机会')) > 0);
  assert.equal(await breakdown('GPT-015','用卡续航机会'),0);
  await page.getByRole('region',{name:'待核验',exact:true}).getByText('检查失败',{exact:true}).waitFor();
  const profiles = join(data,'codex');
  for (const profile of await readdir(profiles)) {
    const path = join(profiles,profile,'fixture.json');
    const sample = JSON.parse(await readFile(path,'utf8'));
    if (sample.index < 2) {
      sample.short += 3;
      if (sample.index === 1) sample.resetsAt += 60;
      await writeFile(path,JSON.stringify(sample));
    }
  }
  await new Promise(resolve => setTimeout(resolve,1100));
  await button('刷新 Codex').click();
  await plus.filter({hasText:'GPT-001'}).getByText('正在被使用',{exact:true}).waitFor();
  await plus.filter({hasText:'GPT-001'}).getByText('刚刚消耗',{exact:true}).waitFor();
  assert.equal(await plus.filter({hasText:'GPT-002'}).getByText('正在被使用',{exact:true}).count(),0);
  await screenshot('account-value-preview.png');
  await button('查看 GPT-001 详情').click();
  await dialog.waitFor();
  await button('关闭').click();
  await button('账号枢纽').click();
  const accountRows = page.getByRole('region',{name:'账号列表',exact:true}).locator('tbody tr');
  const activeRow = accountRows.filter({hasText:'GPT-001'});
  await activeRow.getByText('正在被使用',{exact:true}).waitFor();
  await activeRow.getByText('刚刚消耗',{exact:true}).waitFor();
  await page.clock.fastForward(20 * 60 * 1000);
  await activeRow.getByText(/^2[01] 分钟前消耗$/).waitFor();
  await page.clock.fastForward(11 * 60 * 1000);
  await activeRow.getByText('正在被使用',{exact:true}).waitFor({state:'hidden'});
  assert.equal(await accountRows.filter({hasText:'GPT-002'}).getByText('正在被使用',{exact:true}).count(),0);
  console.log('PASS: quota ranking, multiple card expiries, expiry priority, and recent consumption detection');
  await browser.close();
  process.exit(0);
}
if (mode === 'live') {
  await button('价格监控').click();
  await page.getByText(/商品快照/).waitFor({timeout:35000});
  const saved = JSON.parse(await (await import('node:fs/promises')).readFile(join(data,'priceai-snapshots.json'),'utf8'));
  assert(saved.snapshot_id);
  assert(saved.view.current.offers.length > 0);
  assert(saved.view.history.length >= 1);
  const current = saved.view.current;
  assert(current.sources);
  const offers = page.getByRole('table',{name:'可见报价与库存'});
  assert.equal(await offers.getByText('自建卡网',{exact:true}).count(),current.offers.filter(offer => offer.selfHosted).length);
  await page.getByRole('checkbox',{name:'过滤自建卡网'}).check();
  assert.equal(await offers.locator('tbody tr').count(),current.offers.filter(offer => offer.selfHosted !== true).length);
  assert.equal(await offers.getByText('自建卡网',{exact:true}).count(),0);
  const market = current.offers.filter(offer => offer.available && offer.selfHosted === false)
    .sort((a,b) => a.price - b.price)[0];
  assert.equal(current.sources.marketplace?.price,market?.price);
  const expected = current.sources.overall?.selfHosted || current.lowest === null ? market?.price : current.lowest;
  const latestPrice = page.getByRole('region',{name:'价格概览'}).locator('.stat-card').filter({hasText:'最新最低价'}).locator('strong');
  assert.equal(await latestPrice.textContent(),expected == null ? '—' : new Intl.NumberFormat('zh-CN',{style:'currency',currency:'CNY'}).format(expected));
  console.log('PASS: real PriceAI snapshot, storefront labels, fallback price and local history', saved.snapshot_id);
  await screenshot('price-live.png');
  await browser.close();
  process.exit(0);
}
if (mode === 'empty') {
  await button('用量统计').click();
  await button('接入默认 Codex 日志').click();
  await page.getByText(/已扫描 1 个会话日志/).waitFor();
  assert.equal(await card('Token 消耗').textContent(),'3,320');
  assert.equal(await logs.count(),2);
  assert.equal(await logs.filter({hasText:'未归属'}).count(),2);
  console.log('PASS: default CODEX_HOME sessions imported from an old vault without any log source');
  await browser.close();
  process.exit(0);
}

await button('账号枢纽').click();
const accountSearch = page.getByRole('textbox',{name:'搜索账号',exact:true});
const quickFilter = label => page.getByRole('combobox',{name:label+'筛选',exact:true});
const panelToggle = page.locator('.detailed-filters summary');
const detailedPanel = page.getByRole('region',{name:'详细筛选',exact:true});
const detailChoice = (group,name) => detailedPanel.getByRole('group',{name:group,exact:true}).getByRole('checkbox',{name,exact:true});
const statusChoice = name => detailChoice('状态',name);
const resetDetailed = detailedPanel.getByRole('button',{name:'恢复默认',exact:true});
const goReview = () => page.getByRole('navigation').getByRole('button',{name:/^待复核/}).click();
const accountRows = page.getByRole('region',{name:'账号列表',exact:true}).locator('tbody tr');
const accountRow = email => accountRows.filter({hasText:email});
assert.equal(await accountSearch.inputValue(),'');
for (const name of ['套餐','状态','改绑']) assert.equal(await quickFilter(name).inputValue(),'');
await detailedPanel.waitFor({state:'hidden'});
await panelToggle.click();
assert(await statusChoice('可用').isChecked());
assert(await statusChoice('待核验').isChecked());
assert(!await statusChoice('不可用').isChecked());
for (const status of ['需重新登录','额度用尽','工作区受限']) assert(await statusChoice(status).isChecked());
assert(await detailChoice('标签','筛选测试').isChecked());
assert(!await detailChoice('标签','无标签').isChecked());
assert(!await detailChoice('Codex 连接','未连接').isChecked());
await resetDetailed.click();
await page.keyboard.press('Escape');
await detailedPanel.waitFor({state:'hidden'});
await page.getByText('Codex 可用',{exact:true}).first().waitFor();
await page.locator('tbody tr').filter({hasText:'atlas@example.com'}).getByText('Codex 可用',{exact:true}).waitFor();
const warning = page.locator('tbody tr').filter({hasText:'poppy@example.com'}).getByText('额度不足',{exact:true});
await warning.waitFor();
assert(await warning.evaluate(el => el.classList.contains('tone-warm')));
await goReview();
assert.equal(await button('新增账号').count(),0);
const review = page.getByRole('region',{name:'待复核列表'});
const reviewRow = email => review.locator('tbody tr').filter({hasText:email});
await review.getByRole('columnheader',{name:'人工确认',exact:true}).waitFor();
assert.equal(await review.getByRole('columnheader',{name:'额度监控',exact:true}).count(),0);
assert.equal(await review.getByRole('progressbar').count(),0);
assert.equal(await reviewRow('atlas@example.com').count(),0);
assert.equal(await reviewRow('lumen@example.com').count(),0);
const reauthRow = reviewRow('mira@example.com');
await reauthRow.getByText('需重新登录',{exact:true}).first().waitFor();
const unlinkedRow = reviewRow('haven@example.com');
await unlinkedRow.getByText('未连接',{exact:true}).waitFor();
for (const row of [reviewRow('poppy@example.com'),reauthRow]) {
  await row.getByRole('button',{name:'确认可用',exact:true}).click();
  await row.waitFor({state:'hidden'});
}
await unlinkedRow.getByRole('button',{name:'标记不可用',exact:true}).click();
await unlinkedRow.waitFor({state:'hidden'});
await review.getByRole('heading',{name:'目前没有待复核的账号',exact:true}).waitFor();
await button('账号枢纽').click();
const needsLogin = accountRow('mira@example.com');
const exhausted = accountRow('lumen@example.com');
const manuallyUnavailable = accountRow('haven@example.com');
await accountRow('poppy@example.com').getByText('额度不足',{exact:true}).waitFor();
assert.equal(await needsLogin.getByTitle('Codex 核验状态').textContent(),'需重新登录');
assert.equal(await exhausted.getByTitle('Codex 核验状态').textContent(),'额度用尽');
await manuallyUnavailable.getByText('不可用',{exact:true}).waitFor();
await manuallyUnavailable.locator('.avatar-unavailable').waitFor();
await quickFilter('状态').selectOption('unavailable');
assert.equal(await accountRows.count(),1);
await manuallyUnavailable.waitFor();
await quickFilter('状态').selectOption('reauth');
assert.equal(await accountRows.count(),1);
await needsLogin.waitFor();
await quickFilter('状态').selectOption('');
await panelToggle.click();
await statusChoice('不可用').uncheck();
await manuallyUnavailable.waitFor({state:'hidden'});
await needsLogin.waitFor();
await exhausted.waitFor();
await resetDetailed.click();
await page.keyboard.press('Escape');
await detailedPanel.waitFor({state:'hidden'});
await button('查看 GPT-001 详情').click();
await reset.getByText('2',{exact:false}).first().waitFor();
assert.equal(await reset.locator('.reset-card-count').textContent(),'2张');
const [pinned] = await Promise.all([
  page.context().waitForEvent('page'), dialog.getByRole('button',{name:'置顶登录凭据',exact:true}).click(),
]);
await pinned.getByRole('heading',{name:'置顶登录凭据',exact:true}).waitFor();
await pinned.getByText('atlas@example.com',{exact:true}).waitFor();
await pinned.getByText('mock-login-password',{exact:true}).waitFor();
await pinned.getByText(/^\d{6}$/).waitFor();
await pinned.screenshot({path:join(output,'pinned-credentials.png')});
const pinnedLayout = await pinned.evaluate(() => ({height:innerHeight, content:document.documentElement.scrollHeight, inner:document.querySelector('main').getBoundingClientRect().height}));
assert(pinnedLayout.content <= pinnedLayout.height, JSON.stringify(pinnedLayout));
assert.match(appPid,/^\d+$/);
const pinCheck = `
Add-Type @'
using System;
using System.Runtime.InteropServices;
public class FloatingWindowCheck {
    public delegate bool WindowVisitor(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] public static extern bool EnumWindows(WindowVisitor visitor, IntPtr data);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr window, int index);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    public static bool HasTopmost(uint appProcess) {
        bool found = false;
        EnumWindows((window, _) => {
            uint process;
            GetWindowThreadProcessId(window, out process);
            found = process == appProcess && IsWindowVisible(window) && (GetWindowLong(window, -20) & 8) != 0;
            return !found;
        }, IntPtr.Zero);
        return found;
    }
}
'@
if (![FloatingWindowCheck]::HasTopmost(${appPid})) { exit 1 }
`;
execFileSync('powershell.exe',['-NoProfile','-NonInteractive','-EncodedCommand',Buffer.from(pinCheck,'utf16le').toString('base64')]);
for (const target of ['邮箱','密码','2FA 验证码']) {
  await pinned.getByRole('button',{name:'复制'+target,exact:true}).click();
  await pinned.getByRole('status').filter({hasText:'已复制'+target}).waitFor();
}
const credentialSection = dialog.locator('.detail-section').filter({has:page.getByRole('heading',{name:'登录凭据',exact:true})});
const connectionSection = dialog.locator('.detail-section').filter({has:page.getByRole('heading',{name:'Codex 连接',exact:true})});
assert(await connectionSection.getByRole('button',{name:'自动连接 Codex CLI',exact:true}).isEnabled());
await credentialSection.getByRole('button',{name:'自动切换 Codex 账号',exact:true}).click();
const switchConfirm = page.getByRole('dialog',{name:'自动切换 Codex 账号'});
await switchConfirm.getByText('atlas@example.com',{exact:true}).waitFor();
await switchConfirm.getByText(/无痕窗口/).waitFor();
assert(await switchConfirm.getByRole('button',{name:'退出并自动登录',exact:true}).isEnabled());
await switchConfirm.getByRole('button',{name:'取消',exact:true}).click();
await dialog.waitFor();
await button('关闭').click();
assert(!pinned.isClosed());
await Promise.all([pinned.waitForEvent('close'), button('锁定账号库').click()]);
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await heading('仪表盘').waitFor();
await button('账号枢纽').click();
for (const id of ['GPT-002','GPT-003','GPT-005']) {
  await button('查看 '+id+' 详情').click();
  await dialog.waitFor();
  assert.equal(await reset.count(),0);
  assert(await dialog.getByRole('button',{name:'自动切换 Codex 账号',exact:true}).isDisabled());
  assert(await connectionSection.getByRole('button',{name:'自动连接 Codex CLI',exact:true}).isDisabled());
  await button('关闭').click();
}
await button('使用价值').click();
const atlasRank = page.getByRole('region',{name:'Pro 使用价值排行'}).getByText('atlas@example.com',{exact:true});
await atlasRank.waitFor();
await button('查看 GPT-001 详情').click();
await button('标记不可用').click();
await dialog.getByText('不可用',{exact:true}).waitFor();
assert(await connectionSection.getByRole('button',{name:'自动连接 Codex CLI',exact:true}).isDisabled());
assert(await connectionSection.getByRole('button',{name:'重新连接',exact:true}).isDisabled());
assert(await connectionSection.getByRole('button',{name:'刷新',exact:true}).isDisabled());
assert.equal(await connectionSection.getByRole('progressbar').count(),0);
assert.equal(await reset.count(),0);
await button('关闭').click();
assert.equal(await page.getByText('atlas@example.com',{exact:true}).count(),0);
await button('仪表盘').click();
assert.equal(await page.getByLabel('Pro 账号池',{exact:true}).count(),0);
await button('账号枢纽').click();
const unavailableAtlas = page.locator('tbody tr').filter({hasText:'atlas@example.com'});
assert.equal(await unavailableAtlas.locator('.avatar').evaluate(el => getComputedStyle(el).backgroundColor),'rgb(229, 229, 229)');
assert.equal(await unavailableAtlas.locator('.avatar-gold').count(),0);
assert.equal(await unavailableAtlas.getByRole('progressbar').count(),0);
await button('查看 GPT-001 详情').click();
await button('确认可用').click();
await reset.waitFor();
assert(await connectionSection.getByRole('button',{name:'重新连接',exact:true}).isEnabled());
await button('关闭').click();
await button('使用价值').click();
await atlasRank.waitFor();
await button('账号枢纽').click();

await button('查看 GPT-001 详情').click();
await button('编辑账号').click();
const rebind = page.getByLabel('邮箱改绑',{exact:true});
assert.deepEqual(await rebind.locator('option').allTextContents(),['未改绑','已改绑','原生']);
assert.equal(await rebind.inputValue(),'unchanged');
await rebind.selectOption({label:'原生'});
const purchase = page.getByLabel('订阅购买日',{exact:true});
const legacyDay = new Date();
legacyDay.setDate(legacyDay.getDate() - 27);
assert.equal(await purchase.inputValue(), `${legacyDay.getFullYear()}-${String(legacyDay.getMonth()+1).padStart(2,'0')}-${String(legacyDay.getDate()).padStart(2,'0')}`);
await purchase.fill('2028-02-01');
await page.getByText('到期日 2028-03-02',{exact:true}).waitFor();
await button('保存账号').click();
await dialog.getByText('2028-02-01',{exact:true}).waitFor();
await dialog.getByText('2028-03-02',{exact:true}).waitFor();
const nativePill = page.locator('tbody tr').filter({hasText:'atlas@example.com'}).getByText('原生',{exact:true});
await nativePill.waitFor();
assert(await nativePill.evaluate(el => el.classList.contains('tone-blue')));
await page.locator('tbody tr').filter({hasText:'lumen@example.com'}).getByText('未改绑',{exact:true}).waitFor();

await button('关闭').click();
await button('关闭提示').click();
await button('设置与备份').click();
const startup = page.getByRole('switch',{name:/开机自启动/});
const appearance = page.getByRole('combobox',{name:'界面主题',exact:true});
assert.equal(await appearance.inputValue(),'fluent');
const backdrop = () => page.locator('html').evaluate(el => getComputedStyle(el).backgroundColor);
assert.equal(await backdrop(),'rgb(243, 245, 248)');
await appearance.selectOption('green');
assert.equal(await backdrop(),'rgb(247, 248, 243)');
await appearance.selectOption('fluent');
assert.equal(await backdrop(),'rgb(243, 245, 248)');
await startup.waitFor();
await page.getByText('默认账号库支持此选项。',{exact:true}).waitFor();
assert(await startup.isDisabled());
await page.setViewportSize({width:1420,height:900});
const wide = await page.locator('.settings-card').evaluateAll(cards => cards.map(card => {
  const box = card.getBoundingClientRect();
  return {x:box.x,y:box.y,right:box.right};
}));
assert.equal(wide[0].y,wide[1].y);
assert(wide[0].right < wide[1].x);
await screenshot('settings-wide.png');
await page.setViewportSize({width:840,height:650});
const narrow = await page.locator('.settings-card').evaluateAll(cards => cards.map(card => {
  const box = card.getBoundingClientRect();
  return {x:box.x,y:box.y,width:box.width};
}));
assert(narrow[1].y > narrow[0].y && narrow[2].y > narrow[1].y);
assert.equal(narrow[0].width,narrow[1].width);
assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
await screenshot('settings-narrow.png');

await page.setViewportSize({width:1270,height:870});
await button('用量统计').click();
await page.getByText(/已扫描 4 个会话日志/).waitFor();
assert.equal(await button('账号用量').count(),0);
assert.equal(await button('本地请求').count(),0);
assert.equal(await card('Token 消耗').textContent(),'3,320');
assert.equal(await card('请求数').textContent(),'2');
assert.equal(await card('缓存命中率').textContent(),'33.3%');
assert.equal(await page.getByRole('img',{name:'Token 消耗折线图'}).count(),1);
assert.equal(await page.locator('canvas').count(),1);
assert.equal(await page.locator('.usage-dot').count(),0);
await screenshot('usage.png');
await button('柱状图').click();
assert.equal(await page.getByRole('img',{name:'Token 消耗柱状图'}).count(),1);
assert.equal(await page.locator('canvas').count(),1);
await button('点阵图').click();
assert.equal(await page.locator('canvas').count(),0);
assert.equal(await page.locator('.usage-dot').count(),7);
await page.getByRole('button',{name:/缓存命中率.*缓存读取/}).click();
await heading('缓存命中率点阵图').waitFor();
await button('今日').click();
await page.getByText(/已扫描 4 个会话日志/).waitFor();
assert.equal(await card('请求数').textContent(),'1');
assert.equal(await page.locator('.usage-dot').count(),24);
await button('近 30 天').click();
await page.getByText(/已扫描 4 个会话日志/).waitFor();
assert.equal(await card('Token 消耗').textContent(),'3,420');
await button('按账号').click();
assert.equal(await page.getByRole('table',{name:'按账号'}).locator('tbody tr').count(),2);
await button('按模型').click();
assert.equal(await page.getByRole('table',{name:'按模型'}).locator('tbody tr').count(),2);
await button('example-unpriced-model').click();
await page.getByText(/已扫描 4 个会话日志/).waitFor();
assert.equal(await card('成本估算').textContent(),'—');
assert.equal(await page.getByLabel('筛选模型').locator('option').count(),3);
await page.getByLabel('筛选模型').selectOption('');
await page.getByText(/已扫描 4 个会话日志/).waitFor();
await button('请求日志').click();
assert.equal(await logs.count(),3);
await button('日志设置').first().click();
const sources = page.getByRole('dialog',{name:'日志设置'});
assert.equal(await sources.locator('.usage-source').count(),3);
await sources.getByText(/poppy@example.com · 自动识别/).waitFor();
const mixed = sources.getByLabel(/目录归属.*fixture-sessions-mixed/);
await mixed.selectOption({label:'GPT-001 · atlas@example.com'});
await page.getByText(/已扫描 4 个会话日志/).waitFor();
await page.waitForFunction(() => document.querySelector('table[aria-label="请求日志"] tbody')?.textContent.includes('未归属') === false);
assert.equal(await logs.filter({hasText:'未归属'}).count(),0);
await button('完成').click();
const folder = join(data,'fixture-sessions-atlas');
const newRows = Array.from({length:52},(_,index)=>({timestamp:new Date().toISOString(),type:'token_usage_record',
  payload:{response_id:'test_batch_'+index,model:'gpt-5.6-sol',usage:{input_tokens:10,cached_input_tokens:0,output_tokens:5}}}));
await writeFile(join(folder,'rollout-more.jsonl'),newRows.map(x=>JSON.stringify(x)).join('\n')+'\n');
await button('刷新用量').click();
await page.getByText(/已扫描 5 个会话日志/).waitFor();
assert.equal(await card('请求数').textContent(),'55');
assert.equal(await logs.count(),50);
await button('下一页').click();
await page.getByText('第 2 / 2 页',{exact:true}).waitFor();
assert.equal(await logs.count(),5);
await button('全部').click();
await page.getByLabel('筛选账号').selectOption({label:'GPT-003 · poppy@example.com'});
await logs.filter({hasText:'poppy@example.com'}).first().waitFor();
assert.equal(await card('Token 消耗').textContent(),'80');
assert.equal(await logs.count(),2);
await button('价格监控').click();
const priceCard = title => page.getByRole('region',{name:'价格概览'}).locator('.stat-card').filter({hasText:title}).locator('strong');
await page.getByRole('img',{name:'最低报价 K 线图'}).waitFor();
await button('分时').click();
const chart = page.getByRole('img',{name:'最低报价折线图'});
await chart.waitFor();
assert.match(await priceCard('区间峰价').textContent(), /10/);
assert.match(await priceCard('区间谷价').textContent(), /6/);
const duration = title => priceCard(title).locator('..').locator('small');
assert.equal(await duration('区间峰价').textContent(), '最长持续 1 分钟');
assert.equal(await duration('区间谷价').textContent(), '最长持续 30 分钟');
await chart.hover({position:{x:25,y:70}});
await button('渠道原').waitFor();
await chart.press('ArrowRight');
await button('渠道新').waitFor();
await chart.press('ArrowRight');
await button('卡网渠道').waitFor();
await chart.press('ArrowRight');
await button('渠道新').waitFor();
await chart.press('ArrowRight');
await button('渠道甲').waitFor();
const offers = page.getByRole('table',{name:'可见报价与库存'});
await offers.getByText('自建卡网',{exact:true}).waitFor();
const filter = page.getByRole('checkbox',{name:'过滤自建卡网'});
await filter.check();
assert.equal(await priceCard('最新最低价').textContent(), '¥11.00');
assert.equal(await priceCard('区间谷价').textContent(), '¥8.00');
assert.equal(await priceCard('区间峰价').textContent(), '¥11.00');
assert.equal(await duration('区间谷价').textContent(), '最长持续 1 小时');
assert.equal(await offers.getByText('渠道甲',{exact:true}).count(),0);
await chart.press('ArrowRight');
await button('渠道原').waitFor();
await chart.press('ArrowRight');
await button('渠道新').waitFor();
await chart.press('ArrowRight');
await button('平台商家').waitFor();
assert.match(await page.locator('.usage-chart-caption').textContent(), /9\.00/);
await chart.press('ArrowRight');
await button('渠道新').waitFor();
await chart.press('ArrowRight');
await button('渠道乙').waitFor();
assert.match(await page.locator('.usage-chart-caption').textContent(), /11\.00/);
await button('15 分钟').click();
await page.getByRole('img',{name:'最低报价 K 线图'}).waitFor();
await button('渠道乙').waitFor();
assert.match(await page.locator('.usage-chart-caption').textContent(), /11\.00 收/);
await button('近 7 天').click();
assert.match(await priceCard('区间峰价').textContent(), /17/);
await button('用量统计').click();
await button('价格监控').click();
assert(await filter.isChecked());
await filter.uncheck();
await button('分时').click();
await page.getByLabel('最高价').fill('11');
assert.equal(await page.getByRole('table',{name:'可见报价与库存'}).locator('tbody tr').count(),2);
await page.getByText('2 条有货 · 已知库存 12 · 1 条有货报价未提供数量',{exact:true}).waitFor();
await page.getByLabel('最低价').fill('15');
await page.getByText(/请输入有效的价位范围/).waitFor();
await page.getByLabel('最低价').fill('');
await screenshot('price-preview.png');
await chart.hover({position:{x:25,y:70}});
await button('渠道原').waitFor();
await button('设置与备份').click();
await appearance.selectOption('green');
await button('账号枢纽').click();
const uncheckedRow = accountRow('haven@example.com');
const hiddenRow = accountRow('mira@example.com');
const goRow = accountRow('poppy@example.com');
await uncheckedRow.getByRole('checkbox').check();
await button('标记待核验').click();
await uncheckedRow.getByText('待核验',{exact:true}).waitFor();
await hiddenRow.getByRole('checkbox').check();
await button('标记不可用').click();
await hiddenRow.getByText('不可用',{exact:true}).waitFor();
await quickFilter('状态').selectOption('unavailable');
await hiddenRow.waitFor();
await uncheckedRow.waitFor({state:'hidden'});
await quickFilter('状态').selectOption('');
assert.equal(await button('恢复默认').count(),0);
await panelToggle.click();
assert(await statusChoice('可用').isChecked());
assert(await statusChoice('待核验').isChecked());
assert(await detailChoice('改绑','原生').isChecked());
assert(await detailChoice('标签','无标签').isChecked());
assert(await detailChoice('Codex 连接','已连接').isChecked());
await statusChoice('不可用').uncheck();
await hiddenRow.waitFor({state:'hidden'});
await uncheckedRow.waitFor();
await accountRow('atlas@example.com').waitFor();
await detailChoice('套餐','Go').uncheck();
await goRow.waitFor({state:'hidden'});
await screenshot('detailed-filters.png');
await page.keyboard.press('Escape');
await detailedPanel.waitFor({state:'hidden'});
const quickChoices = [['套餐','pro'], ['状态','available'], ['改绑','native']];
for (const [name,value] of quickChoices) await quickFilter(name).selectOption(value);
await accountSearch.fill('atlas@example.com');
await accountRow('atlas@example.com').waitFor();
assert.equal(await accountRows.count(),1);
await goReview();
assert.equal(await accountSearch.inputValue(),'');
await panelToggle.click();
assert(await statusChoice('不可用').isChecked());
await detailedPanel.getByRole('heading',{name:'详细筛选',exact:true}).waitFor();
await reviewRow('haven@example.com').waitFor();
await button('账号枢纽').click();
assert.equal(await accountSearch.inputValue(),'');
for (const [name] of quickChoices) assert.equal(await quickFilter(name).inputValue(),'');
await detailedPanel.waitFor({state:'hidden'});
await hiddenRow.waitFor({state:'hidden'});
await goRow.waitFor({state:'hidden'});
await page.getByRole('button',{name:/^全部账号/}).click();
assert.equal(await accountSearch.inputValue(),'');
await goRow.waitFor();
await hiddenRow.waitFor();
await button('账号枢纽').click();
await hiddenRow.waitFor({state:'hidden'});
for (const [name,value] of quickChoices) await quickFilter(name).selectOption(value);
await accountSearch.fill('atlas@example.com');

await button('锁定账号库').click();
await heading('解锁账号库').waitFor();
assert.equal(await page.locator('.window-frame .local-badge').count(),0);
await page.reload();
await heading('解锁账号库').waitFor();
assert.equal(await backdrop(),'rgb(247, 248, 243)');
assert.equal(await page.getByRole('table',{name:'请求日志'}).count(),0);
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await button('账号枢纽').click();
assert.equal(await accountSearch.inputValue(),'');
for (const [name] of quickChoices) assert.equal(await quickFilter(name).inputValue(),'');
await page.getByRole('button',{name:/^全部账号/}).click();
await goRow.getByText('额度不足',{exact:true}).waitFor();
await button('账号枢纽').click();
await detailedPanel.waitFor({state:'hidden'});
await hiddenRow.waitFor({state:'hidden'});
await goRow.waitFor({state:'hidden'});
await accountSearch.fill('haven@example.com');
await panelToggle.click();
assert(await statusChoice('待核验').isChecked());
assert(await statusChoice('可用').isChecked());
assert(!await statusChoice('不可用').isChecked());
assert(!await detailChoice('套餐','Go').isChecked());
await resetDetailed.click();
assert.equal(await accountSearch.inputValue(),'haven@example.com');
assert(await statusChoice('不可用').isChecked());
assert(await detailChoice('套餐','Go').isChecked());
await accountSearch.click();
await detailedPanel.waitFor({state:'hidden'});
assert.equal(await accountRows.count(),1);
await button('清空搜索').click();
assert.equal(await accountSearch.inputValue(),'');
await hiddenRow.waitFor();
await goRow.waitFor();
await button('锁定账号库').click();
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await button('账号枢纽').click();
assert.equal(await accountSearch.inputValue(),'');
await detailedPanel.waitFor({state:'hidden'});
await panelToggle.click();
for (const name of ['待核验','可用','不可用']) assert(await statusChoice(name).isChecked());
assert(await detailChoice('套餐','Go').isChecked());
assert(await detailChoice('标签','筛选测试').isChecked());
assert(await detailChoice('Codex 连接','已连接').isChecked());
await hiddenRow.waitFor();
console.log('PASS: Codex status priority, manual-only unavailable filters, both review actions, persisted filters, quota, usage and prices');
await browser.close();
