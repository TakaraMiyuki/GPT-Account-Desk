import assert from 'node:assert/strict';
import {createHash, createCipheriv, hkdfSync, randomBytes, randomUUID} from 'node:crypto';
import {mkdir, readFile, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';

export async function seed(home, accounts, now) {
  const dir = join(home,'sessions');
  await mkdir(dir,{recursive:true});
  accounts[0].owner={userId:'user_fixture_0',confirmedAt:now-9000};
  accounts[0].desktopWindows=[[now+1200,now+50000]];
  const logs=new DatabaseSync(join(home,'logs_2.sqlite'));
  const history=new DatabaseSync(join(home,'thread_history_1.sqlite'));
  logs.exec('CREATE TABLE logs(ts INTEGER,ts_nanos INTEGER,thread_id TEXT,level TEXT,target TEXT,feedback_log_body TEXT)');
  history.exec('CREATE TABLE thread_turns(turn_id TEXT,thread_id TEXT,started_at INTEGER,completed_at INTEGER,status TEXT,first_user_item_id TEXT,error_json TEXT)');
  const thread=randomUUID();
  const entry=(at,type,payload)=>JSON.stringify({timestamp:new Date(at*1000).toISOString(),type,payload});
  const rows=[entry(now-9000,'session_meta',{id:thread,creator_user_id:'unrelated_creator'})];
  for(const [i,offset] of [2400,600,20].entries()){
    const at=now-offset, turn_id=randomUUID();
    rows.push(entry(at-3,'turn_context',{turn_id,model:'test-model',effort:'high'}));
    if(i<2) rows.push(entry(at,'event_msg',{type:'token_count',rate_limits:{limit_id:'codex',
      primary:{window_minutes:300,resets_at:now+1200+i,used_percent:32},
      secondary:{window_minutes:10080,resets_at:now+50000,used_percent:42}}}));
    history.prepare("INSERT INTO thread_turns VALUES(?,?,?,?,?,'mock',NULL)").run(turn_id,thread,at-5,at+10,i?'interrupted':'completed');
    const emit=(n,kind)=>logs.prepare("INSERT INTO logs VALUES(?,?,?,'WARN','codex_core::responses_retry',?)").run(at+(i===2?n:0),n,thread,
      'model=test-model retrying response stream turn_id='+turn_id+' request=Sampling retries=1 max_retries=5 delay=353.992s error_kind="'+kind+'"');
    emit(1,'server_overloaded');
    if(i===0) emit(2,'server_overloaded');
    if(i===1) emit(3,'connection_failed');
    if(i===2) { emit(2,'request_timeout'); emit(3,'stream'); }
  }
  logs.close();
  history.close();
  await writeFile(join(dir,'rollout-'+thread+'.jsonl'),rows.join('\n')+'\n');
}

export async function seedHistory(data, key, salt, accounts, now) {
  const switches = [
    {id:randomUUID(),at:now-97000,end:now-97000,target:accounts[1].id,team:false,teamNumber:null,result:'verified'},
    {id:randomUUID(),at:now-4100,end:now-4000,target:null,team:true,teamNumber:33,result:'success'},
    {id:randomUUID(),at:now-2700,end:now-2600,target:accounts[0].id,team:false,teamNumber:null,result:'success'},
    {id:randomUUID(),at:now-1500,end:now-1500,target:accounts[2].id,mode:'temporary',team:false,teamNumber:null,result:'recovered'},
    {id:randomUUID(),at:now-900,end:now-895,target:accounts[2].id,mode:'independent',team:false,teamNumber:null,result:'success'},
    {id:randomUUID(),at:now-300,end:now-280,target:accounts[1].id,team:false,teamNumber:null,result:'failed'},
  ];
  function encode(switches){
  const bytes=Buffer.from(JSON.stringify({switches,events:{},paused:{}}));
  const subkey=hkdfSync('sha256',key,Buffer.from('account-desk-team'),Buffer.from('account-desk-health-v1'),32);
  const nonce=randomBytes(12);
  const header=Buffer.concat([Buffer.from('ACCOUNT-DESK-USAGE\x01'),nonce]);
  const cipher=createCipheriv('aes-256-gcm',subkey,nonce);
  cipher.setAAD(header);
  return Buffer.concat([header,cipher.update(bytes),cipher.final(),cipher.getAuthTag()]);
  }
  const journal=encode(switches);
  await writeFile(join(data,'verified-fixture.bin'),encode([...switches,
    {id:randomUUID(),at:now,end:now,target:accounts[0].id,team:false,teamNumber:null,result:'verified'}
  ]));
  const file='health-'+salt.toString('hex')+'.cache';
  await writeFile(join(data,file),journal);
  await writeFile(join(data,'initial-history.json'),JSON.stringify({
    file, hash:createHash('sha256').update(journal).digest('hex'),
  }));
}

export async function verify(page, screenshot, data){
  const button=name=>page.getByRole('button',{name,exact:true});
  const initial=JSON.parse(await readFile(join(data,'initial-history.json'),'utf8'));
  const journalHash=async()=>createHash('sha256').update(await readFile(join(data,initial.file))).digest('hex');
  const nav=page.getByRole('navigation',{name:'主要导航'});
  await page.setViewportSize({width:1280,height:890});
  assert.equal(await journalHash(),initial.hash);
  const history=nav.getByRole('group',{name:'账号管理'}).getByRole('button',{name:'历史记录',exact:true});
  await history.click();
  await page.locator('.hd-summary').waitFor();
  assert.equal(await page.getByLabel('时间范围').inputValue(),'0');
  await page.getByLabel('时间范围').selectOption('30');
  await page.getByLabel('搜索账号编号').fill('001');
  assert.equal(await page.locator('.hd-switch strong').count(),1);
  await page.getByLabel('搜索账号编号').fill('');
  await page.locator('.hd-summary [data-kind=issue]').click();
  assert.equal(await page.locator('.hd-switch strong').count(),1);
  await page.locator('.hd-summary [data-kind=all]').click();
  await page.locator('.hd-switch').getByText('未完成',{exact:true}).waitFor();
  assert.equal(await journalHash(),initial.hash,'switch history must not import Codex logs');
  const switched=page.locator('.hd-switch').filter({has:page.locator('strong',{hasText:'GPT-001'})});
  assert.match(await switched.innerText(),/团队 GPT-033/);
  assert.doesNotMatch(await page.locator('.health').innerText(),/随后 30|评级|诊断/);
  await page.getByLabel('筛选账号').selectOption('team');
  assert.equal(await page.locator('.hd-switch strong').count(),1);
  await page.getByLabel('筛选账号').selectOption('');
  assert.ok(await page.locator('.hd-day').count()>=2);
  assert.equal(await page.locator('.hd-head button').count(),0);
  assert.equal(await page.locator('.hd-switch strong').first().innerText(),'GPT-002');
  await page.getByLabel('时间范围').selectOption('1');
  assert.equal(await page.locator('.hd-switch strong').count(),5);
  await page.getByText('已补录',{exact:true}).waitFor();
  const unused = await page.locator('.hd-switch:has(.hd-no-use) strong').allInnerTexts();
  assert.deepEqual(unused.filter(n=>n==='GPT-003'),['GPT-003','GPT-003']);
  assert.ok(!unused.includes('GPT-002'));
  await page.locator('.hd-summary [data-kind=idle]').click();
  await page.locator('.hd-summary [data-kind=idle][aria-pressed=true]').waitFor();
  assert.deepEqual(await page.locator('.hd-switch strong').allInnerTexts(),unused);
  await button('重置筛选').click();
  await page.getByLabel('时间范围').selectOption('30');
  await screenshot('history-switches.png');
  const verifyWidth=async()=>assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth &&
    document.querySelector('.hd-time-heading').clientHeight < 35 &&
    [...document.querySelectorAll('.health, .hd-line, .hd-path, .hd-identity, .hd-grid, .hd-use, .hd-assign')].every(el=>el.scrollWidth<=el.clientWidth+1)));
  await page.setViewportSize({width:840,height:760});
  await screenshot('history-switches-narrow.png');
  await verifyWidth();
  await page.setViewportSize({width:1280,height:890});
  assert.equal(await journalHash(),initial.hash);
  const manual = page.locator('.hd-assign');
  const checkRing = async locator => {
    const avatar=locator.locator('.avatar').first();
    await avatar.waitFor();
    assert.deepEqual(await avatar.evaluate(el=>{
      const css=getComputedStyle(el);
      // WebView rounds the outline to device pixels at non-integer scaling.
      return [css.outlineColor,Math.round(parseFloat(css.outlineWidth)),css.outlineStyle,!!el.querySelector('canvas')];
    }),['rgb(244, 189, 19)',2,'solid',true]);
  };
  const choose = async number => {
    await page.getByLabel('选择本地账号').selectOption({label:number});
    await button('保存指定').click();
    await page.locator('.hd-dialog').waitFor({state:'detached'});
  };
  await manual.click();
  await choose('GPT-003');
  await button('刷新记录').click();
  await checkRing(manual);
  await screenshot('history-switch-label.png');
  assert.match(await manual.innerText(),/GPT-003/);
  assert.equal(await page.locator('.hd-switch strong').last().innerText(),'GPT-002');
  await manual.click();
  await button('清除指定').click();
  await manual.getByText('未知').waitFor();
  const beforeLogs=await journalHash();
  await button('Codex 记录').click();
  await page.getByText('周窗口推定',{exact:true}).first().waitFor();
  assert.notEqual(await journalHash(),beforeLogs,'explicit request should import history');
  assert.equal(await page.locator('.hd-head button,.hd-use i,.hd-use progress').count(),0);
  assert.match(await page.locator('.hd-head').innerText(),/当时已用比例/);
  assert.match(await page.locator('.hd-usage').first().innerText(),/未记录/);
  assert.match(await page.locator('.hd-usage').nth(1).innerText(),/已用 32%[\s\S]*已用 42%/);
  const filters=page.locator('.hd-tools');
  const merged=page.getByRole('checkbox',{name:'按轮次合并'});
  const bundles=page.locator('.hd-bundle');
  assert(await merged.isChecked());
  assert.match(await filters.innerText(),/3 轮 · 8 条记录/);
  assert.equal(await bundles.count(),3);
  assert.equal(await page.locator('.hd-child').count(),0);
  await bundles.first().click();
  assert.equal(await page.locator('.hd-child').count(),3);
  await screenshot('history-expanded.png');
  await bundles.first().click();
  await merged.uncheck();
  assert.equal(await page.locator('.hd-event:not(.hd-head)').count(),8);
  await merged.check();
  await page.getByLabel('筛选事件').selectOption('over');
  assert.match(await filters.innerText(),/3 轮 · 4 条记录/);
  assert.equal(await bundles.count(),1);
  assert.match(await bundles.innerText(),/超载重试 × 2/);
  await bundles.click();
  assert.equal(await page.locator('.hd-child').getByText('双窗口匹配',{exact:true}).count(),2);
  await bundles.click();
  assert.doesNotMatch(await page.locator('.health').innerText(),/反复超载|严重超载|暂停|工单|诊断|建议|自动更新/);
  assert.equal(await nav.getByRole('button',{name:'历史记录',exact:true}).locator('small').count(),0);
  await screenshot('history-events.png');
  await page.getByLabel('筛选账号').selectOption({label:'GPT-001'});
  assert.match(await filters.innerText(),/2 轮 · 3 条记录/);
  await page.getByLabel('筛选事件').selectOption('connection_failed');
  assert.match(await page.locator('.hd-event:not(.hd-head)').innerText(),/连接失败/);
  await page.getByLabel('筛选账号').selectOption('unknown');
  await button('清除筛选').waitFor();
  await button('清除筛选').click();
  assert.equal(await page.getByLabel('筛选账号').inputValue(),'');
  await page.getByLabel('筛选账号').selectOption('unknown');
  await page.getByLabel('筛选事件').selectOption('over');
  await page.getByText('证据不足',{exact:true}).waitFor();
  await page.setViewportSize({width:840,height:760});
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  await screenshot('history-narrow.png');
  await verifyWidth();
  await manual.click();
  const scope = page.getByRole('checkbox',{name:/应用到本轮所有未归属记录/});
  assert.equal(await scope.isChecked(),false);
  assert.match(await page.locator('.hd-scope').innerText(),/3 条[\s\S]*其中 2 条/);
  await screenshot('history-choose.png');
  await choose('GPT-002');
  await button('刷新记录').click();
  await manual.getByText('手动指定').waitFor();
  await checkRing(manual);
  assert.match(await manual.innerText(),/GPT-002/);
  await page.getByLabel('筛选账号').selectOption({label:'GPT-002'});
  assert.match(await filters.innerText(),/1 轮 · 1 条记录/);
  await manual.click();
  await choose('GPT-003');
  assert.match(await manual.innerText(),/GPT-003/);
  await manual.click();
  await button('清除指定').click();
  await manual.getByText('证据不足').waitFor();
  await button('刷新记录').click();
  await manual.getByText('未归属').waitFor();
  await button('重置筛选').click();
  await bundles.first().click();
  await manual.first().click();
  await scope.check();
  await page.getByLabel('选择本地账号').selectOption({label:'GPT-003'});
  await screenshot('history-apply-turn.png');
  await button('保存 3 条').click();
  await page.locator('.hd-dialog').waitFor({state:'detached'});
  assert.equal(await manual.count(),3);
  await checkRing(manual);
  await checkRing(bundles.first());
  await screenshot('history-yellow.png');
  await button('刷新记录').click();
  await bundles.first().getByText('GPT-003').waitFor();
  await bundles.first().click();
  assert.equal(await manual.getByText('GPT-003').count(),3);
  await manual.first().click();
  await button('清除指定').click();
  await bundles.first().getByText('多种归属').waitFor();
  assert.equal(await manual.getByText('GPT-003').count(),2);
  await bundles.first().click();
  await screenshot('history-events-narrow.png');
  await verifyWidth();
  await page.setViewportSize({width:1280,height:890});
  await button('切换历史').click();
  await page.locator('.local-login-status').click();
  // The packaged monitor reads auth.json, so an isolated fixture without
  // a session must stay signed out. Simulate the journal update separately.
  await page.locator('.local-login-status',{hasText:'未登录 ChatGPT'}).waitFor();
  assert.match(initial.file,/^health-[0-9a-f]{32}\.cache$/);
  await writeFile(join(data,initial.file),await readFile(join(data,'verified-fixture.bin')));
  await button('刷新记录').click();
  await page.locator('.hd-switch:not(.hd-head)').first().getByText('核验通过',{exact:true}).waitFor();
  assert.equal(await page.locator('.hd-switch strong').first().innerText(),'GPT-001');
  await button('设置').click();
  await button('预览夜间').click();
  await history.click();
  await page.locator('.hd-switch strong').first().waitFor();
  await screenshot('history-night.png');
  await verifyWidth();
  console.log('PASS: grouped and flat history, retry details, batch preview, manual avatar rings, refresh, undo, mixed identities and filters');
}
