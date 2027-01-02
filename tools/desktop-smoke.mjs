import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { argon2Sync, createCipheriv, hkdfSync, randomBytes, randomUUID } from 'node:crypto';
import { mkdir, readdir, readFile, rename, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { zstdCompressSync } from 'node:zlib';
import { chromium } from 'playwright-core';

const [mode, dataDir, endpoint, output, appPid, clipboardMode, expectedBuild] = process.argv.slice(2);
const skipClipboard = clipboardMode === 'skip-clipboard';
if (skipClipboard) console.log('SKIP: real system clipboard reads and writes');
const data = resolve(dataDir);
const localHome = join(data, 'default-codex');
const localLoginFile = join(localHome, 'login.json');
const master = 'Synthetic quota regression vault!42';

async function writeTeamSecrets(data, key, token, teamKey) {
  const secretKey = Buffer.from(hkdfSync('sha256', key, Buffer.from('account-desk-team'),
    Buffer.from('account-desk-team-secrets-v1'), 32));
  const payload = Buffer.from(JSON.stringify({token, teamKey, keyVersion:1}));
  const secretNonce = randomBytes(12);
  const secretHeader = Buffer.concat([Buffer.from('ACCOUNT-DESK-TEAM-SECRETS'), secretNonce]);
  const secretCipher = createCipheriv('aes-256-gcm', secretKey, secretNonce);
  secretCipher.setAAD(secretHeader);
  const secretFile = Buffer.concat([secretHeader, secretCipher.update(payload), secretCipher.final(), secretCipher.getAuthTag()]);
  await writeFile(join(data,'team-secrets.cache'), secretFile);
}

async function fixture() {
  const now = Math.floor(Date.now() / 1000);
  await mkdir(data, {recursive: true});
  const accounts = [];
  const plans = ['plus','plus','team','pro','pro','pro','pro','pro','go','prolite','business','promax',null,'free','unknown'];
  const performanceCount = endpoint === 'PerformanceLarge' ? 450 : endpoint === 'Performance' ? 150 : 0;
  const poolPlans = performanceCount ? Array.from({length:performanceCount}, (_,i) => plans[i % plans.length]) : plans;
  const scenarios = mode === 'pool-fixture' ? poolPlans.map((plan, index) => ({
    email:`pool${index}@example.com`,manualPlan:plan === 'free' || plan === 'unknown' ? plan
      : plan === 'team' || !plan ? 'team' : index < 3 ? 'plus' : 'pro',manualStatus:'available',
    plan,purchase:[0,-3,-12][index],short:[40,100,100][index] ?? (index > 12 ? 50 : 0),
    week:[100,100,100,99][index] ?? (index > 12 ? 50 : 0),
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
    {email:'weekly@example.com',manualPlan:'business',manualStatus:'available',plan:'self_serve_business_prolite',week:18,cards:0,period:10080},
    {email:'daily@example.com',manualPlan:'free',manualStatus:'available',plan:'free',short:22,cards:0,period:1440},
  ] : [
    {email: 'atlas@example.com', manualPlan:'free', manualStatus:'available', plan:'pro',
      short:32, week:53, cards:2, renewal:-27},
    {email: 'lumen@example.com', manualPlan:'plus', manualStatus:'available', plan:'plus',
      short:100, week:23, cards:0, reached:'rate_limit_reached'},
    {email: 'poppy@example.com', manualPlan:'unknown', manualStatus:'unchecked', plan:'go',
      short:90, week:96, cards:null, purchase:-34},
    {email: 'mira@example.com', manualPlan:'free', manualStatus:'available', plan:'free',
      short:0, cards:0, revoked:true},
    {email: 'haven@example.com', manualPlan:'free', manualStatus:'available', purchase:-34},
  ];
  if(endpoint==='Fingerprint')Object.assign(scenarios[4],{plan:'free',short:2,week:3,cards:0,resetMinutes:240,weekDays:6});
  if(mode==='team-live-fixture'&&process.env.QA_SECOND_DEVICE==='1'){
    for(const item of scenarios)if(item.email!=='haven@example.com')item.email='second-'+item.email;
  }
  // Same export on independent synthetic machines, with isolated CLI homes.
  if(mode==='team-fixture'){
    scenarios[1].skydive={limitId:'skydive',isTrial:true,willReset:false,
      primary:{usedPercent:34.5,windowDurationMins:10080,resetsAt:now+2*86400}};
    // Include a large set of genuinely empty windows alongside partially used accounts.
    for(let i=0;i<19;i++)scenarios.push({
      email:(i%2?'extra-':'sort-')+i+'@example.com',manualPlan:'pro',manualStatus:'available',
      plan:'pro',short:0,week:i<5?7+i:0,cards:0,
    });
    scenarios.push({email:'unlinked@example.com',manualPlan:'free',manualStatus:'available'});
  }
  if(mode==='team-live-fixture'&&process.env.QA_DISTINCT_PERSONAL==='1'){
    for(const item of scenarios)item.email='k2-'+item.email;
  }
  const cohort = mode==='team-live-fixture' && process.env.QA_TEAM_ACCOUNT_IDS ? JSON.parse(process.env.QA_TEAM_ACCOUNT_IDS) : null;
  if(cohort){
    scenarios[4].plan='plus';
    while(scenarios.length<cohort.length)scenarios.push({...scenarios[0],email:'cohort'+scenarios.length+'@example.com'});
  }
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
  if (method === 'account/read' && fs.existsSync('hold-profile')) {
    fs.writeFileSync('profile-running','1');
    const wait = new Int32Array(new SharedArrayBuffer(4));
    for (let i=0; i<400 && !fs.existsSync('release-profile'); i++) Atomics.wait(wait,0,0,25);
  }
  if (method === 'account/read' && (scenario.revoked || fs.existsSync('revoke-profile'))) {
    fs.appendFileSync('rejected-checks.txt','x');
    console.error('ERROR codex_login::auth::manager: Failed to refresh token status=401 Unauthorized');
    return;
  }
  if (method === 'account/read') result = {account: {type:'chatgpt',email:scenario.email,planType:scenario.manualPlan},userId:(scenario.email.startsWith('second-')?'user_second_':'user_fixture_')+scenario.index};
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
    result = {rateLimitsByLimitId:{...(scenario.skydive ? {skydive:scenario.skydive} : {}),codex:{limitId:'codex',planType:scenario.plan,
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
      // Simulate an earlier authorization rejection without a background profile scan.
      if (mode === 'team-fixture' && settings.revoked) link.observation.state = 'reauth';
      if (mode === 'fixture' && index === 0) {
        link.observation.state = 'unreachable';
        link.observation.checkedAt = now - 901;
        link.observation.detail = '模拟上一次额度检查超时。';
        link.quotaHistory = [[now - 3600,12,now + 8100,33,now + 3 * 86400],
          [now - 1800,22,now + 8100,43,now + 3 * 86400]];
      }
      // These views used to get their initial data from the removed CLI polling job.
      if (endpoint === 'Cluster' || endpoint === 'Pool' || (endpoint === 'Compact' && index === 0)) {
        const windows = [{durationMinutes:300,usedPercent:settings.short,resetsAt:now+(settings.resetMinutes??135)*60},
          {durationMinutes:10080,usedPercent:settings.week,resetsAt:now+Math.round((settings.weekDays??3)*86400)}];
        Object.assign(link.observation,{state:'connected',plan:settings.plan,userId:'user_fixture_'+index,
          checkedAt:now,lastSuccessAt:now,onlineVerifiedAt:now,detail:null,
          quota:{windows,status:settings.reached?'limitReached':'available',resetCards:settings.cards}});
      }
      if(mode==='ranking-fixture'){
        const windows=settings.period?[{durationMinutes:settings.period,usedPercent:settings.week??settings.short,resetsAt:now+86400}]:
          [{durationMinutes:300,usedPercent:settings.short,resetsAt:now+(settings.resetMinutes??135)*60},
           {durationMinutes:10080,usedPercent:settings.week,resetsAt:now+Math.round((settings.weekDays??3)*86400)}];
        const cardExpiries=settings.cards?(settings.cardDays??[4]).map(days=>now+Math.round(days*86400)):[];
        Object.assign(link.observation,{state:settings.network?'unreachable':'connected',plan:settings.plan,userId:'user_fixture_'+index,
          checkedAt:now,lastSuccessAt:now,onlineVerifiedAt:now,quota:{windows,status:settings.reached?'limitReached':'available',
          resetCards:settings.cards,cardExpiries,nextCardExpiry:cardExpiries[0]??null}});
      }
      if (mode === 'pool-fixture' && index < 3) {
        const shortReset = now + settings.resetMinutes * 60;
        const weekReset = now + Math.round(settings.weekDays * 86400);
        link.quotaHistory = [[now - 3 * 86400 + 60, 0, null, 0, weekReset],
          [now - 2 * 3600 + 60, 0, shortReset, 95, weekReset]];
      }
    }
    // Cluster layout seeds its scatter from the UUID. Use the same deterministic
    // cohort as performance runs so drag/drop and geometry checks are repeatable.
    const id = performanceCount || endpoint === 'Cluster' ? '00000000-0000-4000-8000-' + String(index + 1).padStart(12, '0')
      : cohort?.[index] ?? randomUUID();
    accounts.push({id,number:'GPT-'+String(index+1).padStart(3,'0'),email:settings.email,
      previousEmail:'',plan:settings.manualPlan,availability:settings.manualStatus,rebind:['unknown','pending','changed','unchanged','unknown'][index % 5],
      rebindDate:'',renewalDate:settings.renewal === undefined ? '' : day(settings.renewal),
      ...(settings.purchase === undefined ? {} : {subscriptionPurchaseDate:day(settings.purchase)}),
      ...(endpoint==='Editor'&&index===0?{fingerprint:{model:'fixture',effort:'low',status:'ok',prediction:'gpt-6.3-luna-4',predictionName:'GPT-6.3 Luna 4',probability:0.971,usedOutputs:3,results:[],detectedAt:now}}:{}),
      twoFactor:'none',notes:'用于验证的模拟账号',tags:mode === 'fixture' && index === 0 ? (endpoint==='Editor'?['筛选测试','这是旧的超长标签']:['筛选测试']) : [],
      verifiedAt:settings.manualStatus==='unchecked'?null:now,updatedAt:now,
      password:((mode === 'fixture' || mode === 'team-fixture' || mode === 'team-live-fixture') && index === 0)
        || (endpoint === 'CodexSafety' && index === 4) ? 'mock-login-password' : '',
      totp:(mode === 'fixture' || mode === 'team-fixture' || mode === 'team-live-fixture') && index === 0 ? 'GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ' : '',link});
  }
  if(mode==='team-live-fixture'&&process.env.QA_SECOND_DEVICE==='1'&&process.env.TEAM_JOIN_FIXTURE==='1'){
    const candidate=accounts.find(a=>a.email==='haven@example.com');
    candidate.number='GPT-842';
    candidate.notes='仅在辅助设备留存的原始备注';
    candidate.password='fixture-local-only';
  }
  if (process.env.QA_LEGACY_CONFLICT_ONLY === '1' && process.env.TEAM_JOIN_FIXTURE === '1') {
    const row = accounts.find(a => a.email === 'haven@example.com');
    const personal = process.env.QA_SECOND_DEVICE === '1';
    row.number = personal ? 'GPT-066' : 'GPT-011';
    if (personal) row.tags.push('同步冲突');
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
  if (endpoint === 'DefaultLogs') {
    const archive = join(localHome,'archived_sessions');
    const sessions = join(localHome,'sessions');
    await mkdir(archive,{recursive:true});
    await mkdir(sessions,{recursive:true});
    const archived = [a,record('resp_archived',400,100,20,-3)];
    await writeFile(join(archive,'rollout-archived.jsonl.zst'),
      zstdCompressSync(Buffer.from(archived.map(x=>JSON.stringify(x)).join('\n')+'\n')));
    // Exercise a full-history total above u32::MAX without changing the week.
    const older = Array.from({length:22000}, (_,i) =>
      JSON.stringify(record('resp_old_'+i,199500,195000,500,-45)));
    await writeFile(join(sessions,'rollout-older.jsonl.zst'),
      zstdCompressSync(Buffer.from(older.join('\n')+'\n')));
  }
  const usageSources = mode === 'empty-fixture' || mode === 'store-fixture' ? [] : [
    {id:randomUUID(),accountId:accounts[0].id,folder:linked},
    {id:randomUUID(),accountId:null,folder:mixed}
  ];
  if (mode === 'store-fixture') for (const account of accounts) account.link = null;
  if (mode==='team-fixture' || endpoint==='Cluster' || endpoint==='Pool') {
    await mkdir(join(data,'desktop-local'),{recursive:true});
    for(const [index,row] of accounts.entries()){
      const scenario=scenarios[index];
      if(!scenario.plan || scenario.revoked)continue;
      await writeFile(join(data,'desktop-local',row.id+'.dpapi'),'mock-indicator-only');
      row.desktop=mode==='pool-fixture'?{...row.link.observation,workspaceId:'fixture-'+index}:
        {state:'connected',email:row.email,userId:'user_fixture_'+index,
        workspaceId:'fixture-'+index,plan:scenario.plan,checkedAt:now,onlineVerifiedAt:now,lastSuccessAt:now,
        quota:{status:'available',windows:[{durationMinutes:300,usedPercent:0,resetsAt:now+3600},{durationMinutes:10080,usedPercent:0,resetsAt:now+86400}]}};
    }
  }
  if (endpoint === 'Fingerprint' || endpoint === 'CodexSafety') {
    for (const [index, days] of [7,2,1,-1].entries()) {
      accounts[index].subscriptionPurchaseDate=day(days-30);
      if(index<2)accounts[index].desktop={state:'connected',email:accounts[index].email,userId:'user_'+index,workspaceId:'fake-space-'+index,
        plan:scenarios[index].plan,checkedAt:now,onlineVerifiedAt:now,lastSuccessAt:now,quota:{status:'available',windows:[{durationMinutes:300,usedPercent:5,resetsAt:now+3000}]}};

    }
    const row=accounts[4];
    row.link=null;
    row.desktop={state:'connected',email:row.email,userId:'user_haven',workspaceId:'fake-space',
      plan:'free',checkedAt:now,onlineVerifiedAt:now,lastSuccessAt:now,quota:{status:'available',windows:[{durationMinutes:300,usedPercent:2,resetsAt:now+3000}]},
      subscriptionCheck:{source:'subscription',until:now+7*86400+3600,checkedAt:now}};
    await mkdir(join(data,'desktop-local'),{recursive:true});
    for(const candidate of [accounts[0],accounts[1],row]){
      await writeFile(join(data,'desktop-local',candidate.id+'.dpapi'),'mock-indicator-only');
    }
  }
  if (performanceCount) accounts.forEach((a, i) => {
    a.tags = ['项目' + (i % 10), '观察期', '测试账号'];
    if (a.link) Object.assign(a.link.observation, {
      plan: a.plan, quota: {status:'available', windows:[300,10080].map(durationMinutes => ({
        durationMinutes, usedPercent:i % 101, resetsAt:now + durationMinutes * 50,
      }))},
    });
  });
  if (endpoint === 'Health') await (await import('./health-smoke.mjs')).seed(localHome, accounts, now);
  // Fingerprint and cluster flows use simulated, account-scoped routes only.
  const accountEgress = ['Fingerprint','CodexSafety','Cluster'].includes(endpoint)
    ? Object.fromEntries(accounts.filter((_,i)=>endpoint==='Cluster'||i<2||i===4)
        .map((row,i)=>[row.id,{url:'http://127.0.0.1:'+(18101+i)}])) : {};
  const clear = Buffer.from(JSON.stringify({accounts,accountEgress,usageSources,manualOrder:false,hasCustomOrder:false,
    ...(mode === 'fixture' ? {accountFilters:{query:'旧搜索',plan:'plus',availability:'available',rebind:'native',
      detailed:{availabilities:['unchecked','available'],tags:['筛选测试'],connections:['connected']}}} : {}),
    settings:{lockMinutes:5,reviewDays:30,autoRefreshMinutes:0,
      ...(performanceCount || endpoint==='Cluster' ? {codexRefreshMinutes:0, desktopMonitor:false} : {}),
      // Keep the pre-join phase separate from the cohort scheduler test.
      ...(cohort && process.env.TEAM_JOIN_FIXTURE === '1' ? {codexRefreshMinutes:0} : {}),
      ...(mode==='team-fixture'||endpoint==='Compact'?{desktopMonitor:false}:{}),
      ...(endpoint==='CodexSafety'?{codexRefreshMinutes:5,autoRefreshAccounts:[]}: {})}}));
  const nonce = randomBytes(12);
  const salt = randomBytes(16);
  const key = argon2Sync('argon2id', {message:Buffer.from(master),nonce:salt,parallelism:1,tagLength:32,memory:65536,passes:3});
  if (endpoint === 'Health') await (await import('./health-smoke.mjs')).seedHistory(data, key, salt, accounts, now);
  const header = Buffer.concat([Buffer.from('ACCOUNT-DESK\x01'),salt,nonce]);
  const cipher = createCipheriv('aes-256-gcm',key,nonce);
  cipher.setAAD(header);
  const encrypted = Buffer.concat([header,cipher.update(clear),cipher.final(),cipher.getAuthTag()]);
  await writeFile(join(data,'accounts.vault'),encrypted);
  await writeFile(join(data,'codex-path.txt'),mode === 'store-fixture' ? join(data,'expired','codex.exe') : process.execPath);
  if (mode === 'fixture' || mode === 'team-live-fixture') {
    await mkdir(localHome,{recursive:true});
    await writeFile(join(localHome,'package.json'), JSON.stringify({type:'commonjs'}));
    await writeFile(join(localHome,'app-server'), String.raw`
const fs = require('node:fs');
if (process.argv.includes('-c') || process.env.CODEX_HOME !== process.cwd()) process.exit(1);
fs.appendFileSync('local-launches.txt','x');
if (fs.existsSync('hold-check') && !fs.existsSync('check-running')) {
  fs.writeFileSync('check-running','1');
  const wait = new Int32Array(new SharedArrayBuffer(4));
  for (let i=0; i<300 && !fs.existsSync('release-check'); i++) Atomics.wait(wait,0,0,25);
}
require('node:readline').createInterface({input:process.stdin}).on('line', line => {
  const {id,method,params} = JSON.parse(line);
  if (method === 'initialized') return;
  let result = {};
  if (method === 'account/read' && params.refreshToken === false) {
    const login = JSON.parse(fs.readFileSync('login.json','utf8'));
    result = login ? {account:{type:'chatgpt',email:login.email},userId:login.userId} : {account:null};
  } else if (method === 'account/rateLimits/read') {
    const login = JSON.parse(fs.readFileSync('login.json','utf8'));
    if (!login?.limits) process.exit(1);
    result = {rateLimits:login.limits,rateLimitResetCredits:login.resetCredits ?? null};
    if (login.switchTo) fs.writeFileSync('login.json',JSON.stringify(login.switchTo));
  } else if (method !== 'initialize') process.exit(1);
  console.log(JSON.stringify({id,result}));
});
`);
    const desktop = {email:'haven@example.com',userId:'user_haven',limits:{planType:'plus',
      primary:{usedPercent:17,windowDurationMins:300,resetsAt:now+3600},
      secondary:{usedPercent:38,windowDurationMins:10080,resetsAt:now+86400}}};
    await writeFile(localLoginFile,JSON.stringify(mode === 'fixture' ? {email:'ATLAS@example.com',userId:'user_fixture_0',
      limits:{planType:'pro',primary:{usedPercent:32,windowDurationMins:300,resetsAt:now+135*60},
        secondary:{usedPercent:53,windowDurationMins:10080,resetsAt:now+3*86400}},
      resetCredits:{availableCount:2,credits:[{status:'available',expiresAt:now+4*86400}]}}
      : process.env.TEAM_JOIN_FIXTURE === '1' ? null : desktop));
    if (mode === 'team-live-fixture') {
      const sessions = join(localHome,'sessions');
      await mkdir(sessions,{recursive:true});
      const scoped = event('session_meta',{id:'desktop_scoped',account_scoped:true,creator_user_id:'user_fixture_0'},0);
      const counted = (short,week,tokens,total) => event('event_msg',{type:'token_count',
        info:{last_token_usage:tokens,total_token_usage:total},rate_limits:{limit_id:'codex',
          primary:{window_minutes:300,resets_at:short},secondary:{window_minutes:10080,resets_at:week}}},0);
      const first = usage(701,0,111);
      await writeFile(join(sessions,'rollout-desktop.jsonl'),[scoped,record('resp_desktop',701,0,111,0),
        counted(now+3600,now+86400,first,first),record('resp_other',23,0,17,0),
        counted(now+3600,now+90000,usage(23,0,17),usage(724,0,128))]
        .map(item=>JSON.stringify(item)).join('\n')+'\n');
    }
  }
  if (accounts[0].link) await writeFile(join(data,'atlas-fixture-profile.txt'),accounts[0].link.profile);
  if (mode === 'team-fixture') {
    const serverUrl = process.env.TEAM_SERVER_URL;
    if (!serverUrl) throw new Error('TEAM_SERVER_URL is required for team-fixture');
    const teamId = '11111111-1111-4111-8111-111111111111';
    await writeFile(join(data,'team-config.json'), JSON.stringify({
      enabled:true, serverUrl, teamId, deviceLabel:'QA PC', shareAll:true, autoImport:true, excluded:[]}));
    const secretKey = Buffer.from(hkdfSync('sha256', key, Buffer.from('account-desk-team'),
      Buffer.from('account-desk-team-secrets-v1'), 32));
    const payload = Buffer.from(JSON.stringify({
      token:'acb_team_fixture', teamKey:Buffer.alloc(32,0x42).toString('base64'), keyVersion:1}));
    const secretNonce = randomBytes(12);
    const secretHeader = Buffer.concat([Buffer.from('ACCOUNT-DESK-TEAM-SECRETS\x01'), secretNonce]);
    const secretCipher = createCipheriv('aes-256-gcm', secretKey, secretNonce);
    secretCipher.setAAD(secretHeader);
    const secretFile = Buffer.concat([secretHeader, secretCipher.update(payload), secretCipher.final(), secretCipher.getAuthTag()]);
    await writeFile(join(data,'team-secrets.cache'), secretFile);
  }
  if (mode === 'team-live-fixture' && process.env.TEAM_JOIN_FIXTURE !== '1') {
    const serverUrl = process.env.TEAM_SERVER_URL;
    const teamId = process.env.TEAM_ID;
    const token = process.env.TEAM_TOKEN;
    const teamKey = process.env.TEAM_KEY;
    if (!serverUrl || !teamId || !token || !teamKey) {
      throw new Error('TEAM_SERVER_URL, TEAM_ID, TEAM_TOKEN and TEAM_KEY are required for team-live-fixture');
    }
    await writeFile(join(data,'team-config.json'), JSON.stringify({
      enabled:true, serverUrl, teamId, deviceLabel:'QA Live PC', shareAll:false, autoImport:true, excluded:[]}));
    await writeTeamSecrets(data, key, token, teamKey);
  }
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
      if ((index >= 36 && index < 46) || index >= 60) continue;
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



if (mode.endsWith('fixture')) {
  await fixture();
  if (endpoint === 'CodexSafety') await (await import('./account-auth-smoke.mjs')).prepare(data);
  process.exit(0);
}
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
async function avatarTexture(scope) {
  const canvas = scope.locator('.avatar canvas');
  await canvas.scrollIntoViewIfNeeded();
  return canvas.evaluate(el => new Promise((resolve, reject) => {
    const end = performance.now() + 5000;
    const inspect = () => {
      const pixels = el.getContext('2d').getImageData(0,0,el.width,el.height).data;
      const contour = pixels.filter((_, index) => index % 4 === 3);
      const crossings = [.12,.30,.48,.66,.84].map(fraction => {
        const row = Math.floor(el.height * fraction);
        let count = 0, wasOnLine = false;
        for (let step = 0; step < el.width; step++) {
          const onLine = contour[row * el.width + step] > 200;
          if (onLine && !wasOnLine) count++;
          wasOnLine = onLine;
        }
        return count;
      });
      if (contour.some(alpha => alpha > 0)) resolve({shape: contour.toString(), image: el.toDataURL(), crossings});
      else if (performance.now() >= end) reject(new Error('Avatar contour did not render.'));
      else requestAnimationFrame(inspect);
    };
    inspect();
  }));
}

function checkTopmost(expected, windowTitle = '账号簿') {
assert.match(appPid,/^\d+$/);
assert(['账号簿','置顶登录凭据'].includes(windowTitle));
const pinCheck = `
$ProgressPreference = 'SilentlyContinue'
Add-Type @'
using System;
using System.Runtime.InteropServices;
public class FloatingWindowCheck {
    public delegate bool WindowVisitor(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] public static extern bool EnumWindows(WindowVisitor visitor, IntPtr data);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr window, int index);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr window, System.Text.StringBuilder text, int limit);
    public static bool HasTopmost(uint appProcess) {
        // Input indicator overlays can be topmost and share the app's PID.
        bool? topmost = null;
        EnumWindows((window, _) => {
            uint process;
            GetWindowThreadProcessId(window, out process);
            if (process != appProcess || !IsWindowVisible(window)) return true;
            var title = new System.Text.StringBuilder(64);
            GetWindowTextW(window, title, title.Capacity);
            if (title.ToString() != ${JSON.stringify(windowTitle)}) return true;
            topmost = (GetWindowLong(window, -20) & 8) != 0;
            return false;
        }, IntPtr.Zero);
        if (!topmost.HasValue) throw new InvalidOperationException("Window not found: ${windowTitle}");
        return topmost.Value;
    }
}
'@
if ([FloatingWindowCheck]::HasTopmost(${appPid}) -ne $${expected}) { exit 1 }
`;
execFileSync('powershell.exe',['-NoProfile','-OutputFormat','Text','-NonInteractive','-EncodedCommand',Buffer.from(pinCheck,'utf16le').toString('base64')],{windowsHide:true});
}

if (expectedBuild && ['team','update','safety','fingerprint','cluster','compact','editor','ranking','health','rebind','empty'].includes(mode)) {
  await page.waitForFunction(() => !!window.__TAURI_INTERNALS__?.invoke);
  const running = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke('running_build'));
  assert.equal(running, expectedBuild, 'WebView must belong to the tested executable');
  console.log('PASS: running executable SHA-256',running);
}
if (mode === 'ranking') await page.clock.install();
// Only the explicit live check should contact GitHub.
if (mode !== 'update-live') {
  const {version} = JSON.parse(await readFile(new URL('../package.json',import.meta.url),'utf8'));
  const mockUpdates = currentVersion => {
    const fetch = window.fetch.bind(window);
    const result = (value, status = 'ok') => new Response(JSON.stringify(value), {
      headers:{'Content-Type':'application/json','Tauri-Response':status}
    });
    window.fetch = async (url, options) => {
      if (url === 'http://ipc.localhost/check_update') {
        const {includeBeta} = JSON.parse(options.body);
        window.lastCheckBeta = includeBeta;
        if (window.fixtureCheckFails) return result('无法访问私有发布。请运行 gh auth status 检查当前账号。','error');
        const version = includeBeta && window.offerBeta ? '9.10.0-beta.3' : window.offerFixtureUpdate ? '9.9.9' : null;
        const available = version ? {version,notes:'模拟版本说明',canInstall:true} : null;
        return result({currentVersion,available});
      }
      if (url === 'http://ipc.localhost/open_update_page') {
        window.releasePageArgs = JSON.parse(options.body);
        return result(null);
      }
      if (url === 'http://ipc.localhost/install_update') {
        window.installArgs = JSON.parse(options.body);
        await new Promise(resolve => setTimeout(resolve,650));
        return result('模拟下载中断','error');
      }
      return fetch(url,options);
    };
  };
  await page.addInitScript(mockUpdates,version);
  await page.evaluate(mockUpdates,version);
}
if (mode === 'compact') {
  // Simulate the native monitor and its change event. Keep the real vault and window.
  await page.addInitScript(() => {
    const fetch=window.fetch.bind(window);
    const reply=value=>new Response(JSON.stringify(value),{headers:{'Content-Type':'application/json','Tauri-Response':'ok'}});
    let changed;
    window.fetch=async(url,options)=>{
      const cmd=decodeURIComponent(String(url).split('/').pop());
      if(cmd==='plugin:event|listen'){
        const {event,handler}=JSON.parse(options.body);
        if(event==='personal-changed')changed=handler;
      }
      if(cmd==='monitor_desktop'){
        const {expectedAccount}=JSON.parse(options.body);
        if(expectedAccount && expectedAccount!==window.atlasId)return reply(null);
        if(expectedAccount && window.nextWeek!==undefined){
          window.sampledWeek=window.nextWeek;
          window.__TAURI_INTERNALS__.runCallback(changed,{event:'personal-changed',payload:null});
        }
        return reply({verifiedAccount:window.atlasId,email:'atlas@example.com',userId:'user_fixture_0'});
      }
      if(cmd==='snapshot' && window.sampledWeek!==undefined){
        const book=await (await fetch(url,options)).json();
        book.accounts.find(a=>a.id===window.atlasId).observed.quota.windows[1].usedPercent=window.sampledWeek;
        return reply(book);
      }
      return fetch(url,options);
    };
  });
  await page.reload();
}
await heading('解锁账号库').waitFor();
if (mode === 'fingerprint') {
  // An older client writes only the legacy key. Migrate its saved preference
  // on first use, then keep the owner-aware preference across downgrades.
  for (const [legacy, saved, expected] of [
    ['number', null, 'number'],
    ['plan', null, 'plan'],
    ['plan', 'owner', 'owner'],
  ]) {
    await page.evaluate(({legacy, saved}) => {
      localStorage.setItem('accountdesk.accountGrouping', legacy);
      if (saved) localStorage.setItem('accountdesk.ownerAwareGrouping.v1', saved);
      else localStorage.removeItem('accountdesk.ownerAwareGrouping.v1');
    }, {legacy, saved});
    await page.reload();
    await heading('解锁账号库').waitFor();
    await page.waitForFunction(value =>
      localStorage.getItem('accountdesk.accountGrouping') === value &&
      localStorage.getItem('accountdesk.ownerAwareGrouping.v1') === value, expected);
  }
}
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await heading('ChatGPT 账号簿').waitFor();
if (mode === 'performance' || mode === 'performance-large') {
  try { await (await import('./performance-smoke.mjs')).verify(page, output, mode === 'performance' ? 150 : 450); }
  finally { await browser.close(); }
  process.exit(0);
}
if (mode === 'cluster') {
  try { await (await import('./cluster-smoke.mjs')).verify(page, screenshot, master); }
  finally { await browser.close(); }
  process.exit(0);
}
if (mode === 'health') {
  try { await (await import('./health-smoke.mjs')).verify(page, screenshot, data); }
  finally { await browser.close(); }
  process.exit(0);
}
if (mode === 'safety') {
  try { await (await import('./account-auth-smoke.mjs')).verify(page, data); }
  finally { await browser.close(); }
  process.exit(0);
}
if(mode==='editor'){
  await button('账号枢纽').click();
  await page.locator('.detailed-filters summary').click();
  await button('恢复默认').click();
  await page.keyboard.press('Escape');
  const openDetail = () => button('查看 GPT-001 详情').click();
  const outside = () => page.mouse.click(12, 120);
  await openDetail();
  await dialog.locator('.modal-heading h2').hover();
  await page.mouse.down();
  await page.mouse.move(12, 120, {steps: 8});
  await page.mouse.up();
  assert(await dialog.isVisible());
  await page.mouse.click(12, 120, {delay: 600});
  assert(await dialog.isVisible());
  await outside();
  await dialog.waitFor({state:'hidden'});
  await button('设置').click();
  const dismiss = page.getByLabel('点击空白区域关闭弹窗');
  await dismiss.uncheck();
  await button('账号枢纽').click();
  await openDetail();
  await outside();
  assert(await dialog.isVisible());
  await page.keyboard.press('Escape');
  await dialog.waitFor({state:'hidden'});
  await button('设置').click();
  assert(!await dismiss.isChecked());
  await dismiss.check();
  await button('账号枢纽').click();
  await openDetail();
  // Exercise the real IPC and encrypted fixture without probing an external exit.
  const identity = dialog.getByRole('region',{name:'设备身份'});
  const action = name => identity.getByRole('button',{name,exact:true});
  await action('设置出口').click();
  const address = identity.getByLabel('该账号固定代理地址');
  assert.equal(await address.getAttribute('type'),'password');
  await address.fill('http://demo:fixture-only@127.0.0.1:18001');
  await action('保存出口').click();
  await identity.getByText('未测试',{exact:true}).waitFor();
  assert.match(await identity.innerText(),/127\.0\.0\.1:18001/);
  assert(!JSON.stringify(await page.evaluate(()=>window.__TAURI_INTERNALS__.invoke('snapshot'))).includes('fixture-only@127.'));
  await action('检查全部实例').click();
  await identity.getByRole('status').filter({hasText:'已检查'}).waitFor();
  await action('关闭检查结果').click();
  if (process.env.CODEX_HOME === localHome) {
    const toggle = identity.getByRole('switch',{name:'主窗口启用新身份'});
    await toggle.click();
    await identity.getByText('专属标识',{exact:true}).waitFor();
    await identity.screenshot({path:join(output,'identity-panel.png'),animations:'disabled'});
  }
  await action('清除').click();
  await action('确认清除').click();
  if (process.env.CODEX_HOME === localHome) {
    await identity.getByText('待设置',{exact:true}).waitFor();
    const book = await page.evaluate(()=>window.__TAURI_INTERNALS__.invoke('snapshot'));
    const row = book.accounts.find(a=>a.number==='GPT-001');
    assert.equal(row.requiresFixedEgress,true);
    assert.equal(row.hasFixedEgress,false);
    await identity.getByRole('switch',{name:'主窗口启用新身份'}).click();
    await identity.getByText('默认标识',{exact:true}).waitFor();
  }
  await identity.getByText('跟随全局',{exact:true}).waitFor();
  console.log('PASS: account proxy save, redaction, identity audit and clear');
  await button('编辑账号').click();
  const editor=page.getByRole('dialog',{name:'编辑账号'});
  const snapshot=()=>page.evaluate(()=>window.__TAURI_INTERNALS__.invoke('snapshot'));
  const tag=name=>editor.getByRole('button',{name,exact:true});
  await tag('模型满载').click();
  await tag('观察期').click();
  await tag('高风险').click();
  await tag('新建预设').click();
  const draft=editor.getByLabel('新标签名称');
  for(const [text,valid] of [['一二三四五六七',false],['一二三四五六',true],['一二三四五😀',false],['A'.repeat(18),true],['A'.repeat(19),false]]){
    await draft.fill(text);
    assert.equal(await tag('添加并选中').isEnabled(),valid);
  }
  await draft.fill('待处理样例');
  await tag('添加并选中').click();
  await tag('调整顺序 模型满载').press('ArrowLeft');
  const first=editor.locator('.order-strip button').first();
  assert.equal(await first.innerText(),'模型满载');
  await screenshot('editor-wide.png');
  for(const width of [840,1060]){
    await page.setViewportSize({width,height:560});
    await page.waitForTimeout(230);
    await page.screenshot({path:join(output,'editor-'+width+'.png'),animations:'disabled'});
    assert(await editor.locator('.edit-sheets,.account-journal,.modal-frame').evaluateAll(nodes=>nodes.every(n=>n.scrollWidth<=n.clientWidth+1)));
  }
  await tag('调整顺序 高风险').dragTo(first);
  assert.equal(await first.innerText(),'高风险');
  await editor.getByLabel('备注',{exact:true}).fill('私密备注样例');
  await tag('保存账号').click();
  await editor.waitFor({state:'hidden'});
  await dialog.locator('.note-text').filter({hasText:'私密备注样例'}).waitFor();
  await button('关闭').click();
  const row=page.locator('tr[data-row]').filter({hasText:'atlas@example.com'});
  const badges=row.locator('.account-labels');
  await page.locator('.toast').waitFor({state:'hidden'});
  assert(await badges.locator(':scope > :is(.account-number,.label-chip)').count()<=3);
  assert(!/这是旧的超长标签|指纹|本机登录/.test(await badges.innerText()));
  const indicator=row.locator('.fingerprint-indicator');
  assert.equal(await indicator.innerText(),'Luna 4');
  assert.equal(await indicator.locator('svg').count(),1);
  assert(!(await row.innerText()).includes('私密备注样例'));
  await badges.getByText('高风险').waitFor();
  await row.locator('.receipt-open').focus();
  await page.keyboard.press('Tab');
  const more=badges.locator('button.label-more');
  assert(await more.evaluate(el=>el===document.activeElement));
  await page.getByRole('tooltip').getByText('待处理样例',{exact:true}).waitFor();
  await page.keyboard.press('Escape');
  await more.hover();
  await page.getByRole('tooltip').getByText('待处理样例',{exact:true}).waitFor();
  await page.screenshot({path:join(output,'label-overflow.png'),animations:'disabled'});
  await page.keyboard.press('Escape');
  await page.getByRole('tooltip').waitFor({state:'hidden'});
  const saved=await snapshot();
  assert(saved.tagPresets.includes('待处理样例'));
  const savedTags=saved.accounts.find(a=>a.number==='GPT-001').tags;
  assert.deepEqual(savedTags.slice(0,2),['高风险','模型满载']);
  assert(savedTags.includes('这是旧的超长标签'));
  await page.setViewportSize({width:840,height:600});
  await row.scrollIntoViewIfNeeded();
  await page.waitForTimeout(220);
  assert(await badges.evaluate(el=>el.scrollWidth<=el.clientWidth+1));
  await page.screenshot({path:join(output,'labels-840.png'),animations:'disabled'});
  await button('表格视图').click();
  await page.evaluate(()=>window.scrollTo(0,0));
  await page.waitForTimeout(200);
  await page.screenshot({path:join(output,'table-toolbar-840.png'),animations:'disabled'});
  await row.scrollIntoViewIfNeeded();
  await page.waitForTimeout(200);
  await page.screenshot({path:join(output,'table-labels-840.png'),animations:'disabled'});
  assert(await page.locator('.table-scroller').evaluate(el=>el.scrollWidth<=el.clientWidth+1),'detail action fits narrow table');
  assert(await badges.evaluate(el=>el.scrollWidth<=el.clientWidth+1));
  await button('卡片视图').click();
  await button('锁定账号库').click();
  await page.getByLabel('主密码',{exact:true}).fill(master);
  await button('解锁').click();
  await button('账号枢纽').click();
  await button('查看 GPT-001 详情').click();
  await button('编辑账号').click();
  await editor.getByText('修改备注',{exact:true}).waitFor();
  assert.equal(await tag('待处理样例').getAttribute('aria-pressed'),'true');
  await page.screenshot({path:join(output,'editor-history.png'),animations:'disabled'});
  await tag('移除标签 观察期').click();
  assert.equal(await tag('观察期').getAttribute('aria-pressed'),'false');
  await tag('调整顺序 模型满载').press('Delete');
  assert.equal(await tag('模型满载').getAttribute('aria-pressed'),'false');
  await tag('移入备注').click();
  await tag('保存账号').click();
  await editor.waitFor({state:'hidden'});
  const moved=(await snapshot()).accounts.find(a=>a.number==='GPT-001');
  assert(!moved.tags.includes('这是旧的超长标签'));
  assert(!moved.tags.includes('模型满载')&&!moved.tags.includes('观察期'));
  assert(moved.notes.includes('私密备注样例')&&moved.notes.includes('这是旧的超长标签'));
  await button('关闭').click();
  await button('查看 GPT-002 详情').click();
  await button('编辑账号').click();
  assert.equal(await tag('待处理样例').getAttribute('aria-pressed'),'false');
  await tag('待处理样例').click();
  await tag('移除标签 待处理样例').click();
  await tag('删除预设 待处理样例').click();
  assert.equal(await tag('待处理样例').count(),0);
  await tag('撤销').click();
  await tag('删除预设 待处理样例').click();
  await tag('保存账号').click();
  await editor.waitFor({state:'hidden'});
  await button('关闭').click();
  await button('锁定账号库').click();
  await page.getByLabel('主密码',{exact:true}).fill(master);
  await button('解锁').click();
  await button('账号枢纽').click();
  const afterDelete=await snapshot();
  assert(!afterDelete.tagPresets.includes('待处理样例'));
  assert(afterDelete.accounts.find(a=>a.number==='GPT-001').tags.includes('待处理样例'));
  assert(!afterDelete.accounts.find(a=>a.number==='GPT-002').tags.includes('待处理样例'));
  await button('查看 GPT-005 详情').click();
  await button('编辑账号').click();
  assert.equal(await tag('待处理样例').count(),0);
  await editor.getByLabel('登录邮箱',{exact:true}).fill('new-address@example.test');
  await editor.getByLabel('密码',{exact:true}).fill('fixture-password-for-event');
  await tag('保存账号').click();
  await editor.waitFor({state:'hidden'});
  await button('编辑账号').click();
  await editor.getByText('修改密码',{exact:true}).waitFor();
  await editor.getByText('更新登录邮箱',{exact:true}).waitFor();
  const changed=(await snapshot()).accounts.find(a=>a.number==='GPT-005');
  const events=await page.evaluate(args=>window.__TAURI_INTERNALS__.invoke('account_history',args),
    {id:changed.id,vaultGeneration:(await snapshot()).vaultGeneration});
  assert(!/fixture-password-for-event|new-address/.test(JSON.stringify(events)));
  console.log('PASS: tag removal, preset reuse/deletion/undo, drag/keyboard priority, overflow, notes, history, window sizing and encrypted reload');
  await browser.close();
  process.exit(0);
}
if (mode === 'archive') {
  const snapshot = () => page.evaluate(() => window.__TAURI_INTERNALS__.invoke('snapshot'));
  const original = (await snapshot()).accounts.find(account => account.number === 'GPT-001');
  const originalRow = page.locator('tr').filter({hasText:original.email});
  await button('账号枢纽').click();
  await button('查看 GPT-001 详情').click();
  await page.getByRole('dialog').getByRole('button',{name:'归档账号',exact:true}).click();
  const prompt=page.getByRole('dialog',{name:'归档账号',exact:true});
  assert(await button('确认归档').isDisabled());
  await button('账号被封禁').click();
  await button('取消').click();
  assert(!(await snapshot()).accounts.find(a=>a.id===original.id).archivedAt);
  await page.getByRole('dialog').getByRole('button',{name:'归档账号',exact:true}).click();
  await button('邮箱二验').click();
  await button('手机号二验').click();
  await prompt.getByLabel('其他归档原因').fill('等待补充资料');
  await page.screenshot({path:join(output,'archive-prompt.png'),animations:'disabled'});
  await button('确认归档').click();
  await page.getByText('已移到归档账号。',{exact:true}).waitFor();
  assert.equal(await originalRow.count(),0);
  const archived = (await snapshot()).accounts.find(account => account.id === original.id);
  assert(archived.archivedAt);
  assert.equal(archived.archiveReason,'邮箱二验、手机号二验、等待补充资料');
  for (const key of ['number','email','availability','linkProfile','hasPassword','hasTotp','tags']) {
    assert.deepEqual(archived[key],original[key],key+' survives archiving');
  }
  await button('锁定账号库').click();
  await page.getByLabel('主密码',{exact:true}).fill(master);
  await button('解锁').click();
  await button('归档账号').click();
  await button('查看归档 GPT-001 详情').waitFor();
  const search = page.getByLabel('搜索归档账号');
  const reasonFilter=page.getByLabel('筛选归档原因');
  await reasonFilter.selectOption('账号被封禁');
  await heading('没有匹配的归档账号').waitFor();
  for(const choice of ['其他原因','手机号二验','邮箱二验']){
    await reasonFilter.selectOption(choice);
    await button('查看归档 GPT-001 详情').waitFor();
  }
  await search.fill('等待补充资料');
  await page.getByText(archived.archiveReason,{exact:true}).waitFor();
  await page.setViewportSize({width:840,height:600});
  await page.screenshot({path:join(output,'archive-column.png'),animations:'disabled'});
  await search.fill('no-match-fixture');
  await heading('没有匹配的归档账号').waitFor();
  await search.fill('GPT-001');
  await button('查看归档 GPT-001 详情').click();
  await button('恢复到账号列表').click();
  await search.fill('');
  await heading('暂无归档账号').waitFor();
  assert.equal((await snapshot()).accounts.find(account => account.id === original.id).archivedAt,null);
  assert.equal((await snapshot()).accounts.find(a=>a.id===original.id).archiveReason,null);
  await button('账号枢纽').click();
  await originalRow.waitFor();
  console.log('PASS: archive is separate, survives unlock, supports search and restores the original account');
  await browser.close();
  process.exit(0);
}
if (mode === 'fingerprint') {
  const snapshot=()=>page.evaluate(()=>window.__TAURI_INTERNALS__.invoke('snapshot'));
  const jsonDir = restore => page.evaluate(restore => window.__TAURI_INTERNALS__.invoke(
    'codex_json_dir', {choose:false,restore}), restore);
  const dedicated = join(data,'JSON');
  assert.equal(await jsonDir(false),dedicated);
  assert.deepEqual(await readdir(dedicated),[]);
  const custom = join(data,'custom json');
  await mkdir(custom,{recursive:true});
  await writeFile(join(custom,'example.json'),'{}');
  await writeFile(join(data,'codex-json-dir.txt'),custom);
  assert.equal(await jsonDir(false),custom);
  assert.equal(await jsonDir(true),dedicated);
  assert.equal(await jsonDir(false),dedicated);
  assert.deepEqual(await readdir(custom),['example.json']);
  assert.deepEqual(await readdir(dedicated),[]);
  console.log('PASS: dedicated JSON directory, custom path and restore leave existing files in place');
  await page.evaluate(() => {
    const fetch = window.fetch.bind(window);
    window.fingerprintRequests = [];
    window.subscriptionRequests = [];
    window.switchRequests=[];
    window.importModes=[];
    window.fetch = async (url, options) => {
      const reply=value=>new Response(JSON.stringify(value),{headers:{'Content-Type':'application/json','Tauri-Response':'ok'}});
      if(String(url).endsWith('/desktop_authorization'))return reply({supported:true,saved:true,valid:true,current:false,instance:false,outgoing:window.qaOutgoing??{email:'ol***@example.com',number:'GPT-009',staleEmail:true}});
      if(String(url).endsWith('/refresh_subscription')){
        window.subscriptionRequests.push(JSON.parse(options.body));
        await new Promise(resolve=>{window.releaseSubscription=resolve;});
        window.refreshedSubscription=true;
        return reply(true);
      }
      if(window.refreshedSubscription && String(url).endsWith('/snapshot')){
        const data=await (await fetch(url, options)).json();
        const row=data.accounts.find(a=>a.number==='GPT-005');
        row.subscriptionUntil=Math.floor(Date.now()/1000)-90;
        const shared=data.accounts.find(a=>a.number==='GPT-004');
        const at=Math.floor(Date.now()/1000);
        Object.assign(shared,{subscriptionUntil:at+9*86400+600,subscriptionSource:'entitlement',
          subscriptionDevice:'工作电脑',subscriptionCheckedAt:at});
        return reply(data);
      }
      if(String(url).endsWith('/quick_desktop')){
        const request=JSON.parse(options.body).request;
        if(request.action==='importAuth'){
          window.importModes.push(request.autoFindJson);
          return reply(null);
        }
        window.switchRequests.push(request.action);
        return reply('模拟切换已完成');
      }
      if (!String(url).endsWith('/run_fingerprint_test')) return fetch(url, options);
      const number = window.fingerprintRequests.push(JSON.parse(options.body));
      const delayed = window.holdFingerprint;
      if (delayed) await new Promise(resolve => {window.releaseFingerprint = resolve;});
      const record = {
        status: number === 1 ? 'overloaded' : 'ok', model:'fixture', effort:'low',
        prediction:'fixture', predictionName:delayed ? '迟到的模拟结果' : '模拟指纹',
        probability:0.9, usedOutputs:3, results:[], detectedAt:Math.floor(Date.now()/1000),
      };
      return new Response(JSON.stringify({fingerprint:record,fingerprintHistory:[record]}), {
        headers:{'Content-Type':'application/json','Tauri-Response':'ok'},
      });
    };
  });
  await button('账号枢纽').click();
  await page.locator('.detailed-filters summary').click();
  await button('恢复默认').click();
  await page.keyboard.press('Escape');
  // A verified desktop reading supersedes the older legacy profile.
  await page.locator('tr[data-row]').filter({hasText:'atlas@example.com'}).locator('.pill.plan-pro200').waitFor();
  const saved=(await snapshot()).accounts.find(row=>row.number==='GPT-005');
  assert.equal(await page.getByLabel('分组方式',{exact:true}).inputValue(),'owner');
  assert(!saved.linkProfile && saved.desktopSaved);
  const calendar=button('刷新订阅 GPT-005');
  const tones=['warning','warning','critical','expired','healthy'];
  for(const [i,tone] of tones.entries()){
    const chip=button('刷新订阅 GPT-00'+(i+1));
    assert.equal(await chip.getAttribute('data-tone'),tone);
    assert.equal(await chip.getAttribute('aria-disabled'),String(i===2||i===3));
  }
  // Cards use content-visibility:auto. Their attributes can be available a
  // frame before the subscription label participates in layout.
  const assertDayLabel = async (chip, label) => {
    await chip.scrollIntoViewIfNeeded();
    await chip.getByText(label,{exact:true}).waitFor();
    assert.equal(await chip.innerText(),label);
  };
  await assertDayLabel(calendar,'8 天');
  for (const [index, label] of ['7 天','2 天','1 天','-2 天'].entries()) {
    const chip=button('刷新订阅 GPT-00'+(index+1));
    await assertDayLabel(chip,label);
    assert.match(await chip.getAttribute('aria-description'),/预计到期/);
  }
  await calendar.scrollIntoViewIfNeeded();
  await page.screenshot({path:join(output,'subscription-shortcuts.png'),animations:'disabled'});
  await calendar.click();
  await page.waitForFunction(()=>!!window.releaseSubscription);
  assert.equal(await calendar.getAttribute('aria-busy'),'true');
  assert.equal(await button('刷新订阅 GPT-001').getAttribute('aria-busy'),'false');
  assert.equal(await page.locator('dialog[open]').count(),0);
  assert.deepEqual(await page.evaluate(()=>window.subscriptionRequests.map(r=>r.id)),[saved.id]);
  await page.evaluate(()=>window.releaseSubscription());
  await page.locator('.quick-subscription[data-tone=expired][aria-label="刷新订阅 GPT-005"]').waitFor();
  await assertDayLabel(calendar,'-1 天');
  assert.match(await calendar.getAttribute('aria-description'),/已逾期 1 天/);
  assert.deepEqual(await page.evaluate(()=>window.fingerprintRequests),[]);
  const peerCalendar=button('刷新订阅 GPT-004');
  await assertDayLabel(peerCalendar,'10 天');
  assert.equal(await peerCalendar.getAttribute('aria-disabled'),'true');
  assert.match(await peerCalendar.getAttribute('aria-description'),/订阅到期.*团队同步自 工作电脑.*上次刷新/);
  await peerCalendar.hover();
  const subscriptionHint=page.getByRole('tooltip');
  await subscriptionHint.filter({hasText:'工作电脑'}).waitFor({timeout:3000});
  assert.match(await subscriptionHint.textContent(),/订阅到期.*同步设备工作电脑.*上次刷新/);
  await page.screenshot({path:join(output,'hint-subscription-peer.png'),clip:await subscriptionHint.boundingBox()});
  await page.keyboard.press('Escape');
  await subscriptionHint.waitFor({state:'hidden',timeout:1000});
  console.log('PASS: subscription day boundaries, paired-device expiry and isolated desktop-only calendar refresh');
  await button('查看 GPT-005 详情').click();
  const detail=page.getByRole('dialog',{name:'账号详情'});
  assert(await detail.getByRole('button',{name:'发送指纹测试'}).isEnabled());
  await detail.getByText(/订阅有效至 .*订阅明细/).waitFor();
  assert.equal(await detail.getByText(/重启默认客户端/).count(),0);
  const switchDialog=page.getByRole('dialog',{name:'确认切换 Codex 账号'});
  await button('一键切换').click();
  await switchDialog.getByText(/重启默认客户端/).waitFor();
  assert.deepEqual(await page.evaluate(()=>window.switchRequests),[]);
  await switchDialog.getByText(/已按原账号的身份 ID 和工作区匹配/).waitFor();
  await switchDialog.getByText('ol***@example.com').waitFor();
  await page.locator('.toast:visible').first().waitFor({state:'hidden'});
  const manual = switchDialog.getByRole('button',{name:'手动选择文件',exact:true});
  await manual.waitFor();
  await switchDialog.getByText(/按 GPT-005 查找/).waitFor();
  await switchDialog.screenshot({path:join(output,'confirm-switch.png'),animations:'disabled'});
  assert.deepEqual(await page.evaluate(()=>window.importModes),[]);
  const autoImport = switchDialog.getByRole('button',{name:'用 auth.json 更新授权',exact:true});
  for(const [i,button] of [autoImport,manual,autoImport].entries()){
    await button.click();
    await page.waitForFunction(n=>window.importModes.length===n,i+1);
    await manual.waitFor();
  }
  assert.deepEqual(await page.evaluate(()=>window.importModes),[true,false,true]);
  console.log('PASS: automatic numbered import by default, manual selection only on request');
  await switchDialog.getByRole('button',{name:'取消',exact:true}).click();
  assert.deepEqual(await page.evaluate(()=>window.switchRequests),[]);
  await page.evaluate(()=>{window.qaOutgoing={email:'zz***@example.com',issue:'默认 Codex 的登录与当前账号簿无法匹配。'}});
  await button('一键切换').click();
  await switchDialog.getByText(/当前账号簿无法匹配/).waitFor();
  assert(await manual.isVisible());
  assert(await switchDialog.getByRole('button',{name:'确认切换',exact:true}).isDisabled());
  assert(await switchDialog.getByRole('button',{name:'授权并打开独立实例'}).isEnabled());
  await page.evaluate(()=>{delete window.qaOutgoing});
  await switchDialog.getByRole('button',{name:'重新检测'}).click();
  await switchDialog.getByRole('button',{name:'确认切换',exact:true}).click();
  await detail.waitFor();
  assert.deepEqual(await page.evaluate(()=>window.switchRequests),['switch']);
  await page.keyboard.press('Escape');
  console.log('PASS: desktop-only fingerprint enabled, subscription source shown and restart requires confirmation');
  for (const number of ['GPT-001','GPT-002']) {
    await page.getByRole('checkbox',{name:'选择 '+number,exact:true}).check();
  }
  assert.equal(await page.getByLabel('批量指纹并发数').count(),0);
  const confirmBatch=page.getByRole('dialog',{name:'确认指纹测试'});
  await button('测试已选（2）').click();
  const candidates=confirmBatch.locator('li input');
  const checked=confirmBatch.locator('li input:checked');
  const selectAll=confirmBatch.getByRole('checkbox',{name:'全选',exact:true});
  assert.equal(await checked.count(),2);
  await candidates.first().uncheck();
  assert.equal(await checked.count(),1);
  assert(await selectAll.evaluate(el=>el.indeterminate));
  await button('清空').click();
  assert(await button('确认测试').isDisabled());
  await selectAll.check();
  assert.equal(await checked.count(),await candidates.count());
  await candidates.first().uncheck();
  assert.equal(await page.evaluate(()=>window.fingerprintRequests.length),0);
  await page.screenshot({path:join(output,'batch-confirm.png'),animations:'disabled'});
  await button('取消').click();
  assert.equal(await page.evaluate(()=>window.fingerprintRequests.length),0);
  await button('测试已选（2）').click();
  await button('确认测试').click();
  await page.getByText(/成功 1 个，失败 1 个/).waitFor();
  const requests=()=>page.evaluate(()=>window.fingerprintRequests);
  assert.equal((await requests()).length,2);
  await button('取消选择').click();
  await button('一键测试').click();
  await confirmBatch.waitFor();
  const freeChoice=confirmBatch.locator('li').filter({hasText:'haven@example.com'}).getByRole('checkbox');
  await freeChoice.waitFor();
  assert(!await freeChoice.isChecked());
  await page.screenshot({path:join(output,'skip-free.png'),animations:'disabled'});
  await freeChoice.check();
  assert(await freeChoice.isChecked());
  await page.keyboard.press('Escape');
  assert.equal((await requests()).length,2);
  await button('一键测试').click();
  await button('清空').click();
  const only=confirmBatch.locator('li').filter({hasText:'GPT-001'});
  await only.locator('input').check();
  await button('确认测试').click();
  await page.waitForFunction(()=>window.fingerprintRequests.length===3);
  assert.equal((await requests()).at(-1).id,(await snapshot()).accounts.find(row=>row.number==='GPT-001').id);
  await page.getByText(/成功 1 个，失败 0 个/).waitFor();
  await button('设置').click();
  const quickModel=page.getByLabel('快捷指纹测试模型',{exact:true});
  await quickModel.selectOption('gpt-6.2-sol');
  await page.getByLabel('快捷指纹测试强度',{exact:true}).selectOption('high');
  await page.screenshot({path:join(output,'quick-settings.png'),animations:'disabled'});
  await button('账号枢纽').click();
  const quick=button('快捷指纹测试 GPT-001');
  const single=await page.evaluate(async()=>(await window.__TAURI_INTERNALS__.invoke('snapshot')).accounts.find(a=>a.number==='GPT-001'));
  await quick.hover();
  const fpHint=page.getByRole('tooltip').filter({hasText:'上次结果'});
  await fpHint.waitFor({timeout:3000});
  assert.match(await fpHint.textContent(),/检测时间.*gpt-6.2-sol.*推理强度高.*消耗额度/s);
  await page.screenshot({path:join(output,'hint-fingerprint-tested.png'),clip:await fpHint.boundingBox()});
  await page.mouse.down();
  await fpHint.waitFor({state:'hidden',timeout:1000});
  await page.waitForTimeout(240);
  assert.equal(await quick.getAttribute('data-holding'),'true');
  await page.mouse.up();
  await page.waitForTimeout(1450);
  assert.equal((await requests()).length,3);
  await quick.hover();
  await page.mouse.down();
  await page.waitForTimeout(650);
  assert(await quick.locator('.quick-fp-fill').evaluate(el=>el.clientHeight>=el.parentElement.clientHeight-1 && getComputedStyle(el).clipPath.includes('inset')));
  await page.screenshot({path:join(output,'quick-hold.png')});
  await page.waitForFunction(()=>window.fingerprintRequests.length===4);
  await page.mouse.up();
  const last=(await requests()).at(-1);
  assert.equal(last.id,single.id);
  assert.equal(last.effort,'high');
  assert.equal(last.model,'gpt-6.2-sol');
  const progress=()=>page.locator('.fp-toast:visible').filter({hasText:'atlas@example.com'}).locator('.fp-toast-progress')
    .evaluate(el=>new DOMMatrix(getComputedStyle(el).transform).a);
  await page.waitForTimeout(1450);
  const before=await progress();
  assert(before<.94&&before>.2);
  await button('查看 GPT-001 详情').click();
  await page.waitForTimeout(200);
  const inside=await progress();
  assert(inside<before,'countdown continued on detail');
  await page.keyboard.press('Escape');
  await page.waitForTimeout(200);
  assert(await progress()<inside,'countdown continued after closing detail');
  console.log('PASS: Free opt-in and continuous fingerprint notification across detail open/close');
  await page.evaluate(() => {window.holdFingerprint = true;});
  await button('查看 GPT-001 详情').click();
  await button('发送指纹测试').click();
  await page.waitForFunction(() => Boolean(window.releaseFingerprint));
  await page.keyboard.press('Escape');
  await button('锁定账号库').click();
  await heading('解锁账号库').waitFor();
  await page.evaluate(() => window.releaseFingerprint());
  await page.waitForFunction(() => !document.body.textContent.includes('迟到的模拟结果'));
  await page.getByLabel('主密码',{exact:true}).fill(master);
  await button('解锁').click();
  await heading('ChatGPT 账号簿').waitFor();
  assert.equal(await page.getByText('迟到的模拟结果',{exact:true}).count(),0);
  assert.equal(await page.evaluate(() => window.fingerprintRequests.length),5);
  console.log('PASS: fingerprint batch reports a saved failure and lock discards the delayed result');
  await browser.close();
  process.exit(0);
}
if (mode === 'rebind') {
  const library = join(data,'模拟邮箱.txt');
  await writeFile(library,'first@hotmail.com----ignore----ignore----ignore\nsecond@icloud.com\nFIRST@hotmail.com');
  await writeFile(join(data,'mail-library-path.txt'),library);
  await button('账号枢纽').click();
  await page.locator('.detailed-filters summary').click();
  await page.getByRole('region',{name:'详细筛选',exact:true}).getByRole('button',{name:'恢复默认',exact:true}).click();
  await page.keyboard.press('Escape');
  const selectVisible = page.getByRole('checkbox',{name:'选择当前列表所有账号'});
  await selectVisible.check();
  const bulkBar = page.locator('.bulk-bar');
  await bulkBar.getByRole('button',{name:'冻结账号',exact:true}).waitFor();
  assert.equal(await button('批量换绑导出').count(),0);
  assert.equal(await page.getByRole('navigation').getByRole('button',{name:/^待复核/}).count(),0);
  await screenshot('account-hub-actions.png');
  await selectVisible.uncheck();
  await bulkBar.waitFor({state:'detached'});
  await button('收件箱').click();
  const list = page.getByLabel('邮箱地址列表');
  await list.waitFor();
  assert.equal(await list.locator('option').count(),2);
  await page.getByLabel('搜索邮箱地址').fill('second');
  await button('iCloud 收件箱').waitFor();
  await page.getByLabel('搜索邮箱地址').fill('');
  await page.getByLabel('邮箱分组').selectOption('Hotmail');
  await button('Hotmail / Outlook 收件箱').waitFor();
  await screenshot('inbox.png');
  await button('关闭').click();
  await writeFile(library,'ATLAS@example.com\nfirst@hotmail.com\nsecond@icloud.com\nFIRST@HOTMAIL.COM\nlumen@example.com');
  await page.evaluate(() => {window.realRandom = Math.random; Math.random = () => 0.88;});
  await button('查看 GPT-001 详情').click();
  await button('发送指纹测试').waitFor();
  await button('换绑').click();
  const email = page.getByLabel('新邮箱',{exact:true});
  // Invalid requests must reach the actual command and fail before any clipboard write.
  const rejected = await page.evaluate(async () => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    const snap = await invoke('snapshot');
    const row = snap.accounts.find(a => a.number === 'GPT-001');
    const args = {id:row.id,editVersion:row.editVersion,vaultGeneration:snap.vaultGeneration,
      email:'second@icloud.com',field:'mailPassword'};
    return Promise.all([args, {...args,editVersion:'stale'}, {...args,email:row.email}].map(async payload => {
      try { await invoke('copy_rebind_field',payload); return 'unexpected copy'; }
      catch (error) { return String(error); }
    }));
  });
  assert.match(rejected[0],/四列凭据/);
  assert.match(rejected[1],/账号已更新/);
  assert.match(rejected[2],/已用于当前或历史登录邮箱/);
  await page.evaluate(() => {
    const fetch = window.fetch.bind(window);
    window.testPages = [];
    window.rebindCopies = [];
    window.fetch = async (url, options) => {
      if (String(url).endsWith('/copy_rebind_field') || String(url).endsWith('/prepare_rebind')) {
        const args = JSON.parse(options.body);
        window.rebindCopies.push(args);
        return new Response(JSON.stringify(args.field !== 'refreshToken'),
          {headers:{'Content-Type':'application/json','Tauri-Response':'ok'}});
      }
      if (String(url).endsWith('/check_rebind_mailbox') && JSON.parse(options.body).email === 'first@hotmail.com') {
        return new Response(JSON.stringify({status:'ok',message:'模拟邮箱可收件。'}),
          {headers:{'Content-Type':'application/json','Tauri-Response':'ok'}});
      }
      if (String(url).endsWith('/check_rebind_mailbox') && JSON.parse(options.body).email === 'unverified@hotmail.com') {
        return new Response(JSON.stringify({status:'invalid',message:'无法通过收件箱核对所选地址，请使用邮箱主地址或选择手动换绑。'}),
          {headers:{'Content-Type':'application/json','Tauri-Response':'ok'}});
      }
      if (String(url).endsWith('/open_chatgpt_page')) {
        window.testPages.push(JSON.parse(options.body));
        return new Response(JSON.stringify('clicked'), {headers:{'Content-Type':'application/json','Tauri-Response':'ok'}});
      }
      return fetch(url,options);
    };
  });
  assert.equal(await button('登录 ChatGPT 网页版').count(),0);
  const privacy = page.getByLabel('使用无痕窗口',{exact:true});
  assert(await privacy.isChecked());
  await button('随机').waitFor();
  const panel = page.getByRole('region',{name:'协议换绑'});
  await panel.getByText('待开始').waitFor();
  assert.equal(await panel.locator('.protocol-phases li').count(),4);
  const steps = panel.locator('details ol');
  assert(!await steps.isVisible());
  await panel.locator('summary').click();
  assert.equal(await steps.locator('li').count(),16);
  assert(await steps.isVisible());
  await panel.locator('summary').click();
  assert.equal(await page.getByLabel('可用邮箱顺位').locator('option').count(),2);
  await email.fill('');
  await button('打开邮箱设置').click();
  await page.getByText(/已打开「编辑电子邮箱」/).waitFor();
  assert.equal(await page.evaluate(() => window.testPages[0].targetEmail),null);
  assert(await button('更新账号簿').isDisabled());
  await email.fill('second@icloud.com');
  await button('打开邮箱设置').click();
  await page.getByText(/已打开「编辑电子邮箱」/).waitFor();
  const pages = await page.evaluate(() => window.testPages);
  assert.equal(pages.length,2);
  assert(pages[1].privateWindow && pages[1].targetEmail==='second@icloud.com');
  assert.equal(await email.inputValue(),'second@icloud.com');
  assert.equal(pages[1].manual,false);
  await email.fill('unverified@hotmail.com');
  await page.getByText(/无法通过收件箱核对所选地址/).waitFor();
  assert(await button('打开邮箱设置').isDisabled());
  assert(await button('手动换绑').isEnabled());
  await screenshot('rebind-manual.png');
  await button('手动换绑').click();
  await page.getByText(/已打开「编辑电子邮箱」/).waitFor();
  const manual = await page.evaluate(() => window.testPages[2]);
  assert(manual.manual && manual.privateWindow && manual.targetEmail === 'unverified@hotmail.com');
  assert.equal(await email.inputValue(),'unverified@hotmail.com');
  assert(await button('更新账号簿').isDisabled());
  await email.fill('second@icloud.com');
  await page.getByText(/请确保能手动查收验证码/).waitFor();
  await privacy.uncheck();
  await page.evaluate(() => {Math.random = () => 0.1;});
  await screenshot('chatgpt-settings.png');
  const save = button('更新账号簿');
  const check = page.getByRole('checkbox',{name:/我已在 ChatGPT/});
  assert(await save.isDisabled());
  await email.fill('ATLAS@example.com');
  assert(await check.isDisabled());
  await page.evaluate(() => {
    const fetch = window.fetch.bind(window);
    window.fetch = async (url, options) => {
      if (String(url).endsWith('/choose_rebind_file')) return new Response(JSON.stringify(['first@hotmail.com','second@icloud.com']),
        {headers:{'Content-Type':'application/json','Tauri-Response':'ok'}});
      return fetch(url, options);
    };
  });
  await button('重新选择邮箱库').click();
  await button('随机').waitFor();
  await page.waitForFunction(() => document.querySelector('input[type="email"]')?.value === 'first@hotmail.com',null,{timeout:5000});
  assert.equal(await email.inputValue(),'first@hotmail.com');
  await screenshot('rebind.png');
  const advanced = page.locator('.mail-advanced');
  assert.equal(await advanced.evaluate(el => el.open), false);
  await advanced.locator('summary').click();
  await page.getByText('模拟邮箱可收件。').waitFor();
  await screenshot('rebind-advanced.png');
  for (const label of ['当前账号邮箱','当前账号密码','当前账号 2FA 密钥','目标新邮箱地址','目标新邮箱密码','目标新邮箱 clientId','目标新邮箱 refreshToken']) {
    await button('复制'+label).click();
    await button('复制当前账号邮箱').waitFor();
  }
  const copies = await page.evaluate(() => window.rebindCopies);
  assert.deepEqual(copies.map(c => c.field), ['currentEmail','currentPassword','totpKey',undefined,'mailPassword','clientId','refreshToken']);
  assert(copies.every(c => c.id === pages[0].id && c.editVersion === pages[0].editVersion && c.email === 'first@hotmail.com'));
  assert(copies.every(c => !c.field || typeof c.vaultGeneration === 'number'));
  assert.equal(await page.getByText(/refreshToken已复制/).count(),0);
  await button('随机').click();
  assert.equal(await email.inputValue(),'second@icloud.com');
  await page.getByText(/请确保能手动查收验证码/).waitFor();
  assert(await button('复制目标新邮箱密码').isDisabled());
  assert(await button('复制目标新邮箱 refreshToken').isDisabled());
  await button('复制目标新邮箱地址').click();
  assert.equal(await page.evaluate(() => window.rebindCopies.at(-1).email),'second@icloud.com');
  await advanced.locator('summary').click();
  await check.check();
  await email.fill('third@example.com');
  assert(await save.isDisabled());
  await button('取消').click();
  await dialog.getByText('atlas@example.com',{exact:true}).first().waitFor();
  await button('换绑').click();
  await button('随机').waitFor();
  assert(await privacy.isChecked());
  await page.evaluate(() => {Math.random = window.realRandom;});
  assert.equal(await email.inputValue(),'first@hotmail.com');
  await email.fill('third@example.com');
  await check.check();
  await save.click();
  await dialog.getByText('third@example.com',{exact:true}).first().waitFor();
  const row = await page.evaluate(async () => (await window.__TAURI_INTERNALS__.invoke('snapshot')).accounts.find(a => a.number === 'GPT-001'));
  assert.equal(row.previousEmail,'atlas@example.com');
  assert.equal(row.rebind,'changed');
  assert(row.hasTotp && row.hasPassword && row.rebindDate);
  await screenshot('updated.png');
  console.log('PASS: inbox selector, advanced copy controls, stale and missing credential rejection, cancel, explicit confirmation and vault update');
  await browser.close();
  process.exit(0);
}
if (mode === 'team-live') {
  const snap=await page.evaluate(()=>window.__TAURI_INTERNALS__.invoke('snapshot'));
  assert(!snap.team.enabled && !snap.devices,'old settings cannot silently pair');
  await browser.close();
  process.exit(0);
}
if (mode === 'team') {
  const navigation = page.getByRole('navigation',{name:'主要导航'});
  const geometry = () => page.locator('main[data-page] h1').evaluate(title => {
    const css=getComputedStyle(title), rect=title.getBoundingClientRect();
    const frame=title.closest('main').getBoundingClientRect();
    // Viewport and grid widths can differ by one layout unit at fractional Windows scaling.
    const renderedWidth=Math.round(frame.width*devicePixelRatio)/devicePixelRatio;
    return [rect.left, rect.top, frame.left, renderedWidth, css.fontFamily, css.fontSize, css.fontWeight, css.lineHeight];
  });
  const frames = {};
  for (const name of ['仪表盘','账号枢纽','使用价值','同步管理','用量统计','价格监控','设置','设备']) {
    if(name!=='仪表盘')await navigation.getByRole('button',{name:new RegExp('^'+name)}).click();
    await page.waitForTimeout(620);
    frames[name] = await geometry();
    if (['仪表盘','设备'].includes(name)) await page.screenshot({path:join(output,'page-'+name+'.png'),animations:'disabled'});
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false,name+' overflow');
  }
  console.log('Page title geometry',JSON.stringify(frames));
  assert(parseFloat(frames['仪表盘'][5]) > parseFloat(frames['账号枢纽'][5]),'dashboard has a dedicated larger title');
  for (const [name,frame] of Object.entries(frames)) {
    if (name!=='仪表盘') assert.deepEqual(frame,frames['账号枢纽'],name+' title and page frame');
  }
  await heading('成员工牌').waitFor();
  await button('设置设备同步').waitFor();
  await button('翻转工牌').click();
  await button('查看工牌正面').click();
  assert.equal(await navigation.getByRole('button',{name:/团队管理|^成员$/}).count(),0);
  assert.equal(await page.getByText('i***@example.com',{exact:true}).count(),0);
  const personal = await page.evaluate(()=>window.__TAURI_INTERNALS__.invoke('snapshot'));
  assert(personal.accounts.every(row => !Object.keys(row).some(key => key.startsWith('team'))));
  await page.getByRole('navigation',{name:'主要导航'}).getByRole('button',{name:'账号枢纽'}).click();
  await heading('账号枢纽').waitFor();
  assert.equal(await page.getByRole('button',{name:/喜爱/}).count(),0);
  assert.equal(await page.getByLabel('改绑筛选',{exact:true}).count(),0);
  assert.deepEqual((await page.locator('.account-toolbar select').evaluateAll(list=>list.map(s=>s.getAttribute('aria-label')))).slice(0,3),['账号来源','套餐筛选','状态筛选']);
  const localRows=await page.evaluate(async()=>(await window.__TAURI_INTERNALS__.invoke('snapshot')).accounts);
  const fixtures=[];
  assert.equal(localRows.length,25);
  for(const row of localRows.filter(r=>r.desktopSaved)){
    const original=JSON.parse(await readFile(join(data,'codex',row.linkProfile,'fixture.json'),'utf8'));
    fixtures.push({row,original});
  }
  // UI-only responses use no external accounts. Rust loopback tests cover transport.
  await page.evaluate(fixtures=>{
    const fetch=window.fetch.bind(window);
    const reply=value=>new Response(JSON.stringify(value),{headers:{'Content-Type':'application/json','Tauri-Response':'ok'}});
    window.readings=new Map();
    window.fetch=async(url,options)=>{
      const cmd=String(url).split('/').pop();
      if(cmd==='refresh_saved_desktop'){
        const {id}=JSON.parse(options.body);
        const sample=fixtures.find(item=>item.row.id===id).original;
        const used=window.showUsage;
        const windows=[{durationMinutes:300,usedPercent:used?sample.short:0,resetsAt:sample.resetsAt},
          {durationMinutes:10080,usedPercent:used?sample.week:0,resetsAt:sample.resetsWeek}];
        const trial=sample.skydive?.primary;
        const skydive=trial?{kind:'separate',trial:true,willReset:false,windows:[{usedPercent:trial.usedPercent,
          durationMinutes:trial.windowDurationMins,resetsAt:trial.resetsAt}]}:sample.plan==='pro'?{kind:'shared'}:null;
        window.readings.set(id,{windows,status:windows.some(w=>w.usedPercent>=100)?'limitReached':'available',skydive});
        return reply(true);
      }
      if(cmd==='desktop_authorization')return reply({current:false,supported:true,valid:false,saved:false,instance:false});
      if(cmd==='quick_desktop'){
        window.authRequest=JSON.parse(options.body).request;
        await new Promise(resolve=>{window.endAuth=resolve;});
        return reply('模拟授权已结束');
      }
      if(cmd==='cancel_codex_login'){window.cancelled=JSON.parse(options.body).attempt;window.endAuth();return reply(true);}
      if(cmd==='snapshot'){
        const book=await (await fetch(url,options)).json();
        for(const row of book.accounts??[])if(window.readings.has(row.id))row.observed.quota=window.readings.get(row.id);
        return reply(book);
      }
      return fetch(url,options);
    };
  },fixtures);
  const meter=(row)=>page.locator('tr[data-row="'+row.id+'"] .quota-dial:not([data-tone=skydive])');
  const values=row=>meter(row).evaluateAll(nodes=>nodes.map(n=>Number(n.getAttribute('aria-valuenow'))));
  await button('刷新 Codex').click();
  await page.locator('.table-heading').getByText(/零用量 22 个/).waitFor({timeout:60000});
  for(const {row} of fixtures)assert.deepEqual(await values(row),[100,100]);
  await page.evaluate(()=>{window.showUsage=true;});
  await button('刷新 Codex').click();
  await page.locator('.table-heading').getByText(/本次检查 22 个，取得有效额度 22 个 · 有用量 8 个 · 零用量 14 个 · 跳过 3 个/).waitFor({timeout:60000});
  for(const {row,original} of fixtures){
    assert.deepEqual(await values(row),[100-original.short,100-original.week]);
  }
  await page.locator('.toast').waitFor({state:'hidden',timeout:16000});
  const skyRow=page.locator('tr[data-row]').filter({hasText:'lumen@example.com'});
  const skyLine=skyRow.locator('.quota-dial[data-tone=skydive]');
  assert.equal(await skyLine.getAttribute('aria-valuenow'),'65.5');
  assert.deepEqual(await skyRow.locator('.quota-arc b').allTextContents(),['0%','77%','65.5%']);
  assert.equal(await skyLine.locator('path[pathLength]').getAttribute('stroke-dasharray'),'65.5 101');
  assert.equal(await skyRow.locator('.quota-arc').first().locator('path').count(),1);
  const sharedRow=page.locator('tr[data-row]').filter({hasText:'atlas@example.com'});
  assert.equal(await sharedRow.locator('.quota-dial[data-tone=skydive] b').innerText(),'共享');
  assert.equal(await sharedRow.locator('.quota-dial[role=progressbar]').count(),2);
  await page.screenshot({path:join(output,'personal-refresh.png'),animations:'disabled'});
  await skyRow.screenshot({path:join(output,'skydive-trial.png'),animations:'disabled'});
  await sharedRow.screenshot({path:join(output,'skydive-shared.png'),animations:'disabled'});
  assert.equal(await skyRow.locator('.dial-reset:visible').count(),3);
  assert.match(await skyLine.getAttribute('aria-valuetext'),/到期/);
  assert(await skyLine.locator('.dial-reset').evaluate(el=>el.innerText.includes('到期') || !!el.querySelector('svg[aria-label="到期"]')));
  const times=await skyRow.locator('.dial-reset').allInnerTexts();
  assert.match(times[0],/^2h [0-9]+m$/);
  assert.match(times[1],/d/);
  assert.doesNotMatch(await skyRow.locator('.quota-dials').innerText(),/每周|5 小时|Skydive/);
  const checkTracks=async (meter,count=3)=>{
    const tracks=await meter.locator('.quota-line progress').evaluateAll(els=>els.map(el=>{
      const {x,width}=el.getBoundingClientRect();
      return {x,width};
    }));
    assert.equal(tracks.length,count);
    assert(tracks.every(t=>t.width>0 && Math.abs(t.width-tracks[0].width)<1 && Math.abs(t.x-tracks[0].x)<1),JSON.stringify(tracks));
  };
  const hint=page.locator('.hint-panel[role=tooltip]');
  const captureHint=async (locator,name,match)=>{
    await locator.hover();
    await hint.filter({hasText:match}).waitFor({timeout:3000});
    assert.equal(await hint.count(),1);
    assert.equal(await locator.getAttribute('title'),null);
    // Let WebView2 paint the top layer. A clipped capture can scroll the page and dismiss it.
    await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));
    const clip=await hint.boundingBox();
    assert(clip.x>=0 && clip.y>=0);
    assert(await hint.evaluate(el=>el.getBoundingClientRect().right<=innerWidth && el.getBoundingClientRect().bottom<=innerHeight &&
      el.scrollHeight<=el.clientHeight+1 && el.scrollWidth<=el.clientWidth+1));
    await page.screenshot({path:join(output,'hint-'+name+'.png')});
    assert(await hint.isVisible(),name+' lost its hover during capture');
  };
  await captureHint(skyRow.locator('.quick-fp'),'fingerprint',/测试模型/);
  await captureHint(skyRow.locator('.quick-subscription'),'subscription',/订阅期限/);
  await captureHint(skyRow.locator('[data-hint-heading="账号套餐"]'),'plan',/Codex 核验/);
  await captureHint(skyRow.locator('[data-hint-heading="账号状态"]'),'status',/额度用尽/);
  await captureHint(skyRow.locator('[data-hint-heading="Codex 授权"]'),'connection',/本机已保存授权/);
  await captureHint(page.locator('.local-login-status'),'login',/本机 Codex/);
  await captureHint(button('表格视图'),'toolbar',/表格视图/);
  await page.mouse.move(0,0);
  await hint.waitFor({state:'hidden',timeout:1000});
  await skyLine.hover();
  const summary=skyRow.getByRole('tooltip');
  await summary.waitFor({timeout:3000});
  assert.equal(await summary.locator('.qs-row').count(),3);
  assert.match(await summary.locator('.qs-row[data-active=true]').textContent(),/Skydive 试用.*到期不再重置.*65.5%.*已用 34.5%.*后到期/);
  assert.match(await summary.innerText(),/最近核验/);
  // Capturing a locator scrolls the table, which intentionally dismisses a hover.
  await page.waitForTimeout(150);
  assert(await summary.isVisible());
  await page.screenshot({path:join(output,'skydive-overview.png')});
  assert(await summary.isVisible());
  await skyRow.locator('.quota-dial').first().hover();
  assert.match(await summary.locator('.qs-row[data-active=true]').innerText(),/5 小时/);
  await page.keyboard.press('Escape');
  await summary.waitFor({state:'hidden',timeout:1500});
  await sharedRow.locator('.quota-dial[data-tone=skydive]').hover();
  await sharedRow.getByRole('tooltip').getByText('Skydive 与 Codex 共享额度和重置时间').waitFor({timeout:3000});
  assert.deepEqual(await skyRow.locator('.dial-reset').allInnerTexts(),times);
  await page.mouse.move(0,0);
  await button('查看 GPT-002 详情').click();
  const detailMeter=dialog.locator('.detail-quota .quota-full');
  await detailMeter.getByRole('progressbar',{name:/Skydive 试用.*剩余 65.5%/}).waitFor();
  assert.equal(await detailMeter.locator('progress:visible').count(),3);
  assert.equal(await dialog.locator('.quota-dial').count(),0);
  await checkTracks(detailMeter);
  await detailMeter.screenshot({path:join(output,'skydive-details.png'),animations:'disabled'});
  await captureHint(dialog.getByRole('button',{name:'关闭',exact:true}),'modal',/关闭/);
  await page.keyboard.press('Escape');
  await hint.waitFor({state:'hidden',timeout:1000});
  assert(await dialog.isVisible(),'Escape dismisses only the dialog button hint');
  await detailMeter.locator('.quota-line').first().hover();
  await detailMeter.getByRole('tooltip').waitFor({timeout:3000});
  await page.keyboard.press('Escape');
  await detailMeter.getByRole('tooltip').waitFor({state:'hidden',timeout:1500});
  assert(await dialog.isVisible(),'Escape dismisses only the summary');
  await dialog.getByRole('button',{name:'关闭',exact:true}).click();
  await dialog.waitFor({state:'hidden'});
  console.log('PASS: Skydive trial remains visible alongside exhausted Codex windows and shared plans use one balance');
  const initialSize=await page.evaluate(()=>({width:innerWidth,height:innerHeight}));
  const grouping=page.getByLabel('分组方式',{exact:true});
  assert.equal(await grouping.inputValue(),'owner');
  assert.deepEqual(await grouping.locator('option').allTextContents(),['按归属分组','按套餐分组','按编号排序']);
  const listRows=page.locator('tr[data-row]');
  const ownerHeader=page.locator('tbody[data-owner-group="personal"] .account-owner-toggle');
  const checkGroupLayout=async()=>{
    const headers=page.locator('.account-owner-toggle, .account-plan-toggle');
    assert(await headers.evaluateAll(buttons=>buttons.length>0 && buttons.every(button=>{
      const action=button.querySelector('.account-group-action');
      const label=button.querySelector('strong, .pill');
      const count=button.querySelector('.account-group-count');
      const expected=button.getAttribute('aria-expanded')==='true'?'收起':'展开';
      return action===button.firstElementChild && action.textContent===expected &&
        action.getBoundingClientRect().left-button.getBoundingClientRect().left<=16 &&
        action.getBoundingClientRect().right<=label.getBoundingClientRect().left &&
        label.getBoundingClientRect().right<=count.getBoundingClientRect().left;
    })),'each group starts with its toggle, followed by the label and account count');
  };
  await ownerHeader.getByText('收起',{exact:true}).waitFor();
  assert.equal(await page.locator('.account-subplan-heading, .owner-drag-grip').count(),0);
  const firstCheck=listRows.first().getByRole('checkbox');
  await firstCheck.check();
  await page.locator('.bulk-bar').waitFor();
  await ownerHeader.click();
  assert.equal(await ownerHeader.getAttribute('aria-expanded'),'false');
  assert.equal(await listRows.count(),0);
  assert(await page.getByRole('checkbox',{name:'选择当前列表所有账号'}).isDisabled());
  await page.locator('.bulk-bar').waitFor({state:'detached'});
  await button('表格视图').click();
  await ownerHeader.getByText('展开',{exact:true}).waitFor();
  assert.equal(await listRows.count(),0);
  await ownerHeader.press('Enter');
  assert.equal(await listRows.count(),localRows.length);
  assert(await page.locator('.account-subplan-heading').count()>0);
  await checkGroupLayout();
  const firstSubplan=page.locator('.account-subplan-heading .account-plan-toggle').first();
  await firstSubplan.locator('.account-group-action').click();
  assert.equal(await firstSubplan.getAttribute('aria-expanded'),'false');
  assert(await listRows.count()<localRows.length);
  await firstSubplan.press('Enter');
  assert.equal(await listRows.count(),localRows.length);
  await button('卡片视图').click();
  assert.equal(await firstCheck.isChecked(),false);
  assert.equal(await page.locator('.account-subplan-heading').count(),0);
  console.log('PASS: collapsing an owner clears selection and stays in sync between cards and table');
  await grouping.selectOption('plan');
  assert.equal(await listRows.count(),localRows.length);
  assert(await page.locator('.account-plan-heading').count()>1);
  await checkGroupLayout();
  await grouping.selectOption('number');
  assert.equal(await page.locator('.account-plan-heading').count(),0);
  assert.equal(await listRows.count(),localRows.length);
  await grouping.selectOption('plan');
  const shortcutsFit=()=>listRows.evaluateAll(rows=>{
    const icons=rows[0].closest('.table-scroller').dataset.cards==='true' && innerWidth>1150;
    const centers=row=>['.quick-fp','.quick-subscription'].map(selector=>{
      const rect=row.querySelector(selector).getBoundingClientRect();
      return rect.left+rect.width/2;
    });
    const expected=centers(rows[0]);
    const [width,height]=icons?[66,27]:[48,25];
    const sameSize=rect=>Math.abs(rect.width-width)<1 && Math.abs(rect.height-height)<1;
    return rows.every(row=>{
      const box=selector=>row.querySelector(selector).getBoundingClientRect();
      const fp=box('.quick-fp'), calendar=box('.quick-subscription');
      return [fp,box('.fingerprint-indicator'),calendar].every(sameSize)
        && fp.right<calendar.left && calendar.left-fp.right<=11 && calendar.right<=box('.quota-column').left+1
        && centers(row).every((x,i)=>Math.abs(x-expected[i])<1)
        && ['.quick-fp svg','.quick-subscription svg'].every(selector=>(box(selector).width>0)===icons);
    });
  });
  const dialsFit=()=>skyRow.evaluate(row=>{
    const arcs=[...row.querySelectorAll('.quota-arc')].map(el=>el.getBoundingClientRect());
    return arcs.length===3 && arcs.every((r,i)=>r.width>=32 && r.height>15 &&
      (!i || (Math.abs(r.y-arcs[i-1].y)<1 && r.left>arcs[i-1].right))) &&
      arcs[2].right<row.querySelector('.detail-col button').getBoundingClientRect().left;
  });
  const dragAccountScrollbar=async()=>{
    const bar=page.locator('.account-scrollbar[data-overflow]');
    const box=await bar.boundingBox();
    assert(box && box.width>=18,'the account scrollbar needs a wide hit area even while hidden');
    const x=box.x+box.width/2;
    const waitForOpacity=value=>page.waitForFunction(expected=>
      getComputedStyle(document.querySelector('.account-scrollbar')).opacity===expected,value);
    // WebView2 can report the right opacity while stale scrollbar pixels remain on screen.
    const paintedThumbRows=async()=>{
      const png=await page.screenshot({clip:box,scale:'css'});
      return page.evaluate(async bytes=>{
        const image=await createImageBitmap(new Blob([new Uint8Array(bytes)],{type:'image/png'}));
        const {width,height}=image;
        const canvas=document.createElement('canvas');
        canvas.width=width;
        canvas.height=height;
        const ctx=canvas.getContext('2d');
        ctx.drawImage(image,0,0);
        image.close();
        const pixels=ctx.getImageData(0,0,width,height).data;
        let rows=0;
        for(let y=0;y<height;y++){
          const center=4*(width*y+Math.floor(width/2));
          const edge=4*(width*y+width-2);
          if(Math.abs(pixels[center]-pixels[edge])>50)rows++;
        }
        return rows;
      },[...png]);
    };
    await page.mouse.move(x/2,box.y+12);
    await waitForOpacity('0');
    assert.equal(await paintedThumbRows(),0,'thumb should start hidden');
    await page.mouse.move(x,box.y+box.height/2);
    await waitForOpacity('1');
    assert(await paintedThumbRows()>=36,'hovering the empty track should reveal the thumb');
    await page.mouse.move(x,box.y+20);
    await page.mouse.down();
    try { await page.mouse.move(x-90,box.y+box.height-1,{steps:8}); }
    finally { await page.mouse.up(); }
    await page.waitForFunction(()=>scrollY>0 && scrollY+innerHeight>=document.documentElement.scrollHeight-3);
    await waitForOpacity('0');
    assert.equal(await paintedThumbRows(),0,'releasing outside the track should hide the thumb');
    await page.evaluate(()=>window.scrollTo(0,0));
    await waitForOpacity('1');
    assert(await paintedThumbRows()>=36,'scrolling should reveal the thumb');
    await waitForOpacity('0');
    assert.equal(await paintedThumbRows(),0,'the thumb should disappear after scrolling stops');
  };
  for(const width of [1920,1280,960,840]){
    await page.setViewportSize({width,height:880});
    // The detail preview scrolls its owner row into view. Restore both scroll roots.
    await page.evaluate(()=>{
      window.scrollTo(0,0);
      document.querySelector('.page-header').closest('.workspace')?.scrollTo(0,0);
    });
    await page.waitForTimeout(280);
    const bounds=()=>page.evaluate(()=>['.page-header','.page-header h1','.table-heading','.account-toolbar','.table-scroller'].map(selector=>{
      const r=document.querySelector(selector).getBoundingClientRect();
      return [r.left,r.top,r.width];
    }));
    const cards=await bounds();
    assert(await page.locator('.account-toolbar .filter-select').evaluateAll(fields=>fields.every(field=>{
      const arrow=field.querySelector('svg').getBoundingClientRect();
      const box=field.querySelector('select').getBoundingClientRect();
      return arrow.left>=box.left && arrow.right<=box.right;
    })),'dropdown arrows stay inside their controls');
    await button('表格视图').click();
    await page.locator('.table-scroller[data-cards="false"]').waitFor();
    assert.deepEqual(await bounds(),cards,'table frame at '+width);
    if(width===840)await dragAccountScrollbar();
    const heights=async()=>listRows.evaluateAll(rows=>rows.map(r=>r.getBoundingClientRect().height));
    const tableHeights=await heights();
    assert.equal(await listRows.locator('.quota-dial').count(),0);
    assert.deepEqual(await skyRow.locator('.quota-line progress').evaluateAll(els=>els.map(el=>el.value)),[0,77]);
    assert.equal(await listRows.locator('.quota-line[data-skydive],.skydive-shared').count(),0);
    // WebView2 can report fractional CSS pixels at non-integral display scales.
    const tallest = Math.max(...tableHeights);
    assert(Math.abs(tallest - 54) < 0.1, `expected 54px table rows at width ${width}, got ${tallest}`);
    await checkTracks(skyRow,2);
    if(width===1280){
      await skyRow.screenshot({path:join(output,'skydive-table.png'),animations:'disabled'});
      for(const bar of await skyRow.locator('progress').all()) {
        await bar.hover();
        await summary.waitFor({timeout:3000});
        assert.match(await summary.innerText(),/Skydive 试用[\s\S]*65.5%/);
      }
      await summary.screenshot({path:join(output,'skydive-list-hover.png'),animations:'disabled'});
      await page.mouse.move(0,0);
      await summary.waitFor({state:'hidden'});
      await sharedRow.locator('progress').first().hover();
      await sharedRow.getByRole('tooltip').getByText('Skydive 与 Codex 共享额度和重置时间').waitFor({timeout:3000});
      await page.keyboard.press('Escape');
      await page.evaluate(()=>window.scrollTo(0,0));
    }
    assert(await shortcutsFit(),'table shortcut sizes, alignment or icons at '+width);
    console.log('table heights',width,Math.min(...tableHeights),Math.max(...tableHeights));
    if(width===1280||width===840) await page.screenshot({path:join(output,'account-table-'+width+'.png'),animations:'disabled'});
    await button('卡片视图').click();
    await page.locator('.table-scroller[data-cards="true"]').waitFor();
    assert.deepEqual(await bounds(),cards,'restored card frame at '+width);
    if(width===840)await dragAccountScrollbar();
    const layout=await page.locator('tr[data-row]').filter({hasText:'lumen@example.com'}).evaluate(row=>{
      const right=el=>Math.round(el.getBoundingClientRect().right);
      const list=row.closest('.table-scroller');
      return {left:Math.round(row.getBoundingClientRect().left-list.getBoundingClientRect().left),
        gutter:innerWidth-right(list),inset:right(list)-right(row),overflow:list.scrollWidth-list.clientWidth,
        clear: right(row.querySelector('.quota-dials'))<row.querySelector('.detail-col button').getBoundingClientRect().left,
        meterEnd:right(row)-right(row.querySelector('.quota-dials'))};
    });
    const cardHeights=await heights();
    assert(await dialsFit(),'three separate card dials at '+width);
    const twoDials=listRows.filter({hasText:'poppy@example.com'});
    const sizes=locator=>locator.locator('.quota-arc').evaluateAll(els=>els.map(el=>{
      const r=el.getBoundingClientRect();
      return [r.left,r.width,r.height];
    }));
    const pair=await sizes(twoDials), triple=await sizes(skyRow);
    assert.equal(pair.length,2);
    assert.equal(triple.length,3);
    assert([...pair,...triple].every(([,w,h])=>Math.abs(w-triple[0][1])<1 && Math.abs(h-triple[0][2])<1),
      'equal quota arc sizes across cards at '+width);
    assert(pair.every(([x],i)=>Math.abs(x-triple[i][0])<1),'aligned quota arcs across cards at '+width);
    assert.equal(await listRows.locator('.quota-column progress').count(),0);
    assert(await shortcutsFit(),'card shortcut sizes, alignment or icons at '+width);
    console.log('Account cards',width,JSON.stringify(layout),Math.min(...cardHeights),Math.max(...cardHeights));
    assert(Math.max(...cardHeights)-Math.min(...cardHeights)<1,'consistent card heights');
    assert(Math.max(...tableHeights)-Math.min(...tableHeights)<1,'consistent table heights');
    assert(layout.gutter<=Math.ceil(width*.032)+1 && layout.overflow===0,'card view fills the available width');
    assert(layout.clear,'quota time leaves the detail button clear');
    assert.equal(layout.inset,0,'single account fills its row');
    if(width===1280) assert(layout.left<100,'windowed plan column leaves room for account details');
    await page.screenshot({path:join(output,'account-cards-'+width+'.png'),animations:'disabled'});
    if(width===960||width===840){
      const toggles=page.locator('.account-plan-toggle');
      for(const toggle of await toggles.all())await toggle.click();
      assert.equal(await listRows.count(),0);
      await checkGroupLayout();
      assert(await page.locator('.account-plan-heading').evaluateAll(rows=>rows.every(r=>r.getBoundingClientRect().height<=40)));
      await page.screenshot({path:join(output,'collapsed-'+width+'.png'),animations:'disabled'});
      for(const toggle of await toggles.all())await toggle.click();
    }
  }
  await page.setViewportSize(initialSize);
  await button('查看结果').click();
  const batch=page.getByRole('dialog',{name:'Codex 刷新结果'});
  assert.equal(await batch.locator('.report-row').count(),8);
  assert.match(await batch.innerText(),/100% → 68%/);
  assert.match(await batch.innerText(),/100% → 93%/);
  await page.waitForTimeout(300);
  await page.screenshot({path:join(output,'refresh-results.png'),animations:'disabled'});
  await batch.getByRole('button',{name:'零用量 14'}).click();
  assert.equal(await batch.locator('.report-row').count(),14);
  await batch.getByRole('button',{name:'未取得额度 3'}).click();
  assert.equal(await batch.locator('.report-row').count(),3);
  await batch.getByRole('button',{name:'关闭'}).click();
  console.log('PASS: 25 local accounts, 22 verified, 8 with usage, 14 empty and 3 skipped');
  const search=page.getByLabel('搜索账号',{exact:true});
  await search.fill('sort-');
  const first=page.locator('tr[data-row]').first();
  const grip=button('移动 GPT-006');
  await grip.scrollIntoViewIfNeeded();
  const from=await grip.boundingBox(),to=await button('移动 GPT-008').boundingBox();
  await page.mouse.move(from.x+9,from.y+12);
  await page.mouse.down();
  await page.mouse.move(to.x+9,to.y+to.height-3,{steps:7});
  await page.locator('.row-drag-preview').waitFor();
  await page.mouse.up();
  await first.getByText('本地 008',{exact:true}).waitFor();
  const afterDrag=await page.evaluate(async()=>(await window.__TAURI_INTERNALS__.invoke('snapshot')).accounts.map(r=>r.number));
  assert.deepEqual(afterDrag.slice(5,8),['GPT-008','GPT-007','GPT-006']);
  await search.fill('');
  await page.getByText('本地 007',{exact:true}).waitFor();
  console.log('PASS: pointer drag within filtered accounts preserves hidden positions');
  await page.locator('tr[data-row]').filter({hasText:'atlas@example.com'}).locator('.avatar').click();
  const receiptCard=page.getByRole('dialog',{name:'账号用量收据'});
  const readBook=mode=>page.evaluate(mode=>window.__TAURI_INTERNALS__.invoke('account_usage_totals',{mode}),mode);
  const atlas=localRows.find(row=>row.email==='atlas@example.com').id;
  await receiptCard.locator('.receipt-front').getByText('$0.0053',{exact:true}).waitFor();
  assert.equal((await readBook('cached')).unassigned,1);
  assert.equal(await receiptCard.locator('.receipt-scan').count(),0);
  await writeFile(join(data,'fixture-sessions-atlas','rollout-receipt-rescan.jsonl'),JSON.stringify({
    timestamp:new Date().toISOString(),type:'token_usage_record',payload:{response_id:'receipt-rescan',
      model:'gpt-6.3-astra',usage:{input_tokens:1000,output_tokens:100}}
  })+'\n',{flag:'wx'});
  const firstPost=await readBook('force');
  assert.equal(firstPost.accounts[atlas].tokens,2300);
  assert.deepEqual(await readBook('force'),firstPost);
  // Replace only the synthetic file just created with wx. A log rotation must
  // not subtract posted charges, even on the next unlock.
  await writeFile(join(data,'fixture-sessions-atlas','rollout-receipt-rescan.jsonl'),'');
  assert.deepEqual(await readBook('force'),firstPost);
  await page.keyboard.press('Escape');
  await receiptCard.waitFor({state:'hidden'});
  await button('锁定账号库').click();
  await heading('解锁账号库').waitFor();
  await page.getByLabel('主密码',{exact:true}).fill(master);
  await button('解锁').click();
  await heading('ChatGPT 账号簿').waitFor();
  assert.deepEqual(await readBook('force'),firstPost);
  await navigation.getByRole('button',{name:'账号枢纽'}).click();
  await page.locator('tr[data-row]').filter({hasText:'atlas@example.com'}).locator('.avatar').click();
  await receiptCard.locator('.receipt-front').getByText('$0.0173',{exact:true}).waitFor();
  await receiptCard.locator('.receipt-front').getByText('2,300',{exact:true}).waitFor();
  await page.waitForTimeout(350);
  await page.screenshot({path:join(output,'receipt-ledger.png')});
  await page.keyboard.press('Escape');
  await receiptCard.waitFor({state:'hidden'});
  console.log('PASS: encrypted ledger survives rescans, log rotation and lock/unlock; conflicting usage unassigned');
  assert(!(await page.evaluate(()=>window.__TAURI_INTERNALS__.invoke('snapshot'))).accounts.some(row=>row.email==='imported@example.com'));
  await button('查看 GPT-004 详情').click();
  const connection = dialog.locator('.connection-panel');
  await connection.getByText('未授权',{exact:true}).waitFor();
  assert.equal(await connection.getByText(/当前额度来自团队成员 Alice/).count(),0);
  assert.equal(await connection.getByRole('progressbar',{name:/剩余 58%/}).count(),0);
  assert.equal(await connection.getByRole('button',{name:'刷新',exact:true}).count(),0);
  await dialog.getByRole('button',{name:'关闭',exact:true}).click();
  console.log('PASS: teammate quota does not appear on a personal account requiring reauthentication');
  await button('查看 GPT-001 详情').click();
  const atlasDetail = page.getByRole('dialog',{name:'账号详情'});
  await atlasDetail.getByText('atlas@example.com',{exact:true}).first().waitFor();
  assert.equal(await atlasDetail.getByText(/小周近期选择/).count(),0);
  await atlasDetail.getByRole('button',{name:'管理本机授权'}).click();
  const warning = page.getByRole('dialog',{name:'自动切换 Codex 账号'});
  assert.equal(await warning.getByText(/其他成员近期选择或登录过此账号/).count(),0);
  const quick = warning.getByRole('button',{name:'授权 Codex',exact:true});
  await warning.getByText('首次需授权',{exact:true}).waitFor();
  await warning.getByRole('button',{name:'手动选择文件',exact:true}).waitFor();
  await warning.screenshot({path:join(output,'desktop-authorization.png'),animations:'disabled'});
  assert(await quick.isEnabled());
  assert(await warning.getByRole('button',{name:'取消',exact:true}).evaluate(b=>document.activeElement===b));
  await warning.getByText('高级选项',{exact:true}).click();
  assert(await warning.getByRole('button',{name:'退出并自动登录'}).isDisabled());
  await warning.getByRole('checkbox',{name:/我已确认/}).check();
  assert(await warning.getByRole('button',{name:'退出并自动登录'}).isEnabled());
  assert(await quick.isEnabled());
  await quick.click();
  await page.waitForFunction(()=>!!window.endAuth);
  await warning.getByRole('button',{name:'取消操作',exact:true}).click();
  await warning.waitFor({state:'hidden'});
  assert(await page.evaluate(()=>window.cancelled===window.authRequest.attempt && window.authRequest.action==='authorize'));
  const updated=await page.evaluate(()=>window.__TAURI_INTERNALS__.invoke('snapshot'));
  assert.equal(updated.accounts.find(row=>row.id===atlas).linkProfile,localRows.find(row=>row.id===atlas).linkProfile);
  console.log('PASS: simulated authorization cancellation targets the correct attempt and preserves the old association');
  const mockRequests = async () => readFile(process.env.TEAM_MOCK_LOG,'utf8').catch(err=>{if(err.code==='ENOENT')return '';throw err;});
  const selectionRequests = async () => (await mockRequests()).trim().split('\n').filter(Boolean)
    .map(line=>JSON.parse(line)).filter(row=>row.path==='/v1/me/usage' && row.method==='PUT');
  assert.equal((await selectionRequests()).length,0);
  await atlasDetail.getByRole('button',{name:'管理本机授权'}).click();
  await quick.click();
  await page.waitForFunction(()=>window.authRequest.attempt!==window.cancelled);
  await page.evaluate(()=>window.endAuth());
  await warning.waitFor({state:'hidden'});
  assert.equal((await selectionRequests()).length,0);
  console.log('PASS: completing the simulated authorization dialog does not publish a team selection');
  await atlasDetail.getByRole('button',{name:'显示密码'}).click();
  await atlasDetail.getByText('mock-login-password',{exact:true}).waitFor();
  await atlasDetail.getByRole('button',{name:'关闭',exact:true}).click();
  await navigation.getByRole('button',{name:'同步管理',exact:true}).click();
  await heading('同步管理').waitFor();
  assert.equal(await page.getByRole('button',{name:'创建团队空间'}).isDisabled(),true);
  await button('加入已有空间').click();
  await page.getByLabel('一次性配对码',{exact:true}).waitFor();
  assert.equal(await page.getByRole('button',{name:'连接设备'}).isDisabled(),true);
  await screenshot('device-sync.png');
  const mockLog=process.env.TEAM_MOCK_LOG;
  if(!mockLog)throw new Error('TEAM_MOCK_LOG is required');
  const disabled = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke('snapshot'));
  assert.equal(disabled.team.enabled, false);
  assert.equal(disabled.team.autoImport, false);
  assert.equal(disabled.team.connected, false);
  assert.equal(disabled.team.accounts.length, 0);
  assert(disabled.accounts.some(account => account.email === 'lumen@example.com'));
  assert(!disabled.accounts.some(account => account.team));
  const requests = await mockRequests();
  for (const secret of ['mock-login-password','GEZDGNBVGY3TQOJQ','atlas@example.com','用于验证的模拟账号',
    'imported-password','imported@example.com','团队自动导入测试','team-conflict-password','团队冲突版本']) {
    assert.equal(requests.includes(secret), false, `team request leaked ${secret}`);
  }
  assert.equal(requests.includes('/v1/accounts'), false);
  assert.equal(requests.includes('/v1/observations'), false);
  assert.equal(requests.includes('include=secret'), false);
  assert(!requests.includes('/v1/accounts/secrets'));
  assert.equal((await selectionRequests()).length,0,'personal binding must stay local');
  assert.equal(requests.includes('ciphertext'), false, 'binding alone must not authorize a credential upload');
  assert.equal(disabled.devices,null);
  assert.equal(requests.trim().split('\n').filter(Boolean).map(line=>JSON.parse(line)).filter(r=>r.path.startsWith('/v1/')).length,0);
  console.log('PASS: legacy config is inert, no uploads, device pairing requires explicit consent');
  await browser.close();
  process.exit(0);
}
const firstNavigation = page.getByRole('navigation',{name:'主要导航'}).getByRole('button').first();
assert.equal((await firstNavigation.textContent()).trim(),'仪表盘');
assert.equal(await firstNavigation.getAttribute('aria-current'),'page');
const localStatus = page.locator('.local-login-status');
async function checkGripCenter() {
  const bounds = await page.locator('.drag-indicator').evaluate(node=>{
    const icon = node.querySelector('svg').getBoundingClientRect();
    const controls = document.querySelector('.window-controls:not(.cluster-toggle)').getBoundingClientRect();
    const left = document.querySelector('.cluster-toggle')?.getBoundingClientRect().right ?? 0;
    return {
      offset:icon.left + icon.width / 2 - innerWidth / 2,
      clearance:Math.min(controls.left - node.getBoundingClientRect().right, node.getBoundingClientRect().left - left),
    };
  });
  assert(Math.abs(bounds.offset) < 1 && bounds.clearance > 0, JSON.stringify(bounds));
}
if (mode === 'desktop' || mode === 'compact') {
  const frame = page.getByRole('banner',{name:'账号簿窗口'});
  const grip = frame.locator('[data-tauri-drag-region]');
  await grip.waitFor();
  const indicator = grip.locator('.drag-indicator');
  await localStatus.hover();
  await indicator.evaluate(node=>Promise.all(node.getAnimations().map(animation=>animation.finished)));
  assert.equal(await indicator.evaluate(node=>getComputedStyle(node).opacity),'0');
  await grip.hover();
  await indicator.evaluate(node=>Promise.all(node.getAnimations().map(animation=>animation.finished)));
  assert.equal(await indicator.evaluate(node=>getComputedStyle(node).opacity),'1');
  await checkGripCenter();
  await localStatus.waitFor();
  const geometry = await frame.evaluate(header=>{
    const drag = header.querySelector('.window-drag');
    const controls = [...header.querySelectorAll('.window-controls button')];
    const hit = node=>{
      const rect = node.getBoundingClientRect();
      return document.elementFromPoint(rect.x+rect.width/2,rect.y+rect.height/2);
    };
    return {
      handle:[drag,...drag.children].every(node=>hit(node)===drag),
      buttons:controls.every(node=>node.contains(hit(node)) && !node.closest('[data-tauri-drag-region]')),
      heights:new Set(controls.map(node=>node.offsetHeight)).size,
      cursor:getComputedStyle(drag).cursor,
    };
  });
  assert.deepEqual(geometry,{handle:true,buttons:true,heights:1,cursor:'grab'});
}
if (mode === 'compact' || mode === 'desktop') {
  if(mode==='compact')await page.evaluate(async()=>{
    const book=await window.__TAURI_INTERNALS__.invoke('snapshot');
    window.atlasId=book.accounts.find(a=>a.email==='atlas@example.com').id;
  });
  await localStatus.getByText('点击检测',{exact:true}).waitFor();
  await page.evaluate(()=>{window.dispatchEvent(new Event('focus')); document.dispatchEvent(new Event('visibilitychange'));});
  assert(!(await readdir(localHome)).includes('local-launches.txt'));
  assert.equal(await page.locator('[data-local-login=true]').count(),0);
  await localStatus.click();
  await localStatus.getByText('GPT-001',{exact:true}).waitFor();
}
if (mode === 'compact') {
  const workspace = () => page.evaluate(()=>({x:screenX,y:screenY,w:innerWidth,h:innerHeight}));
  const enter = button('进入紧凑模式');
  const expand = button('返回完整工作台');
  const serial = page.locator('.pass-front .pass-id small');
  const panel = page.getByRole('main',{name:'置顶账号卡'});
  const compactSize = async () => {
    await panel.waitFor();
    await page.waitForFunction(()=>innerWidth<600);
    const rect = await workspace();
    // WebView2 can apply an independent text/viewport scale to the native logical size.
    assert(rect.w < bounds.w / 2 && rect.h < bounds.h / 2 && Math.abs(rect.w/rect.h-348/202)<.04,JSON.stringify(rect));
  };
  const bounds = await workspace();
  checkTopmost(false);
  await enter.click();
  await compactSize();
  const quota = panel.getByRole('region',{name:'账号额度'});
  await quota.locator('progress').first().waitFor();
  assert.equal(await quota.locator('.quota-dial').count(),0);
  const count = Number((await panel.locator('output').textContent()).split('/')[1]);
  const number = panel.locator('.compact-identity strong');
  for (let i=0; i<count && await number.textContent()!=='GPT-001'; i++) await button('下一张账号卡').click();
  await panel.getByText('atlas@example.com',{exact:true}).waitFor();
  await page.locator('.compact-pass[data-local-login=true]').waitFor();
  // Pro uses the weekly window in the compact dashboard.
  await panel.getByText('7d',{exact:true}).waitFor();
  await panel.getByText('47%',{exact:true}).waitFor();
  checkTopmost(true);
  const first = await panel.locator('.compact-identity strong').textContent();
  await button('下一张账号卡').click();
  assert.notEqual(await panel.locator('.compact-identity strong').textContent(),first);
  assert.equal(await panel.getAttribute('data-local-login'),null);
  await button('上一张账号卡').click();
  assert.equal(await panel.locator('.compact-identity strong').textContent(),first);
  // Only the explicit monitor request can promote this sample to the visible snapshot.
  await page.evaluate(()=>{window.nextWeek=59;});
  await button('刷新当前账号额度').click();
  await panel.getByText('41%',{exact:true}).waitFor();
  assert.equal(await page.evaluate(()=>window.sampledWeek),59);
  await page.screenshot({path:join(output,'compact-pass.png')});
  assert(await panel.evaluate(el=>el.scrollHeight<=el.clientHeight && el.scrollWidth<=el.clientWidth));
  await button('下一张账号卡').click();
  const chosen = await panel.locator('.compact-identity strong').textContent();
  await expand.click();
  await heading('ChatGPT 账号簿').waitFor();
  assert.equal(await serial.textContent(),chosen);
  assert.deepEqual(await workspace(),bounds);
  checkTopmost(false);
  await button('最大化窗口').click();
  await button('还原窗口').waitFor();
  await checkGripCenter();
  await enter.click();
  await compactSize();
  checkTopmost(true);
  await page.getByRole('button',{name:'返回完整工作台'}).focus();
  await page.keyboard.press('Escape');
  await button('还原窗口').click();
  await button('最大化窗口').waitFor();
  assert.deepEqual(await workspace(),bounds);
  checkTopmost(false);
  await enter.click();
  await compactSize();
  await page.evaluate(()=>window.__TAURI_INTERNALS__.invoke('lock'));
  await page.reload();
  await panel.getByText('账号库已锁定',{exact:true}).waitFor();
  assert.equal(await panel.locator('progress').count(),0);
  checkTopmost(true);
  await expand.click();
  await heading('解锁账号库').waitFor();
  assert.deepEqual(await workspace(),bounds);
  checkTopmost(false);
  await checkGripCenter();
  console.log('PASS: native compact sizing and topmost, simulated native quota refresh, account selection, normal/maximized restore, and locked vault');
  await browser.close();
  process.exit(0);
}
if (mode === 'desktop') {
  const pass = button('翻转账号卡');
  const serial = page.locator('.pass-front .pass-id small');
  await button('下一张账号卡').waitFor();
  const count = await page.evaluate(async()=>(await window.__TAURI_INTERNALS__.invoke('snapshot')).accounts.length);
  for (let index=0; index<count && await serial.textContent()!=='GPT-001'; index++) {
    await button('下一张账号卡').click();
  }
  assert.equal(await serial.textContent(),'GPT-001');
  await page.locator('.pass-mount .pass-rotor[data-local-login=true]').waitFor();
  await page.locator('.pass-stage').screenshot({path:join(output,'local-pass.png')});
  await pass.focus();
  await page.keyboard.press('Space');
  await button('快捷切换账号').click();
  const confirmation = page.getByRole('dialog',{name:'自动切换 Codex 账号'});
  await confirmation.getByText('高级选项',{exact:true}).click();
  assert(await confirmation.getByRole('button',{name:'退出并自动登录'}).isDisabled());
  assert.equal(await confirmation.locator('.confirm-email').textContent(),'atlas@example.com');
  await confirmation.getByRole('button',{name:'取消',exact:true}).click();
  await confirmation.waitFor({state:'hidden'});
}
if (mode === 'update-live') {
  const reminder = page.getByRole('dialog',{name:/^发现新版本 v/});
  await page.addLocatorHandler(reminder,()=>reminder.getByRole('button',{name:'稍后再说'}).click());
  await button('设置').click();
  const panel = page.getByRole('region',{name:'应用更新',exact:true});
  const result = panel.getByRole('status').filter({hasText:/已是最新版本|发现新版本|未能确认最新版本/});
  await result.waitFor({timeout:60000});
  if ((await result.innerText()).includes('未能确认')) throw new Error(await panel.getByRole('alert').innerText());
  console.log('PASS: authenticated release check after unlock',await panel.getByText(/^当前版本 v/).innerText(),await result.innerText());
  await browser.close();
  process.exit(0);
}
if (mode === 'update') {
  await button('设置').click();
  const panel = page.getByRole('region',{name:'应用更新',exact:true});
  await panel.getByRole('status').filter({hasText:'已是最新版本'}).waitFor();
  await panel.getByText('已检查 GitHub 发布版本。',{exact:true}).waitFor();
  await panel.screenshot({path:join(output,'public-update.png')});
  assert.equal(await panel.locator('code').count(),0);
  const beta = panel.getByRole('switch',{name:'接收 Beta 版本更新'});
  if (expectedBuild) await panel.getByText('构建 '+expectedBuild.slice(0,12),{exact:false}).waitFor();
  const defaultBeta = (await panel.getByText(/^当前版本 v/).innerText()).includes('-beta.');
  assert.equal(await beta.isChecked(), defaultBeta);
  assert.equal(await page.evaluate(() => window.lastCheckBeta), defaultBeta);
  if (defaultBeta) {
    await beta.uncheck();
    // Switching channels schedules a fresh automatic check. Let it finish
    // before the manual scenarios so it cannot clear the install error.
    await page.waitForFunction(() => window.lastCheckBeta === false);
    await panel.getByRole('status').filter({hasText:'已是最新版本'}).waitFor();
  }
  await page.evaluate(() => { window.fixtureCheckFails = true; });
  await panel.getByRole('button',{name:'检查更新'}).click();
  await panel.getByRole('status').filter({hasText:'未能确认最新版本'}).waitFor();
  await panel.getByRole('alert').filter({hasText:'gh auth status'}).waitFor();
  await panel.getByText('请检查网络连接或稍后重试。',{exact:true}).waitFor();
  assert.equal(await panel.getByText('已是最新版本',{exact:true}).count(),0);
  await page.evaluate(() => { window.fixtureCheckFails = false; });
  await panel.getByRole('button',{name:'检查更新'}).click();
  await panel.getByRole('status').filter({hasText:'已是最新版本'}).waitFor();
  assert.equal(await panel.getByRole('alert').count(),0);
  const frame = page.getByRole('banner',{name:'账号簿窗口'});
  assert.equal(await frame.locator('[data-tauri-drag-region]').count(),1);
  assert.match(await frame.locator('[data-tauri-drag-region]').getAttribute('aria-label'),/拖动窗口/);
  await frame.locator('.window-controls').getByText('已解锁',{exact:true}).waitFor();
  assert.equal(await page.getByRole('button',{name:'锁定',exact:true}).count(),0);
  assert.equal(await page.getByRole('button',{name:'锁定账号库',exact:true}).count(),1);
  await frame.getByRole('button',{name:'最大化窗口'}).click();
  await frame.getByRole('button',{name:'还原窗口'}).click();
  await frame.getByRole('button',{name:'最大化窗口'}).waitFor();
  await frame.getByRole('button',{name:'最小化窗口'}).waitFor();
  await frame.getByRole('button',{name:'关闭账号簿'}).waitFor();
  await page.evaluate(() => { window.offerFixtureUpdate = true; });
  await panel.getByRole('button',{name:'检查更新'}).click();
  const reminder = page.getByRole('dialog',{name:'发现新版本 v9.9.9',exact:true});
  await reminder.getByRole('button',{name:'稍后再说'}).click();
  await reminder.waitFor({state:'hidden'});
  await panel.getByText('发现新版本 v9.9.9',{exact:true}).waitFor();
  await panel.getByRole('button',{name:'检查更新'}).click();
  await panel.getByText('发现新版本 v9.9.9',{exact:true}).waitFor();
  assert.equal(await reminder.count(),0);
  await button('账号枢纽').click();
  await checkGripCenter();
  await button('新版本 v9.9.9').click();
  await panel.getByRole('button',{name:'更新并重启'}).click();
  await page.getByRole('dialog',{name:'应用更新'}).waitFor();
  await panel.getByRole('alert').filter({hasText:'模拟下载中断'}).waitFor();
  assert.equal(await page.getByRole('dialog',{name:'应用更新'}).count(),0);
  await screenshot('app-update-preview.png');
  assert.deepEqual(await page.evaluate(()=>window.installArgs), {version:'9.9.9',includeBeta:false});
  await page.evaluate(()=>{window.offerBeta = true;});
  await beta.check();
  assert.equal(await panel.getByText('发现新版本 v9.9.9',{exact:true}).count(),0);
  const betaReminder = page.getByRole('dialog',{name:'发现新版本 v9.10.0-beta.3'});
  await betaReminder.getByRole('button',{name:'查看更新'}).click();
  await panel.getByText('发现新版本 v9.10.0-beta.3',{exact:true}).waitFor();
  await button('打开 GitHub 发布页').click();
  assert.deepEqual(await page.evaluate(()=>window.releasePageArgs), {version:'9.10.0-beta.3',includeBeta:true});
  await button('更新并重启').click();
  await panel.getByRole('alert').filter({hasText:'模拟下载中断'}).waitFor();
  assert.deepEqual(await page.evaluate(()=>window.installArgs), {version:'9.10.0-beta.3',includeBeta:true});
  await button('锁定账号库').click();
  await heading('解锁账号库').waitFor();
  await page.reload();
  await page.getByLabel('主密码',{exact:true}).fill(master);
  await button('解锁').click();
  await button('设置').click();
  await panel.getByRole('status').filter({hasText:'已是最新版本'}).waitFor();
  assert(await beta.isChecked());
  assert.equal(await page.evaluate(()=>window.lastCheckBeta),true);
  await screenshot('settings-beta.png');
  await page.evaluate(()=>{window.offerBeta = true;});
  await button('检查更新').click();
  await panel.getByText('发现新版本 v9.10.0-beta.3',{exact:true}).waitFor();
  await beta.uncheck();
  assert.equal(await panel.getByRole('button',{name:'更新并重启'}).count(),0);
  await panel.getByRole('status').filter({hasText:'已是最新版本'}).waitFor();
  assert.equal(await page.evaluate(()=>window.lastCheckBeta),false);
  assert.equal(await betaReminder.count(),0);
  console.log('PASS: beta opt-in, saved preference after reload, manual/automatic checks, release page, install and opt-out');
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
  await page.locator('.market-gap-key').getByText('未采样',{exact:true}).waitFor();
  const gapPositions = await chart.evaluate(el => {
    const span = el.clientWidth - 91;
    return {observed: 14 + span * .2, internal: 14 + span * .64, trailing: 14 + span * .97};
  });
  const assertGapShading = async (plot, expected = [232,235,238,255]) => {
    const pixels = await plot.evaluate((el, positions) => {
      const ctx = el.getContext('2d');
      const ratio = el.width / el.clientWidth;
      const pixel = (x, y) => [...ctx.getImageData(Math.round(x * ratio),Math.round(y * ratio),1,1).data];
      return [pixel(positions.observed,26),pixel(positions.internal,26),pixel(positions.trailing,el.clientHeight - 42)];
    },gapPositions);
    assert.notDeepEqual(pixels[0],expected);
    assert.deepEqual(pixels[1],expected);
    assert.deepEqual(pixels[2],expected);
  };
  await assertGapShading(chart);
  await chart.press('ArrowRight');
  assert.match(await page.locator('.usage-chart-caption').textContent(), /开.*高.*低.*模拟渠道/);
  await button('15 分钟').focus();
  await chart.hover({position:{x:gapPositions.internal,y:100}});
  await page.locator('.usage-chart-caption').getByText(/未采样/).waitFor();
  await chart.locator('..').locator('..').screenshot({path:join(output,'price-market-preview.png'),animations:'disabled'});
  await button('日 K').click();
  await chart.waitFor();
  await page.getByRole('checkbox',{name:'过滤自建卡网'}).check();
  await chart.waitFor();
  await button('分时').click();
  const intraday = page.getByRole('img',{name:'最低报价折线图'});
  await intraday.waitFor();
  await assertGapShading(intraday);
  await intraday.hover({position:{x:gapPositions.trailing,y:100}});
  await page.locator('.usage-chart-caption').getByText(/未采样/).waitFor();
  await button('设置').click();
  await button('预览夜间').click();
  await button('价格监控').click();
  await button('15 分钟').click();
  await chart.waitFor();
  await page.waitForFunction(()=>document.documentElement.dataset.theme==='night');
  await assertGapShading(chart, [39,50,68,255]);
  await chart.locator('..').screenshot({path:join(output,'night-market.png'),animations:'disabled'});
  await button('分时').click();
  await intraday.waitFor();
  await assertGapShading(intraday, [39,50,68,255]);
  console.log('PASS: night palette on candle and intraday charts');
  console.log('PASS: candlestick and intraday views, moving averages, OHLC, and monitored time gaps');
  await browser.close();
  process.exit(0);
}
if (mode === 'pool') {
  const pass = button('翻转账号卡');
  const serial = page.locator('.pass-front .pass-id small');
  await page.getByRole('meter',{name:'五小时窗额度余量'}).first().waitFor();
  const featured = await serial.textContent();
  assert.equal(await page.locator('.neighbor-pass').count(),2);
  assert.equal(await page.locator('.exhibit-controls output,.deck-hint').count(),0);
  assert.equal(await page.locator('.product-signature').innerText(),'Account Deck');
  const badge = '.pass-stamp';
  assert.equal(await page.locator('.pass-front').locator(badge).count(),1);
  await button('下一张账号卡').click();
  const next = await serial.textContent();
  assert.notEqual(next,featured);
  const previous = page.locator('.neighbor-pass.previous');
  assert((await previous.innerText()).includes(featured));
  assert.equal(await previous.locator(badge).count(),1);
  if (!await page.evaluate(()=>matchMedia('(prefers-reduced-motion: reduce)').matches)) {
    assert.equal(await page.locator('.outgoing-pass').locator(badge).count(),1);
  }
  const stamp=await previous.locator(badge).boundingBox();
  assert(stamp.height<stamp.width,'the lower card keeps a horizontal recommendation badge');
  await button('上一张账号卡').click();
  assert.equal(await serial.textContent(),featured);
  assert.equal(await page.locator('.pass-front').locator(badge).count(),1);
  const settled=()=>page.locator('.outgoing-pass').waitFor({state:'detached'});
  await settled();
  const currentView=await page.evaluate(()=>({width:innerWidth,height:innerHeight}));
  for(const width of [840,960,1280,1920]) {
    await page.setViewportSize({width,height:880});
    const card=await pass.boundingBox();
    assert(Math.abs(card.width/card.height-85.6/53.98)<.01, 'ISO ID-1 proportions');
    assert(await page.locator('.pass-mount').evaluate(holder=>{
      const top=holder.getBoundingClientRect();
      const layers=Array.from(holder.querySelectorAll('.neighbor-pass'),el=>{
        const rect=el.getBoundingClientRect();
        const matrix=new DOMMatrix(getComputedStyle(el).transform);
        return {offset:rect.bottom-top.bottom,center:(rect.left+rect.right-top.left-top.right)/2,angle:matrix.b};
      }).sort((a,b)=>a.offset-b.offset);
      return layers.every(layer=>Math.abs(layer.center)<.5 && layer.angle===0) &&
        layers[0].offset>3 && Math.abs(layers[1].offset-2*layers[0].offset)<.5;
    }), 'deck layers stay centered, level and evenly spaced at '+width);
    assert(await pass.evaluate(el=>{
      const depth=selector=>new DOMMatrix(getComputedStyle(el.querySelector(selector)).transform).m43;
      return depth('.pass-front')>0 && depth('.pass-back')<0;
    }), 'card faces have physical separation');
    if(width===1280) assert(card.width>305 && card.width<350,'slightly smaller dashboard card');
    assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
    assert(await page.locator('.pass-front').evaluate(el=>el.scrollHeight<=el.clientHeight+1));
    if(width===1280 || width===840)await page.screenshot({path:join(output,'card-front-'+width+'.png'),animations:'disabled'});
  }
  await page.setViewportSize(currentView);
  await pass.focus();
  const reducedMotion=await page.evaluate(()=>matchMedia('(prefers-reduced-motion: reduce)').matches);
  const rotor=page.locator('.pass-rotor');
  const underneath=page.locator('.neighbor-pass.next');
  assert.equal(await underneath.locator('.pass-id small').textContent(),next);
  assert.equal(await underneath.locator('.pass-word').textContent(),'Codex');
  assert.equal(await underneath.locator('.card-chip').count(),1);
  if (!reducedMotion) await rotor.evaluate(el=>{
    el.addEventListener('transitionrun',()=>{
      for(const anim of el.getAnimations()) anim.pause();
    },{once:true});
  });
  await page.keyboard.press('Enter');
  assert.equal(await pass.getAttribute('aria-pressed'),'true');
  if (!reducedMotion) {
    for(const angle of [55,90,130]) {
      await rotor.evaluate((el,angle)=>{
        const flip=el.getAnimations().find(anim=>anim.transitionProperty==='transform');
        const target=Math.cos(angle*Math.PI/180);
        let low=0, high=flip.effect.getTiming().duration;
        for(let i=0;i<12;i++) {
          flip.currentTime=(low+high)/2;
          if(new DOMMatrix(getComputedStyle(el).transform).m11>target) low=flip.currentTime;
          else high=flip.currentTime;
        }
      },angle);
      const action=await rotor.locator('.pass-switch').boundingBox();
      if(angle===90) assert(action.width<2,'the switch turns edge-on with the back');
      if(angle===130) {
        const back=await pass.locator('.pass-back').boundingBox();
        assert(action.x>=back.x && action.x+action.width<=back.x+back.width,'switch stays on the angled back');
      }
      await page.locator('.access-exhibit').screenshot({path:join(output,'card-flip-'+angle+'.png')});
    }
    await rotor.evaluate(el=>el.getAnimations().forEach(anim=>anim.play()));
  }
  await button('快捷切换账号').waitFor();
  await page.waitForTimeout(550);
  await page.screenshot({path:join(output,'card-back.png'),animations:'disabled'});
  const featuredPlan=await pass.locator('.pass-front .pass-id b').textContent();
  assert.equal(await pass.locator('.pass-back progress').count(),/^(Plus|Team)$/i.test(featuredPlan)?2:1);
  await pass.locator('.pass-back .quota-line').first().hover();
  await pass.getByRole('tooltip').getByText('最近核验',{exact:false}).first().waitFor({timeout:3000});
  await pass.locator('.back-score').hover();
  await page.getByRole('tooltip').filter({hasText:'账号使用价值分'}).waitFor({timeout:3000});
  const face=pass.locator('.pass-back .card-back-id strong');
  const backScroll=await page.evaluate(()=>scrollY);
  const wheelSettled=async()=>{
    if(reducedMotion) await page.waitForTimeout(460);
    await settled();
  };
  await pass.hover();
  await page.mouse.wheel(0,110);
  await face.filter({hasText:next}).waitFor();
  assert.equal(await pass.getAttribute('aria-pressed'),'true');
  assert.equal(await pass.locator('.pass-front').getAttribute('aria-hidden'),'true');
  if (!await page.evaluate(()=>matchMedia('(prefers-reduced-motion: reduce)').matches)) {
    assert.equal(await page.locator('.outgoing-pass .card-back-id strong').textContent(),featured);
    assert.equal(await page.locator('.outgoing-pass .card-chip').count(),0);
    assert(await page.locator('.deck-draw').evaluate(el=>el.getAnimations().length>0));
    await page.locator('.pass-mount').evaluate(holder=>{
      for (const layer of holder.querySelectorAll('.deck-draw,.outgoing-pass')) {
        for (const anim of layer.getAnimations()) {
          anim.pause();
          anim.currentTime=anim.effect.getTiming().duration*(.4);
        }
      }
    });
    assert(await page.locator('.pass-mount').evaluate(holder=>{
      const old=getComputedStyle(holder.querySelector('.outgoing-pass'));
      const current=getComputedStyle(holder.querySelector('.deck-draw'));
      return old.opacity==='1' && current.opacity==='1' && Number(old.zIndex)<Number(current.zIndex);
    }), 'the old quota never bleeds through the current card at the lift');
    await page.screenshot({path:join(output,'card-draw.png')});
    await page.locator('.pass-mount').evaluate(holder=>{
      for (const layer of holder.querySelectorAll('.deck-draw,.outgoing-pass')) {
        for (const anim of layer.getAnimations()) anim.play();
      }
    });
  }
  await wheelSettled();
  await page.mouse.wheel(0,-110);
  await face.filter({hasText:featured}).waitFor();
  await wheelSettled();
  assert.equal(await pass.getAttribute('aria-pressed'),'true');
  assert.equal(await page.evaluate(()=>scrollY),backScroll);
  await button('下一张账号卡').click();
  await face.filter({hasText:next}).waitFor();
  await page.keyboard.press('ArrowLeft');
  await face.filter({hasText:featured}).waitFor();
  await settled();
  assert.equal(await pass.getAttribute('aria-pressed'),'true');
  assert.equal(await button('快捷切换账号').count(),1);
  await pass.hover();
  // Hold the same wheel cadence across discrete ticks, trackpad deltas and reversals.
  for(const [step,expected] of [[1,next],[-1,featured]]) {
    await page.mouse.wheel(0,step*110);
    await face.filter({hasText:expected}).waitFor();
    const burst=await page.locator('.pass-stage').evaluate(async (stage,step)=>{
      const layer=stage.querySelector('.deck-draw');
      const anim=layer.getAnimations()[0];
      const seen=[];
      for(const delta of [110,120,500,-140,10,22,30,-120]) {
        const wheel=new WheelEvent('wheel',{deltaY:step*delta,bubbles:true,cancelable:true});
        stage.dispatchEvent(wheel);
        if (!wheel.defaultPrevented) throw Error('wheel scrolled page');
        await new Promise(resolve=>setTimeout(resolve,18));
        seen.push(stage.querySelector('.pass-back .card-back-id strong').textContent);
      }
      return {seen,duration:anim?.effect.getTiming().duration,uninterrupted:layer.getAnimations()[0]===anim};
    },step);
    assert(burst.seen.every(number=>number===expected),'burst skipped a card');
    if(!reducedMotion) {
      assert.equal(burst.duration,430);
      assert(burst.uninterrupted,'wheel interrupted the active draw');
    }
    await wheelSettled();
    await page.waitForTimeout(100);
    assert.equal(await face.textContent(),expected,'wheel should not queue extra turns');
  }
  assert.equal(await pass.getAttribute('aria-pressed'),'true');
  assert.equal(await page.locator('.deck-draw').evaluate(el=>el.getAnimations().length),0);
  assert.equal(await page.evaluate(()=>scrollY),backScroll);
  console.log('PASS: fixed 430 ms wheel cadence, no skips or queued turns, back face retained');
  await pass.click();
  assert.equal(await pass.getAttribute('aria-pressed'),'false');
  assert.equal(await button('快捷切换账号').count(),0,'no switch action accessible from the front');
  await pass.hover();
  const scroll=await page.evaluate(()=>scrollY);
  await page.mouse.wheel(0,110);
  await page.locator('.pass-front small').filter({hasText:next}).waitFor();
  assert.equal(await serial.textContent(),next);
  await wheelSettled();
  await page.mouse.wheel(0,-110);
  await page.locator('.pass-front small').filter({hasText:featured}).waitFor();
  assert.equal(await page.evaluate(()=>scrollY),scroll);
  await button('下一张账号卡').click();
  await settled();
  const holder=page.locator('.pass-mount');
  const surface=page.locator('.card-surface');
  const bounds=await holder.boundingBox();
  const file=page.getByRole('dialog',{name:'账号详情'});
  const chip=pass.locator('.card-chip');
  const chipRect=await chip.boundingBox();
  const center={x:bounds.x+bounds.width/2,y:bounds.y+bounds.height/2};
  await page.mouse.move(chipRect.x+7,chipRect.y+5);
  await page.mouse.down();
  await page.locator('.pass-mount[data-tilting]').waitFor();
  await page.waitForTimeout(130);
  const tilt=()=>surface.evaluate(el=>getComputedStyle(el).transform);
  const left=await tilt();
  await page.mouse.move(bounds.x+bounds.width-20,bounds.y+25,{steps:6});
  await page.waitForTimeout(150);
  const right=await tilt();
  if (!await page.evaluate(()=>matchMedia('(prefers-reduced-motion: reduce)').matches)) {
    assert.notEqual(left,'none');
    assert.notEqual(left,right);
  }
  assert.deepEqual(await holder.boundingBox(),bounds);
  await page.screenshot({path:join(output,'card-tilt.png')});
  await page.mouse.up();
  await page.waitForTimeout(420);
  assert.equal(await tilt(),'none');
  assert.equal(await file.count(),0);
  assert.equal(await pass.getAttribute('aria-pressed'),'false');
  await page.mouse.move(center.x,center.y);
  await page.mouse.down();
  await page.mouse.move(300,center.y+80,{steps:10});
  assert.deepEqual(await holder.boundingBox(),bounds);
  await page.mouse.up();
  assert.equal(await file.count(),0);
  assert.equal(await pass.getAttribute('aria-pressed'),'false');
  // A wheel turn during a captured long press must disarm that press.
  await page.mouse.move(center.x,center.y);
  await page.mouse.down();
  await page.locator('.pass-mount[data-tilting]').waitFor();
  await page.mouse.wheel(0,-110);
  await serial.filter({hasText:featured}).waitFor();
  await page.mouse.up();
  await wheelSettled();
  assert.equal(await holder.getAttribute('data-tilting'),null);
  assert.equal(await pass.getAttribute('aria-pressed'),'false');
  await page.mouse.wheel(0,110);
  await serial.filter({hasText:next}).waitFor();
  await settled();
  await chip.click();
  await file.waitFor();
  assert.equal(await file.locator('.dossier-pass p').textContent(),next);
  await file.getByRole('button',{name:'关闭',exact:true}).click();
  await file.waitFor({state:'hidden'});
  assert.equal(await pass.getAttribute('aria-pressed'),'false');
  console.log('PASS: long press inclines in place, returns flat, chip opens only the current account');
  await button('账号详情').click();
  console.log('PASS: landscape card dimensions, flipping, wheel pagination, stationary drag and explicit details');
  assert.equal(await file.locator('.dossier-pass p').textContent(),next);
  await file.getByRole('button',{name:'关闭',exact:true}).click();
  await button('使用价值').click();
  const scores = await page.locator('.value-table tbody tr').evaluateAll(rows=>rows.map(row=>({
    number:row.querySelector('td strong').textContent,
    score:Number(row.querySelector('summary strong').textContent.replace(/,/g,'')),
  })));
  assert(scores.length>0);
  assert.equal(scores.find(row=>row.number===featured)?.score,Math.max(...scores.map(row=>row.score)));
  await button('仪表盘').click();
  assert.equal(await serial.textContent(),featured);
  await button('使用价值').click();
  const plus = page.getByRole('table',{name:'Plus 账号得分',exact:true});
  await plus.getByRole('row').filter({hasText:'GPT-001'}).getByText(/观察期.*剩/).waitFor();
  await plus.getByRole('row').filter({hasText:'GPT-002'}).getByText(/^\d+ 天$/).waitFor();
  const observedRow = plus.getByRole('row').filter({hasText:'GPT-001'});
  await observedRow.locator('summary').click();
  assert.equal(Number.parseFloat(await observedRow.getByText('观察期加分',{exact:true}).locator('..').locator('dd').textContent()),0);
  assert(Number.parseFloat(await observedRow.locator('summary strong').textContent()) <= 10);
  await button('账号枢纽').click();
  assert.equal(await page.getByRole('group',{name:'账号证件夹'}).count(),0);
  await page.getByLabel('分组方式',{exact:true}).selectOption('plan');
  const planHeadings = page.locator('.account-plan-heading .pill');
  assert.deepEqual(await planHeadings.allTextContents(),['Free','Go','Plus','Team','Business','Pro 100','Pro 200','Pro 500','未知']);
  assert.equal(new Set(await planHeadings.evaluateAll(labels => labels.map(label => getComputedStyle(label).backgroundColor))).size,9);
  const palettes = await page.locator('tbody tr[data-row]').evaluateAll(rows => {
    const ctx = document.createElement('canvas').getContext('2d');
    const lightness = color => {
      ctx.fillStyle = color;
      ctx.fillRect(0,0,1,1);
      const [r,g,b] = ctx.getImageData(0,0,1,1).data;
      return .213*r + .715*g + .072*b;
    };
    return rows.map(row => {
      const avatar = row.querySelector('.avatar');
      const tag = row.querySelector('.pill[class*="plan-"]');
      const avatarStyle = getComputedStyle(avatar), tagStyle = getComputedStyle(tag);
      return {
        gold: avatar.dataset.resetCards === 'true',
        shine: getComputedStyle(avatar,'::after').animationName,
        avatarBase: lightness(avatarStyle.backgroundColor),
        tagBase: lightness(tagStyle.backgroundColor),
        lines: lightness(avatarStyle.color),
        backgroundImage: avatarStyle.backgroundImage,
        width: avatar.getBoundingClientRect().width,
        text: avatar.textContent.trim(),
      };
    });
  });
  for (const {gold, shine, avatarBase, tagBase, lines, backgroundImage, width, text} of palettes) {
    if (gold) assert.equal(shine,'gold-sweep');
    else assert(tagBase-avatarBase >= 10 && tagBase-avatarBase <= 27);
    assert(lines > avatarBase && lines < 255);
    assert.equal(backgroundImage,'none');
    assert(Math.abs(width-33) < .2);
    assert.equal(text,'');
  }
  const proGroup = page.getByRole('rowgroup',{name:'Pro 200',exact:true});
  const proRows = proGroup.locator('tr[data-row]');
  const firstContour = await avatarTexture(proRows.first());
  const secondContour = await avatarTexture(proRows.nth(1));
  assert.notEqual(firstContour.shape,secondContour.shape);
  for (const {crossings} of [firstContour,secondContour]) {
    assert(Math.max(...crossings) >= 5);
    assert(new Set(crossings).size > 1);
  }
  await proRows.first().getByRole('button',{name:'查看 GPT-004 详情',exact:true}).click();
  assert.deepEqual(await avatarTexture(dialog),firstContour);
  const detailWidth = await dialog.locator('.avatar').evaluate(el => el.getBoundingClientRect().width);
  assert(Math.abs(detailWidth-52) < .2);
  await dialog.locator('.detail-identity').screenshot({path:join(output,'topographic-avatar.png')});
  await dialog.getByRole('button',{name:'关闭',exact:true}).click();
  await proRows.getByRole('button',{name:'移动 GPT-005',exact:true}).focus();
  await page.keyboard.press('ArrowUp');
  await proRows.first().getByText('本地 005',{exact:true}).waitFor();
  await proRows.first().getByRole('checkbox').check();
  const togglePro = proGroup.getByRole('button',{name:/Pro 200.*5 个账号/});
  await togglePro.click();
  assert.equal(await togglePro.getAttribute('aria-expanded'),'false');
  assert.equal(await proRows.count(),0);
  assert.equal(await page.getByText('已选 1 个账号',{exact:true}).count(),0);
  const accountList = page.getByRole('region',{name:'账号列表',exact:true});
  const selectVisible = accountList.getByRole('checkbox',{name:'选择当前列表所有账号'});
  await selectVisible.check();
  await accountList.getByText('已选 10 个账号',{exact:true}).waitFor();
  await selectVisible.uncheck();
  await screenshot('account-plan-groups.png');
  await togglePro.focus();
  await page.keyboard.press('Space');
  assert.equal(await togglePro.getAttribute('aria-expanded'),'true');
  await proRows.first().getByText('本地 005',{exact:true}).waitFor();
  assert.equal(await proRows.count(),5);
  await button('仪表盘').click();
  const plusStatus = page.locator('details.pool-plan[aria-label="Plus / Team 账号池"]');
  await plusStatus.getByText('建议扩容',{exact:true}).click();
  await plusStatus.getByText(/建议先增配 .* 个 Plus \/ Team 账号/).waitFor();
  const proStatus = page.locator('details.pool-plan[aria-label="Pro 200 账号池"]');
  await proStatus.getByText('采集中',{exact:true}).waitFor();
  assert(!/五小时|双窗口/.test(await proStatus.textContent()));
  await proStatus.locator('summary').getByText('401%',{exact:true}).waitFor();
  const resets = page.getByRole('region',{name:'额度重置预报'});
  const globalNode = resets.getByRole('button',{name:/全员重置预告/});
  await globalNode.waitFor();
  const nodes = resets.getByRole('list').getByRole('button');
  assert.equal(await nodes.count(),6);
  assert(await nodes.evaluateAll(stops => stops.every(stop => stop.getBoundingClientRect().width > 0)));
  const group = name => page.getByRole('region',{name:name+' 额度',exact:true});
  for (const name of ['Free','未知']) {
    assert.equal(await group(name).count(),0);
    assert.equal(await page.getByLabel(name+' 账号池',{exact:true}).count(),0);
    assert.equal(await resets.getByText(name,{exact:true}).count(),0);
  }
  await page.locator('.pool-counts').getByText('15',{exact:true}).waitFor();
  const plusGroup = group('Plus / Team');
  const meter = plusGroup.getByRole('meter',{name:'五小时窗额度余量'});
  await meter.waitFor();
  assert.deepEqual(await meter.evaluate(el => [el.value, el.max]),[60,300]);
  for (const [name,expected] of [['Go',100],['Pro 100 / Business',200],['Pro 200',500],['Pro 500',100]]) {
    assert.equal(await group(name).getByRole('meter',{name:'五小时窗额度余量'}).count(),0);
    assert.equal(await group(name).getByRole('meter',{name:'周窗额度余量'}).evaluate(el=>el.max),expected);
  }
  const weekMeter = plusGroup.getByRole('meter',{name:'周窗额度余量'});
  const shortCard = plusGroup.getByRole('region',{name:'五小时窗额度',exact:true});
  assert.equal(await shortCard.locator('.pool-usable strong').textContent(),'0%');
  assert.equal(await button('播放重置推演').count(),0);
  assert.match(await page.locator('.horizon-chart path[fill="url(#wave-fill)"]').getAttribute('d'),/C/);
  await globalNode.click();
  assert.equal(await globalNode.getAttribute('aria-pressed'),'true');
  assert.equal(await meter.evaluate(el => el.value),300);
  assert.equal(await weekMeter.evaluate(el => el.value),300);
  assert.equal(await shortCard.locator('.pool-usable strong').textContent(),'300%');
  await button('返回实时').click();
  assert.equal(await meter.evaluate(el => el.value),60);
  await nodes.first().click();
  assert.equal(await meter.evaluate(el => el.value),100);
  assert.equal(await weekMeter.evaluate(el => el.value),0);
  assert.equal(await shortCard.locator('.pool-usable strong').textContent(),'0%');
  await nodes.last().focus();
  await nodes.last().click();
  assert.equal(await nodes.last().getAttribute('aria-pressed'),'true');
  assert.equal(await meter.evaluate(el => el.value),300);
  assert.equal(await weekMeter.evaluate(el => el.value),300);
  assert.equal(await shortCard.locator('.pool-usable strong').textContent(),'300%');
  await screenshot('pool-reset-preview.png');
  await button('返回实时').click();
  assert.equal(await meter.evaluate(el => el.value),60);
  const rating = page.getByRole('region',{name:'Plus 大盘评级'});
  await rating.getByText(/补仓机会 · \d+ \/ 100 · 估算/).waitFor();
  const health = rating.locator('.pool-health-score');
  await health.filter({hasText:/^\d+$/}).waitFor();
  const healthValue = Number(await health.textContent());
  assert.equal(await health.getAttribute('data-tone'),healthValue >= 60 ? 'good' : healthValue >= 40 ? 'warm' : 'bad');
  assert(await health.evaluate(el => parseFloat(getComputedStyle(el).fontSize) >= 30));
  await rating.getByText('3 / 4 个账号',{exact:true}).waitFor();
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
  await heading('ChatGPT 账号簿').waitFor();
  await resetTime.getByText('预告时间已过 · 等待确认',{exact:true}).waitFor();
  await resets.getByText(/预告时间已过 · 等待确认/).waitFor();
  await button('查看价格监控').click();
  snapshot.data.scheduled_reset = null;
  await writeFile(radarCache, JSON.stringify(snapshot));
  await button('查看仪表盘大盘评级').click();
  await resetTime.getByText('已重置',{exact:true}).waitFor();
  await resetTime.getByText(/\d+ 分钟前/).waitFor();
  assert.equal(await resets.getByText('全员重置预告',{exact:true}).count(),0);
  await page.evaluate(()=>{
    // Keep this QA window on the same clock through render and meter assertions.
    const realNow=Date.now;
    Date.now=()=>realNow()+4*3600_000;
    window.dispatchEvent(new Event('focus'));
  });
  await shortCard.getByText('估算 300% · 3 个已重置',{exact:true}).waitFor();
  assert.deepEqual(await meter.evaluate(el=>[el.value,el.max]),[300,300]);
  assert.deepEqual(await weekMeter.evaluate(el=>[el.value,el.max]),[0,300]);
  assert.equal(await shortCard.locator('.pool-usable strong').textContent(),'0%');
  await screenshot('pool-after-reset.png');
  console.log('PASS: expired five-hour windows are estimated, weekly cap still applies');
  console.log('PASS: collapsible plan groups, excluded Free and unknown quotas, quota forecast, PriceAI rating and radar');
  await browser.close();
  process.exit(0);
}
if (mode === 'ranking') {
  await button('使用价值').click();
  const plus = page.getByRole('table',{name:'Plus 账号得分',exact:true}).locator('tbody tr');
  await plus.nth(1).waitFor();
  const toggle=page.locator('.ranking-layout .detailed-filters summary');
  await toggle.click();
  const filters=page.locator('.ranking-layout .detailed-filter-panel');
  assert.deepEqual(await filters.locator('.rank-group-head strong').allTextContents(),['归属','套餐']);
  const mine=filters.getByRole('checkbox',{name:'我的',exact:true});
  assert(await mine.isChecked());
  assert.equal(await filters.getByRole('checkbox',{name:'Free',exact:true}).count(),0);
  await mine.uncheck();
  await page.getByText('可评分 0 个',{exact:true}).waitFor();
  assert.equal(await plus.count(),0);
  await filters.getByRole('button',{name:'全部归属'}).click();
  await plus.nth(1).waitFor();
  await filters.getByRole('checkbox',{name:'Plus',exact:true}).uncheck();
  assert.equal(await plus.count(),0);
  await filters.getByRole('button',{name:'恢复默认'}).click();
  await screenshot('value-detailed.png');
  await page.keyboard.press('Escape');
  await filters.waitFor({state:'hidden'});
  await plus.nth(1).waitFor();
  await page.getByRole('table',{name:'Pro 200 账号得分'}).getByRole('row').filter({hasText:'GPT-004'}).getByText('GPT-004',{exact:true}).click();
  await dialog.getByText('GPT-004',{exact:true}).first().waitFor();
  await dialog.getByRole('button',{name:'关闭',exact:true}).click();
  const order = name => page.getByRole('table',{name:name + ' 账号得分',exact:true}).locator('tbody td:first-child strong').allTextContents();
  assert.deepEqual(await order('Plus'),['GPT-001','GPT-002','GPT-009']);
  await plus.first().locator('summary').click();
  await plus.first().getByText('优先消耗即将重置的短窗',{exact:true}).waitFor();
  assert.deepEqual(await order('Pro 200'),['GPT-004','GPT-003']);
  const pro = page.getByRole('table',{name:'Pro 200 账号得分',exact:true}).locator('tbody tr');
  await pro.first().getByText('优先清周额度 · 有卡可续',{exact:true}).waitFor();
  await pro.first().locator('summary').click();
  await pro.first().locator('dl').getByText('25 分',{exact:true}).waitFor();
  assert.deepEqual(await order('Pro 500'),['GPT-006','GPT-005']);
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
  assert.deepEqual(await order('Business Pro Lite'),['GPT-016']);
  assert.equal(await page.locator('.ranking-index').count(),0);
  assert.equal(await page.locator('.ranking-layout').getByText('GPT-017',{exact:true}).count(),0);
  assert.equal(await plus.first().locator('.quota-column progress').count(),2);
  assert(await page.evaluate(()=>Math.abs(document.querySelector('.ranking-tables').getBoundingClientRect().left-document.querySelector('.value-podium').getBoundingClientRect().left)<2));
  await page.locator('.value-table details[open] summary').evaluateAll(items=>items.forEach(el=>el.click()));
  await page.evaluate(()=>document.querySelector('.value-podium').scrollIntoView({block:'start'}));
  await screenshot('account-value-aligned.png');
  await page.setViewportSize({width:890,height:800});
  await screenshot('account-value-narrow.png');
  await page.setViewportSize({width:1320,height:900});
  await page.getByLabel('查找排行账号').fill('016');
  await page.locator('.value-table .quota-column .quota-line').getByText('82%',{exact:true}).waitFor();
  assert.equal(await plus.count(),0);
  await page.getByLabel('查找排行账号').fill('');
  assert.equal(await page.getByLabel('仅看有额度').count(),0);
  await page.getByLabel('查找排行账号').fill('016');
  await screenshot('account-value-single.png');
  await page.getByLabel('查找排行账号').fill('');
  assert(await button('刷新 Codex').isDisabled(),'fixture has no saved desktop authorization');
  assert.equal(await plus.getByText('最近有消耗',{exact:true}).count(),0);
  await screenshot('account-value-preview.png');
  // Let the short windows expire, then skip more than another entire window.
  await page.clock.fastForward(10 * 3600_000);
  await page.evaluate(()=>window.dispatchEvent(new Event('focus')));
  const projected=plus.filter({hasText:'GPT-009'});
  await projected.locator('.value-score .rank-estimate').waitFor();
  assert.deepEqual(await projected.locator('progress').evaluateAll(nodes=>nodes.map(n=>n.value)),[100,30]);
  assert.equal(await projected.locator('.quota-line[data-estimated]').count(),1);
  await projected.locator('summary').click();
  await projected.getByText(/预估可用 100%/).waitFor();
  await projected.locator('summary').click();
  await page.getByLabel('查找排行账号').fill('009');
  await page.getByText('含 1 个预估',{exact:true}).waitFor();
  await screenshot('account-value-estimate.png');
  await page.getByLabel('查找排行账号').fill('');
  await button('查看 GPT-001 详情').click();
  await dialog.waitFor();
  await button('关闭').click();
  await button('账号枢纽').click();
  const accountRows = page.getByRole('region',{name:'账号列表',exact:true}).locator('tbody tr[data-row]');
  await button('查看 GPT-001 详情').waitFor();
  assert.equal(await accountRows.getByText('最近有消耗',{exact:true}).count(),0);
  console.log('PASS: quota ranking, multiple card expiries, expiry priority, and no legacy consumption badges');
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
  const levels = page.locator('.offer-ladder button');
  assert.equal(await levels.count(),new Set(current.offers.filter(o=>o.available).map(o=>o.price)).size);
  await page.getByRole('checkbox',{name:'过滤自建卡网'}).check();
  assert.equal(await levels.count(),new Set(current.offers.filter(o=>o.available && !o.selfHosted).map(o=>o.price)).size);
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
if (mode === 'empty' || mode === 'store') {
  if (mode === 'store') {
    await localStatus.click();
    await page.locator('.local-login-status').getByText('未登录 ChatGPT',{exact:true}).waitFor({timeout:25000});
    assert.match(await readFile(join(data,'codex-path.txt'),'utf8'),/WindowsApps.*OpenAI\.Codex.*codex\.exe$/i);
    console.log('PASS: rediscovered the packaged CLI without PATH or a valid saved executable, using isolated CODEX_HOME');
  }
  await button('用量统计').click();
  await page.getByText(/已扫描 3 个会话日志/).waitFor();
  assert.equal(await button('接入默认 Codex 日志').count(),0);
  assert.equal(await card('Token 消耗').textContent(),'3,740');
  assert.equal(await logs.count(),3);
  assert.equal(await logs.filter({hasText:'未归属'}).count(),3);
  await button('日志设置').first().click();
  const historyDisabled=()=>page.evaluate(async()=>{
    const invoke=window.__TAURI_INTERNALS__.invoke;
    const {vaultGeneration:generation}=await invoke('snapshot');
    return (await invoke('read_history',{generation,includeLogs:true})).warnings.some(w=>w.includes('默认 Codex 日志已停用'));
  });
  await page.getByRole('button',{name:/移除日志来源/}).click();
  await button('完成').click();
  await page.getByText(/已扫描 0 个会话日志/).waitFor();
  assert.equal(await logs.count(),3);
  assert.equal(await card('Token 消耗').textContent(),'3,740');
  assert(await historyDisabled());
  await button('接入默认 Codex 日志').click();
  await page.getByText(/已扫描 3 个会话日志/).waitFor();
  assert.equal(await historyDisabled(),false);
  console.log('PASS: reconnecting default logs also re-enables history');
  assert.equal(await card('Token 消耗').textContent(),'3,740');
  await button('全部').click();
  await card('Token 消耗').filter({hasText:'4,400,003,840'}).waitFor();
  assert.equal(await card('请求数').textContent(),'22,004');
  const packed = join(localHome,'sessions','rollout-older.jsonl.zst');
  await rename(packed, packed+'.offline');
  await button('刷新用量').click();
  await page.getByText(/已扫描 2 个会话日志/).waitFor();
  assert.equal(await card('Token 消耗').textContent(),'4,400,003,840');
  await rename(packed+'.offline',packed);
  await button('刷新用量').click();
  await page.getByText(/已扫描 3 个会话日志/).waitFor();
  assert.equal(await card('请求数').textContent(),'22,004');
  console.log('PASS: ledger retains compressed and archived usage through opt-out, log loss and restoration without duplicates');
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
const accountRows = page.getByRole('region',{name:'账号列表',exact:true}).locator('tbody tr[data-row]');
const accountRow = email => accountRows.filter({hasText:email});
const accountLayout = page.getByRole('group',{name:'账号布局'});
const asCards = accountLayout.getByRole('button',{name:'卡片视图'});
const asTable = accountLayout.getByRole('button',{name:'表格视图'});
const recordIds = () => accountRows.evaluateAll(rows => rows.map(row => row.dataset.row));
assert.equal(await asCards.getAttribute('aria-pressed'),'true');
await accountRows.first().waitFor();
const initialIds = await recordIds();
const ownerGrouping = page.locator('select.group-control, .group-control select').first();
const previousGrouping = await ownerGrouping.inputValue();
await ownerGrouping.selectOption('owner');
await page.locator('tbody[data-owner-group]').first().waitFor();
const groupButtons = page.locator('.account-plan-toggle');
assert(await page.locator('.account-owner-toggle').count()>0);
assert.equal(await groupButtons.count(), 0);
await screenshot('owner-cards.png');
assert.deepEqual((await recordIds()).sort(), [...initialIds].sort());
await asTable.click();
assert(await groupButtons.count() > 0);
await screenshot('owner-table.png');
await asCards.click();
assert.equal(await groupButtons.count(), 0);
await ownerGrouping.selectOption(previousGrouping);
console.log('PASS: both owner layouts preserve accounts and only tables expose plan subgroups');
await asTable.click();
assert.equal(await accountRows.first().evaluate(row => getComputedStyle(row).display),'table-row');
assert.deepEqual(await recordIds(),initialIds);
await asCards.click();
assert.equal(await accountRows.first().evaluate(row => getComputedStyle(row).display),'grid');
assert.deepEqual(await recordIds(),initialIds);
assert.equal(await accountSearch.inputValue(),'');
for (const name of ['套餐','状态']) assert.equal(await quickFilter(name).inputValue(),'');
await detailedPanel.waitFor({state:'hidden'});
await panelToggle.click();
assert(await statusChoice('可用').isChecked());
assert(await statusChoice('待核验').isChecked());
assert(!await statusChoice('不可用').isChecked());
for (const status of ['需重新登录','额度用尽','工作区受限']) assert(await statusChoice(status).isChecked());
assert(await detailChoice('标签','筛选测试').isChecked());
assert(!await detailChoice('标签','无标签').isChecked());
assert(!await detailChoice('Codex 授权','未授权').isChecked());
await resetDetailed.click();
await page.keyboard.press('Escape');
await detailedPanel.waitFor({state:'hidden'});
await page.getByText('Codex 可用',{exact:true}).first().waitFor();
await page.locator('tbody tr').filter({hasText:'atlas@example.com'}).getByText('Codex 可用',{exact:true}).waitFor();
const atlasRow = accountRow('atlas@example.com');
const marked = page.locator('tr[data-row][data-local-login=true]');
await accountRow('mira@example.com').getByText('需重新登录',{exact:true}).first().waitFor();
const rejectedProfile = await page.evaluate(async () =>
  (await window.__TAURI_INTERNALS__.invoke('snapshot')).accounts.find(row=>row.email==='mira@example.com').linkProfile);
await page.evaluate(()=>{window.dispatchEvent(new Event('focus')); document.dispatchEvent(new Event('visibilitychange'));});
await button('刷新 Codex').click();
await page.getByText(/1 个账号需重新登录/).waitFor();
assert.equal(await readFile(join(data,'codex',rejectedProfile,'rejected-checks.txt'),'utf8'),'x');
await marked.filter({hasText:'atlas@example.com'}).waitFor();
assert.equal(await readFile(join(localHome,'local-launches.txt'),'utf8'),'x');
console.log('PASS: rejected identity stops before quota, bulk refresh skips it, only click starts local Codex');
assert.equal(await marked.count(),1);
const cardBackground = row => row.evaluate(el => getComputedStyle(el).backgroundImage);
const lumenRow = accountRow('lumen@example.com');
await page.mouse.move(1,1);
const loginFill = await cardBackground(atlasRow);
assert.match(loginFill,/224, 246, 238|20, 47, 48/);
assert.notEqual(loginFill,await cardBackground(lumenRow));
assert.equal(await atlasRow.evaluate(el=>getComputedStyle(el).outlineStyle),'none');
await atlasRow.hover();
assert.notEqual(await cardBackground(atlasRow),loginFill);
await atlasRow.getByRole('checkbox').check();
await atlasRow.getByRole('checkbox').uncheck();
await asTable.click();
await marked.filter({hasText:'atlas@example.com'}).waitFor();
const pinnedLabels=atlasRow.locator('.account-labels');
assert.equal(await pinnedLabels.locator(':scope > :first-child').textContent(),'本地 001');
assert.equal(await pinnedLabels.locator(':scope > :nth-child(2)').textContent(),'本机登录');
assert(!/指纹/.test(await pinnedLabels.innerText()));
assert.equal(await atlasRow.locator('.fingerprint-column').count(),1);
assert.notEqual(await atlasRow.locator('td').first().evaluate(el=>getComputedStyle(el).backgroundColor),
  await lumenRow.locator('td').first().evaluate(el=>getComputedStyle(el).backgroundColor));
await atlasRow.scrollIntoViewIfNeeded();
await page.locator('.toast').waitFor({state:'hidden'});
await screenshot('local-login-table.png');
await asCards.click();
async function changeLocalLogin(login, label) {
  await writeFile(localLoginFile,JSON.stringify(login));
  await localStatus.click();
  await localStatus.getByText(label,{exact:true}).waitFor();
}
const atlasLogin = JSON.parse(await readFile(localLoginFile,'utf8'));
await changeLocalLogin({email:'lumen@example.com'},'lumen@example.com');
assert.equal(await marked.count(),0);
await changeLocalLogin({email:'lumen@example.com',userId:'user_fixture_1',limits:{planType:'plus',
  primary:{usedPercent:100,windowDurationMins:300,resetsAt:Math.floor(Date.now()/1000)+3600}}},'GPT-002');
await marked.filter({hasText:'lumen@example.com'}).waitFor();
await page.mouse.move(1,1);
assert.equal(await cardBackground(lumenRow),loginFill);
assert.notEqual(await cardBackground(atlasRow),loginFill);
assert.equal(await marked.count(),1);
await changeLocalLogin({email:'atlas@example.com',userId:'different_user'},'atlas@example.com');
assert.equal(await marked.count(),0);
await changeLocalLogin({email:'outside@example.com'},'outside@example.com');
assert.equal(await marked.count(),0);
await changeLocalLogin(null,'未登录 ChatGPT');
assert.equal(await marked.count(),0);
await changeLocalLogin({...atlasLogin,email:'atlas@example.com'},'GPT-001');
await marked.filter({hasText:'atlas@example.com'}).waitFor();
await screenshot('local-login.png');
console.log('PASS: local login highlight follows the default profile, rejects conflicting identities and clears on sign-out');
await atlasRow.getByRole('button',{name:/atlas@example\.com/}).click();
const receipt = page.getByRole('dialog',{name:'账号用量收据',exact:true});
const receiptFront = receipt.locator('.receipt-front');
const receiptPreview = receipt.locator('.receipt-preview');
const receiptAccount = (email) => receipt.getByRole('heading',{name:email,exact:true});
await receiptAccount('atlas@example.com').waitFor();
// The second request also appears in a mixed log and cannot be attributed to Atlas.
await receiptFront.getByText('1,200',{exact:true}).waitFor();
assert.equal(await receiptFront.locator('.receipt-value strong').textContent(),'$0.0053');
await receiptFront.getByText(/\$\d+\.\d+/).waitFor();
assert.equal(await receiptFront.getByText('10%',{exact:true}).count(),2);
assert.equal(await dialog.isVisible(),false);
assert.equal(await receipt.getByRole('button').count(),1);
const shareReceipt = receipt.getByRole('button',{name:'复制收据图片',exact:true});
assert.equal(await shareReceipt.locator('svg[fill="currentColor"] path').count(),1);
if (!skipClipboard) {
await shareReceipt.click();
const shareStatus = receipt.locator('.receipt-share-status');
await shareStatus.waitFor();
assert.equal(await shareStatus.textContent(),'已复制卡片',await shareStatus.getAttribute('data-hint'));
assert(await receipt.isVisible());
const readClipboardPng = `
$ProgressPreference = 'SilentlyContinue'
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$image = [Windows.Forms.Clipboard]::GetData('PNG')
if ($image -isnot [IO.MemoryStream]) { throw 'Windows clipboard is missing a PNG image.' }
[Console]::Write([Convert]::ToBase64String($image.ToArray()))
`;
const pngData = execFileSync('powershell.exe',['-NoProfile','-OutputFormat','Text','-Sta','-EncodedCommand',Buffer.from(readClipboardPng,'utf16le').toString('base64')],
  {encoding:'utf8',windowsHide:true,timeout:5000}).trim();
const pngBytes = Buffer.from(pngData,'base64');
assert.equal(pngBytes.subarray(0,8).toString('hex'),'89504e470d0a1a0a');
const png = await page.evaluate(async base64 => {
  const blob = new Blob([Uint8Array.from(atob(base64),char => char.charCodeAt(0))],{type:'image/png'});
  const bitmap = await createImageBitmap(blob);
  const canvas = document.createElement('canvas');
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  const context = canvas.getContext('2d');
  context.drawImage(bitmap,0,0);
  const body = context.getImageData(bitmap.width / 2,35,1,1).data;
  const corner = context.getImageData(0,0,1,1).data;
  return {width: bitmap.width, height: bitmap.height, body: body[3], corner: corner[3]};
},pngData);
assert(png && png.width === 656 && png.height === 784 && png.body === 255 && png.corner === 0);
await writeFile(join(output,'account-receipt-shared.png'),pngBytes);
}
assert.equal(await receipt.locator('.receipt-back').count(),4);
const receiptBack = await receiptPreview.elementHandle();
assert.equal(await receiptPreview.locator('h2').textContent(),'lumen@example.com');
const outgoingPaper = await receipt.locator('.receipt-front .receipt-outline').elementHandle();
const frontFill = await outgoingPaper.evaluate(el => getComputedStyle(el).fill);
const receiptClips = await page.evaluate(() => ({
  resting: {x: innerWidth / 2 - 250, y: innerHeight / 2 - 248, width: 500, height: 542},
  switching: {x: innerWidth / 2 - 325, y: innerHeight / 2 - 290, width: 650, height: 580},
}));
await page.screenshot({path:join(output,'account-receipt.png'),clip:receiptClips.resting,animations:'disabled'});
assert.equal(await receipt.locator('.receipt-scan').count(),0);
assert(await receiptFront.evaluate(el => {
  const {left, top, width, height} = el.getBoundingClientRect();
  return getComputedStyle(el).transform === 'none'
    && Math.abs(left + width / 2 - innerWidth / 2) < 1
    && Math.abs(top + height / 2 - innerHeight / 2) < 1;
}));
assert(await receipt.evaluate(el => {
  const front = el.querySelector('.receipt-front').getBoundingClientRect();
  const backs = [...el.querySelectorAll('.receipt-back')].map(card => card.getBoundingClientRect());
  const leftEdge = document.elementFromPoint(front.left - 5,front.top + 58);
  const rightEdge = document.elementFromPoint(front.right + 5,front.top + 58);
  return leftEdge?.closest('.receipt-preview') && rightEdge?.closest('.receipt-back') && backs.every(card => card.left >= front.left - 28 && card.right <= front.right + 28
    && card.top >= front.top - 10 && card.bottom <= front.bottom + 30);
}));
await receiptFront.hover();
await page.mouse.wheel(0,-110);
await receiptAccount('lumen@example.com').waitFor();
assert(await receiptBack.evaluate(el => el.classList.contains('receipt-entering')));
assert.equal(await receipt.locator('.receipt-leaving h2').textContent(),'atlas@example.com');
assert.equal(await receipt.locator('.receipt-entering').evaluate(el => el.getAnimations()[0].effect.getTiming().duration),540);
const middleFill = await outgoingPaper.evaluate(el => {
  const transition = el.getAnimations().find(animation => animation.animationName === 'receipt-paper-tone');
  transition.pause();
  transition.currentTime = 260;
  return getComputedStyle(el).fill;
});
assert.notEqual(middleFill,frontFill);
await receipt.evaluate(el => {
  for (const sheet of el.querySelectorAll('.receipt-entering,.receipt-leaving')) {
    const [animation] = sheet.getAnimations();
    animation.pause();
    animation.currentTime = 225;
  }
});
await page.screenshot({path:join(output,'account-receipt-switch.png'),clip:receiptClips.switching});
await receipt.evaluate(el => {
  for (const sheet of el.querySelectorAll('.receipt-entering,.receipt-leaving')) sheet.getAnimations()[0].play();
});
await outgoingPaper.evaluate(el => el.getAnimations().find(animation => animation.animationName === 'receipt-paper-tone').play());
await receipt.locator('.receipt-entering').waitFor({state:'detached'});
assert.notEqual(await outgoingPaper.evaluate(el => getComputedStyle(el).fill),middleFill);
assert.equal(await receiptPreview.locator('h2').textContent(),'atlas@example.com');
await receiptPreview.getByText('1,200',{exact:true}).waitFor();
await receiptFront.getByText('暂无可确认归属的消费记录',{exact:false}).waitFor();
await page.keyboard.press('ArrowDown');
await receiptAccount('atlas@example.com').waitFor();
await receipt.locator('.receipt-entering').waitFor({state:'detached'});
const receiptStage = receipt.locator('.receipt-stage');
await receiptStage.evaluate(el => {
  el.addEventListener('animationstart',event => {
    if (event.animationName === 'receipt-close') el.getAnimations().find(animation => animation.animationName === 'receipt-close').pause();
  });
});
await receiptAccount('atlas@example.com').click();
await page.waitForFunction(() => document.querySelector('.receipt-stage')?.getAnimations()
  .some(animation => animation.animationName === 'receipt-close' && animation.playState === 'paused'));
await receipt.locator('.receipt-stage').evaluate(el => {
  const motion = el.getAnimations().find(animation => animation.animationName === 'receipt-close');
  motion.currentTime = motion.effect.getTiming().duration / 2;
});
assert(await receiptStage.evaluate(el => {
  const opacity = Number(getComputedStyle(el).opacity);
  return el.closest('dialog').open && opacity > 0 && opacity < 1;
}));
await receiptStage.evaluate(el => el.getAnimations().find(animation => animation.animationName === 'receipt-close').play());
await receipt.waitFor({state:'hidden'});
await atlasRow.locator('.detail-col button').click();
await dialog.waitFor();
await dialog.getByRole('button',{name:'关闭',exact:true}).click();
await atlasRow.getByRole('button',{name:/atlas@example\.com/}).click();
await receipt.waitFor();
await page.keyboard.press('Escape');
await receipt.waitFor({state:'hidden'});
await page.evaluate(() => {
  const fetch = window.fetch.bind(window);
  let release;
  const paused = new Promise(resolve => { release = resolve; });
  window.releaseReceiptTest = () => { window.fetch = fetch; release(); };
  window.fetch = async (url, options) => {
    if (url === 'http://ipc.localhost/account_usage_totals') await paused;
    return fetch(url, options);
  };
});
await atlasRow.locator('.avatar').click();
await receipt.waitFor();
await receipt.getByText('1,200',{exact:true}).waitFor();
await receipt.getByText(/\$\d+\.\d+/).waitFor();
await page.evaluate(() => window.releaseReceiptTest());
await receipt.click({position:{x:20,y:20}});
await receipt.waitFor({state:'hidden'});
await accountSearch.fill('atlas@example.com');
await atlasRow.locator('.avatar').click();
await receipt.waitFor();
assert.equal(await receiptPreview.count(),0);
assert.equal(await receiptFront.evaluate(el => getComputedStyle(el).transform),'none');
await page.keyboard.press('Escape');
await receipt.waitFor({state:'hidden'});
await accountSearch.clear();
const warning = page.locator('tbody tr').filter({hasText:'poppy@example.com'}).getByText('额度不足',{exact:true});
await warning.waitFor();
assert(await warning.evaluate(el => el.classList.contains('tone-warm')));
assert.equal(await accountRow('poppy@example.com').locator('.avatar').evaluate(el => getComputedStyle(el).borderTopWidth),'0px');
assert.equal(await page.getByRole('navigation').getByRole('button',{name:/^待复核/}).count(),0);
for (const [email,label] of [['poppy@example.com','确认可用'],['mira@example.com','确认可用'],['haven@example.com','标记不可用']]){
  await accountRow(email).locator('input[type=checkbox]').check();
  await button(label).click();
  await accountRow(email).locator('input[type=checkbox]:not(:checked)').waitFor();
}
const needsLogin = accountRow('mira@example.com');
const exhausted = accountRow('lumen@example.com');
const manuallyUnavailable = accountRow('haven@example.com');
await accountRow('poppy@example.com').getByText('额度不足',{exact:true}).waitFor();
assert.equal(await needsLogin.locator('[data-hint-heading="账号状态"][data-hint-rows*="Codex 核验状态"]').textContent(),'需重新登录');
assert.equal(await exhausted.locator('[data-hint-heading="账号状态"][data-hint-rows*="Codex 核验状态"]').textContent(),'额度用尽');
assert.equal(await exhausted.locator('.avatar').evaluate(el => getComputedStyle(el).borderTopWidth),'0px');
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
await reset.screenshot({path:join(output,'reset-ticket.png'),animations:'disabled'});
const [pinned] = await Promise.all([
  page.context().waitForEvent('page'), dialog.getByRole('button',{name:'置顶登录凭据',exact:true}).click(),
]);
await pinned.getByRole('heading',{name:'置顶登录凭据',exact:true}).waitFor();
await pinned.getByText('atlas@example.com',{exact:true}).waitFor();
await pinned.getByText('mock-login-password',{exact:true}).waitFor();
await pinned.getByText(/^\d{6}$/).waitFor();
const firstCodeExpiry = await pinned.locator('.code-clock').getAttribute('data-hint');
assert.match(firstCodeExpiry,/秒后更新$/);
await pinned.waitForFunction(first=>document.querySelector('.code-clock')?.dataset.hint!==first,firstCodeExpiry);
await pinned.screenshot({path:join(output,'pinned-credentials.png')});
const pinnedLayout = await pinned.evaluate(() => ({height:innerHeight, content:document.documentElement.scrollHeight, inner:document.querySelector('main').getBoundingClientRect().height}));
assert(pinnedLayout.content <= pinnedLayout.height, JSON.stringify(pinnedLayout));
checkTopmost(true,'置顶登录凭据');
checkTopmost(false);
for (const target of skipClipboard ? [] : ['邮箱','密码','2FA 验证码']) {
  await pinned.getByRole('button',{name:'复制'+target,exact:true}).click();
  await pinned.getByRole('status').filter({hasText:'已复制'+target}).waitFor();
}
const credentialSection = dialog.locator('.detail-section').filter({has:page.getByRole('heading',{name:'登录凭据',exact:true})});
const connectionSection = dialog.locator('.detail-section').filter({has:page.getByRole('heading',{name:'Codex 授权',exact:true})});
await connectionSection.locator('.cli-options summary').click();
assert(await connectionSection.getByRole('button',{name:'自动连接 Codex CLI',exact:true}).isEnabled());
await credentialSection.getByRole('button',{name:'管理本机授权',exact:true}).click();
const switchConfirm = page.getByRole('dialog',{name:'自动切换 Codex 账号'});
await switchConfirm.getByText('atlas@example.com',{exact:true}).waitFor();
await switchConfirm.getByText(/无痕窗口/).waitFor();
await switchConfirm.getByText('高级选项',{exact:true}).click();
await switchConfirm.getByText('独立实例',{exact:true}).waitFor();
assert(await switchConfirm.getByRole('button',{name:'授权 Codex'}).isEnabled());
assert(await switchConfirm.getByRole('button',{name:'退出并自动登录',exact:true}).isDisabled());
await switchConfirm.getByRole('checkbox',{name:/我已确认/}).check();
assert(await switchConfirm.getByRole('button',{name:'退出并自动登录',exact:true}).isEnabled());
await switchConfirm.getByRole('button',{name:'取消',exact:true}).click();
await dialog.waitFor();
await button('关闭').click();
assert(!pinned.isClosed());
await Promise.all([pinned.waitForEvent('close'), button('锁定账号库').click()]);
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await heading('ChatGPT 账号簿').waitFor();
await button('账号枢纽').click();
for (const id of ['GPT-002','GPT-003','GPT-005']) {
  await button('查看 '+id+' 详情').click();
  await dialog.waitFor();
  assert.equal(await reset.count(),0);
  await connectionSection.locator('.cli-options summary').click();
  // Passwordless accounts can complete browser authorization. Unavailable accounts stay blocked.
  assert.equal(await credentialSection.getByRole('button',{name:'授权 Codex',exact:true}).isDisabled(),id==='GPT-005');
  assert(await connectionSection.getByRole('button',{name:'自动连接 Codex CLI',exact:true}).isDisabled());
  await button('关闭').click();
}
await button('使用价值').click();
const atlasRank = page.getByRole('region',{name:'Pro 200 使用价值排行'}).getByText('atlas@example.com',{exact:true});
await atlasRank.waitFor();
await button('查看 GPT-001 详情').click();
const atlasTexture = await avatarTexture(dialog);
assert.equal(await dialog.locator('.avatar.plan-pro200').evaluate(el => getComputedStyle(el).borderTopWidth),'0px');
const atlasState = () => page.evaluate(async () =>
  (await window.__TAURI_INTERNALS__.invoke('snapshot')).accounts.find(row=>row.email==='atlas@example.com'));
await button('冻结账号').click();
const freezeMode = page.getByLabel('冻结期限',{exact:true});
assert.equal(await freezeMode.inputValue(),'manual');
await freezeMode.selectOption('timed');
await button('5 小时').click();
await button('确认冻结').click();
await dialog.getByText('冻结中',{exact:true}).waitFor();
await connectionSection.locator('.cli-options summary').click();
await connectionSection.getByRole('button',{name:'连接 Codex',exact:true}).waitFor();
assert(await credentialSection.getByRole('button',{name:/^(授权 Codex|打开 Codex|一键切换)$/}).isDisabled());
assert.equal((await avatarTexture(dialog)).shape,atlasTexture.shape);
assert(await connectionSection.getByRole('button',{name:'自动连接 Codex CLI',exact:true}).isDisabled());
assert(await connectionSection.getByRole('button',{name:'连接 Codex',exact:true}).isDisabled());
assert.equal(await connectionSection.getByRole('button',{name:'刷新',exact:true}).count(),0);
assert.equal(await connectionSection.getByRole('progressbar').count(),0);
assert.equal(await reset.count(),0);
await button('关闭').click();
assert.equal(await page.getByText('atlas@example.com',{exact:true}).count(),0);
await button('仪表盘').click();
assert.equal(await page.getByLabel('Pro 200 账号池',{exact:true}).count(),0);
await button('账号枢纽').click();
const unavailableAtlas = page.locator('tbody tr').filter({hasText:'atlas@example.com'});
await unavailableAtlas.locator('.avatar-unavailable').waitFor();
const visibleStatusEdge = row => row.evaluate(async el=>{
  const card = el.closest('.table-scroller').dataset.cards==='true';
  const edge = card ? el : el.cells[0];
  // Wait for the border transition after changing account availability.
  await Promise.allSettled(edge.getAnimations().map(animation=>animation.finished));
  return card ? getComputedStyle(edge).borderLeftColor : getComputedStyle(edge).boxShadow;
});
assert.equal(await unavailableAtlas.getAttribute('data-availability'),'frozen');
assert.match(await visibleStatusEdge(unavailableAtlas),/rgb\(221, 162, 38\)/);
const atlasFrozen = await atlasState();
assert.equal(atlasFrozen.plan,'pro200');
assert(!atlasFrozen.linkProfile);
assert(Math.abs(atlasFrozen.freezeUntil-Date.now()/1000-5*3600)<120);
const advanceReminderClock = delta => page.evaluate(offset=>{
  window.qaRealNow ??= Date.now;
  Date.now=offset ? ()=>window.qaRealNow()+offset : window.qaRealNow;
  window.dispatchEvent(new Event('focus'));
},delta);
await advanceReminderClock(6*3600_000);
await button('冻结到期 · 1').click();
await page.getByRole('dialog',{name:'冻结到期提醒'}).getByRole('button',{name:/GPT-001/}).click();
await dialog.getByText('冻结中',{exact:true}).waitFor();
assert.equal((await atlasState()).availability,'frozen');
await advanceReminderClock(0);
await button('调整冻结时间').click();
await freezeMode.selectOption('manual');
await button('保存时间').click();
await dialog.getByText('不设期限，需手动解除',{exact:true}).waitFor();
assert(!(await atlasState()).freezeUntil);
await button('关闭').click();
assert.equal(await unavailableAtlas.locator('.avatar').evaluate(el => getComputedStyle(el).getPropertyValue('--plan-fill').trim()),'#e5e5e5');
assert.equal(await unavailableAtlas.locator('.avatar').evaluate(el => getComputedStyle(el).borderTopWidth),'0px');
assert.equal(await unavailableAtlas.getByRole('progressbar').count(),0);
await button('查看 GPT-001 详情').click();
await button('解除冻结').click();
assert.equal(await reset.count(),0);
await connectionSection.locator('.cli-options summary').click();
// The verified CLI plan survives disconnect, even before desktop verification.
await dialog.locator('.avatar.plan-pro200').waitFor();
assert.equal((await atlasState()).plan,'pro200');
assert.equal((await avatarTexture(dialog)).shape,atlasTexture.shape);
assert(await connectionSection.getByRole('button',{name:'连接 Codex',exact:true}).isEnabled());
await button('关闭').click();
await changeLocalLogin(atlasLogin,'GPT-001');
await atlasRow.locator('.avatar.plan-pro200').waitFor();
await button('查看 GPT-001 详情').click();
await dialog.getByText('本机登录中',{exact:true}).waitFor();
const refreshLocal=dialog.getByRole('button',{name:'刷新本机额度',exact:true});
const differentQuota=structuredClone(atlasLogin);
differentQuota.limits.primary.usedPercent=37;
await writeFile(localLoginFile,JSON.stringify(differentQuota));
await refreshLocal.click();
await localStatus.getByText('GPT-001',{exact:true}).waitFor();
assert.equal((await atlasState()).observed.quota.windows[0].usedPercent,37);
// If Codex changed accounts between render and click, do not refresh either row.
await writeFile(localLoginFile,JSON.stringify({...atlasLogin,email:'lumen@example.com',userId:'user_fixture_1'}));
await refreshLocal.click();
await localStatus.getByText('登录已变化，请重新检测',{exact:true}).waitFor();
assert.equal((await atlasState()).observed.quota.windows[0].usedPercent,37);
assert.equal(await refreshLocal.count(),0);
await button('关闭').click();
await changeLocalLogin(null,'未登录 ChatGPT');
await button('查看 GPT-001 详情').click();
await dialog.locator('.connection-panel').getByText('未连接',{exact:true}).waitFor();
assert.equal(await dialog.getByRole('button',{name:'刷新本机额度'}).count(),0);
assert((await atlasState()).observed?.onlineVerifiedAt);
await button('关闭').click();
await changeLocalLogin(atlasLogin,'GPT-001');
console.log('PASS: desktop-only manual refresh, sign-out clears connection, historical quota retained');
console.log('PASS: freeze reminders require manual release, CLI stays disconnected and the verified plan persists');
await button('使用价值').click();
await atlasRank.waitFor();
await button('账号枢纽').click();

await button('查看 GPT-001 详情').click();
const editAction = button('编辑账号');
await editAction.waitFor();
await page.mouse.move(0,0);
const editBounds = await editAction.boundingBox();
await page.mouse.move(editBounds.x + editBounds.width/2, editBounds.y + editBounds.height - 0.5);
const hoveredBounds = await editAction.boundingBox();
assert(Math.abs(hoveredBounds.y-editBounds.y)<0.25,'hover must keep the edit action in place');
await editAction.click();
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
await dialog.getByText('2028-03-02 （估算）',{exact:true}).waitFor();
const nativePill = page.locator('tbody tr').filter({hasText:'atlas@example.com'}).getByText('原生',{exact:true});
await nativePill.waitFor();
assert(await nativePill.evaluate(el => el.classList.contains('tone-blue')));
await page.locator('tbody tr').filter({hasText:'lumen@example.com'}).getByText('未改绑',{exact:true}).waitFor();

await button('关闭').click();
await button('关闭提示').click();
await button('设置').click();
await heading('设置').waitFor();
const refreshMode = page.getByRole('combobox',{name:'Codex 自动刷新'});
assert.deepEqual(await refreshMode.locator('option').allTextContents(),['每 5 分钟','每 10 分钟','关闭']);
assert.equal(await refreshMode.inputValue(),'5'); // The 2.1.0 fixture encoded smart mode as zero.
const saveRefreshMode = async minutes => {
  await refreshMode.selectOption(String(minutes));
  await button('保存设置').click();
  await page.waitForFunction(async expected =>
    (await window.__TAURI_INTERNALS__.invoke('snapshot')).settings.autoRefreshMinutes === expected, minutes);
};
await refreshMode.selectOption('10');
await page.getByRole('combobox',{name:'登录浏览器'}).selectOption('edge');
await button('放弃更改').click();
assert.equal(await refreshMode.inputValue(),'5');
assert.equal(await page.getByRole('combobox',{name:'登录浏览器'}).inputValue(),'system');
await saveRefreshMode(10);
await saveRefreshMode(0);
await button('账号枢纽').click();
const automaticCalls = await page.evaluate(() => {
  const fetch = window.fetch;
  const now = Date.now;
  let calls = 0;
  try {
    Date.now = () => now() + 3600_000;
    window.fetch = (url, init) => {
      if (String(url).endsWith('/refresh_accounts')) calls++;
      return fetch.call(window, url, init);
    };
    window.dispatchEvent(new Event('focus'));
    window.dispatchEvent(new Event('online'));
    document.dispatchEvent(new Event('visibilitychange'));
    return calls;
  } finally {
    window.fetch = fetch;
    Date.now = now;
  }
});
assert.equal(automaticCalls,0);
await button('刷新 Codex').click();
await page.getByText(/1 个账号需重新登录/).waitFor();
await button('设置').click();
assert.equal(await refreshMode.inputValue(),'0');
await saveRefreshMode(5);
console.log('PASS: legacy smart refresh, 5/10/off options, and manual refresh while off');
const loginBrowser = page.getByRole('combobox',{name:'登录浏览器'});
assert.equal(await loginBrowser.inputValue(), 'system');
await loginBrowser.selectOption('brave');
await button('保存设置').click();
await button('保存设置').waitFor({state:'detached'});
assert.equal(await page.evaluate(async () => (await window.__TAURI_INTERNALS__.invoke('snapshot')).settings.browser), 'brave');
await loginBrowser.selectOption('system');
await button('保存设置').click();
await button('保存设置').waitFor({state:'detached'});
const windowSettings = page.getByRole('region',{name:'外观与窗口'});
const themeSelect = windowSettings.getByRole('combobox',{name:'界面主题'});
assert.equal(await themeSelect.inputValue(),'fluent');
await button('预览夜间').click();
await page.waitForFunction(()=>getComputedStyle(document.documentElement).colorScheme==='dark');
assert.equal(await themeSelect.inputValue(),'night');
assert.equal(await page.evaluate(()=>localStorage.getItem('account-desk.theme')),'night');
await screenshot('night-settings.png');
await themeSelect.selectOption('green');
await page.waitForFunction(()=>document.documentElement.dataset.theme==='green');
assert.equal(await themeSelect.evaluate(el=>getComputedStyle(el).colorScheme),'light');
assert.equal(await button('预览玉石绿').getAttribute('aria-pressed'),'true');
await themeSelect.selectOption('night');
await page.waitForFunction(()=>document.documentElement.dataset.theme==='night');
await button('预览极光蓝').click();
await page.waitForFunction(()=>document.documentElement.dataset.theme==='fluent');
assert.equal(await themeSelect.evaluate(el=>getComputedStyle(el).colorScheme),'light');
assert.equal(await themeSelect.inputValue(),'fluent');
console.log('PASS: night theme, local preference, swatches and switching back to both light themes');
await windowSettings.getByRole('combobox',{name:'关闭窗口时'}).waitFor();
assert.equal(await windowSettings.getByRole('switch',{name:/开机自启动/}).count(),1);
const backupSettings = page.getByRole('region',{name:'加密备份'});
await backupSettings.getByRole('button',{name:'导出备份'}).waitFor();
await backupSettings.getByText('共 5 个账号',{exact:true}).waitFor();
await backupSettings.getByText('可用 4 · 不可用 1 · 待核验 0',{exact:true}).waitFor();
const startup = page.getByRole('switch',{name:/开机自启动/});
const appearance = page.getByRole('combobox',{name:'界面主题',exact:true});
assert.equal(await appearance.inputValue(),'fluent');
const backdrop = () => page.locator('html').evaluate(el => getComputedStyle(el).backgroundColor);
assert.equal(await backdrop(),'rgb(250, 251, 253)');
await appearance.selectOption('green');
assert.equal(await backdrop(),'rgb(248, 251, 250)');
await appearance.selectOption('fluent');
assert.equal(await backdrop(),'rgb(250, 251, 253)');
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
assert(await page.evaluate(() => getComputedStyle(document.documentElement).scrollbarWidth === 'none' &&
  document.documentElement.scrollHeight > innerHeight));
await page.evaluate(() => scrollTo(0,0));
await page.mouse.move(700,440);
await page.mouse.wheel(0,420);
await page.waitForFunction(() => scrollY > 0);
await page.evaluate(() => scrollTo(0,0));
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
const flow = page.getByRole('group',{name:'Token 流向'});
const counters = await flow.locator('.flow-inputs small').allTextContents();
const tokens = counters.map(count => Number(count.replaceAll(',',''))).reduce((a,b)=>a+b,0);
assert.equal(tokens,3320);
await flow.getByRole('button',{name:/缓存读取/}).click();
assert.equal(await page.locator('.token-readout strong').textContent(),counters[1]);
await flow.getByRole('button',{name:'显示 Token 总量'}).click();
assert.equal(await page.locator('.token-readout strong').textContent(),'3,320');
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
const mix = page.getByRole('region',{name:'模型 Token 构成'});
await mix.locator('.mix-ribbon button').first().click();
assert(await page.getByLabel('筛选模型').inputValue());
await mix.getByRole('button',{name:'查看所有模型'}).click();
assert.equal(await page.getByLabel('筛选模型').inputValue(),'');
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
// A directory reassignment fills unknown owners but cannot move the 35 tokens
// already posted to GPT-003. Its managed profile contributes another 45.
assert.equal(await card('Token 消耗').textContent(),'80');
assert.equal(await logs.count(),2);
await page.getByLabel('筛选账号').selectOption('');
await card('请求数').filter({hasText:'57'}).waitFor();
assert.equal(await card('Token 消耗').textContent(),'4,280');
await button('近 30 天').click();
await card('请求数').filter({hasText:'55'}).waitFor();
const cachedIndex = await readFile(join(data,'usage-index.cache'));
assert(cachedIndex.subarray(0,19).equals(Buffer.from('ACCOUNT-DESK-USAGE\x01')));
assert(!cachedIndex.includes(Buffer.from('gpt-5.6-sol')));
const offlineFolder = `${folder}-offline`;
await rename(folder,offlineFolder);
try {
  await button('刷新用量').click();
  await page.getByText(/部分日志暂时无法读取，已保留上次统计/).waitFor();
  assert.equal(await card('请求数').textContent(),'55');
  await button('锁定账号库').click();
  await page.getByLabel('主密码',{exact:true}).fill(master);
  await button('解锁').click();
  await button('用量统计').click();
  await button('近 30 天').click();
  await card('请求数').filter({hasText:'55'}).waitFor();
} finally {
  await rename(offlineFolder,folder);
}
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
const offers = page.getByRole('list',{name:'所选报价渠道与商品'});
assert.equal(await offers.count(),0);
await page.locator('.offer-ladder button').first().click();
await offers.getByText(/自建卡网/).waitFor();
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
const offer = page.getByRole('group',{name:'按有货报价筛选'}).getByRole('button').first();
await offer.click();
assert.equal(await offer.getAttribute('aria-pressed'),'true');
await offers.getByText(/模拟 Plus/).first().waitFor();
await offer.click();
assert.equal(await page.getByLabel('最低价',{exact:true}).inputValue(),'');
await page.getByLabel('最高价').fill('11');
assert.equal(await page.locator('.offer-ladder button').count(),2);
await page.getByText('2 条有货 · 已知库存 12 · 1 条有货报价未提供数量',{exact:true}).waitFor();
await page.getByLabel('最低价').fill('15');
await page.getByText(/请输入有效的价位范围/).waitFor();
await page.getByLabel('最低价').fill('');
await screenshot('price-preview.png');
await chart.hover({position:{x:25,y:70}});
await button('渠道原').waitFor();
await button('设置').click();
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
assert.equal(await hiddenRow.getAttribute('data-availability'),'unavailable');
assert.match(await visibleStatusEdge(hiddenRow),/rgb\(220, 71, 86\)/);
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
assert(await detailChoice('Codex 授权','已授权').isChecked());
await statusChoice('不可用').uncheck();
await hiddenRow.waitFor({state:'hidden'});
await uncheckedRow.waitFor();
await accountRow('atlas@example.com').waitFor();
await detailChoice('套餐','Go').uncheck();
await goRow.waitFor({state:'hidden'});
await screenshot('detailed-filters.png');
await page.keyboard.press('Escape');
await detailedPanel.waitFor({state:'hidden'});
const quickChoices = [['套餐','pro200'], ['状态','available']];
for (const [name,value] of quickChoices) await quickFilter(name).selectOption(value);
await accountSearch.fill('atlas@example.com');
await accountRow('atlas@example.com').waitFor();
assert.equal(await accountRows.count(),1);
await button('使用价值').click();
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
assert.equal(await backdrop(),'rgb(248, 251, 250)');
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
assert(await detailChoice('Codex 授权','已授权').isChecked());
await hiddenRow.waitFor();
await page.keyboard.press('Escape');
const beforeImport = await accountRows.count();
await button('快速导入').click();
const importPanel = page.getByRole('dialog',{name:'快速导入账号',exact:true});
const importButton = name => importPanel.getByRole('button',{name,exact:true});
assert(await importPanel.evaluate(dialog=>Math.abs(dialog.getBoundingClientRect().bottom-dialog.querySelector('.modal-footer').getBoundingClientRect().bottom)<4));
await importPanel.screenshot({path:join(output,'intake-empty.png'),animations:'disabled'});
const batchStart = importPanel.getByLabel('起始编号',{exact:true});
const batchEnd = importPanel.getByLabel('结束编号',{exact:true});
const batchDate = importPanel.getByLabel(/^订阅购买日/);
await importPanel.getByLabel('导入文本',{exact:true}).fill([
  'batch-first@example.test----mock-password----',
  'atlas@example.com----mock-duplicate----',
  'batch-second@example.test----mock----second----otpauth://totp/batch?secret=JBSWY3DPEHPK3PXP',
].join('\n'));
await importButton('检查格式').click();
await importPanel.getByText('可添加 2 条，跳过 1 条',{exact:true}).waitFor();
await importPanel.screenshot({path:join(output,'intake-review.png'),animations:'disabled'});
await importPanel.getByRole('button',{name:/第 2 行/}).click();
assert(await importPanel.getByLabel('导入文本',{exact:true}).evaluate(area =>
  area.selectionStart === area.value.indexOf('atlas@example.com') && area.selectionEnd === area.value.indexOf('\n',area.selectionStart)));
await batchStart.fill('100');
await batchEnd.fill('100');
await importButton('导入 2 条').click();
await importPanel.getByRole('alert').filter({hasText:/有 1 个可用编号/}).waitFor();
assert.equal(await accountRows.count(),beforeImport);
await batchEnd.fill('101');
await batchDate.fill('2028-02-01');
await importButton('导入 2 条').click();
await importPanel.getByText('已导入 2 条账号，跳过 1 条。',{exact:true}).waitFor();
await importPanel.getByText('当前编号 GPT-100 至 GPT-101',{exact:true}).waitFor();
await batchStart.fill('5');
await batchEnd.fill('7');
await batchDate.fill('2028-02-29');
await importButton('保存批量设置').click();
await importPanel.getByRole('status').filter({hasText:'已保存本批账号的设置。'}).waitFor();
await importPanel.getByText('当前编号 GPT-006 至 GPT-007',{exact:true}).waitFor();
await screenshot('quick-import-batch.png');
await importButton('完成').click();
await importPanel.waitFor({state:'hidden'});
const batchSnapshot = await page.evaluate(()=>window.__TAURI_INTERNALS__.invoke('snapshot'));
const batchAccount = batchSnapshot.accounts.find(row=>row.email==='batch-second@example.test');
assert(batchAccount.hasPassword && batchAccount.hasTotp);
assert(!/mock----second|JBSWY3DPEHPK3PXP/.test(JSON.stringify(batchSnapshot)));
const readDenied = (vaultGeneration,editVersion) => page.evaluate(args=>
  window.__TAURI_INTERNALS__.invoke('read_editor_credentials',args).then(()=>false,()=>true),
  {id:batchAccount.id,vaultGeneration,editVersion});
await button('锁定账号库').click();
await page.getByLabel('主密码',{exact:true}).waitFor();
assert(await readDenied(batchSnapshot.vaultGeneration,batchAccount.editVersion));
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await button('账号枢纽').click();
assert(await readDenied(batchSnapshot.vaultGeneration,batchAccount.editVersion));
const newGeneration = await page.evaluate(async()=>(await window.__TAURI_INTERNALS__.invoke('snapshot')).vaultGeneration);
assert(await readDenied(newGeneration,'stale'));
for (const [number,email] of [['GPT-006','batch-first@example.test'],['GPT-007','batch-second@example.test']]) {
  await accountRow(email).getByText('本地 '+number.replace(/^GPT-/,''),{exact:true}).waitFor();
  await button('查看 '+number+' 详情').click();
  await dialog.getByText('2028-02-29',{exact:true}).waitFor();
  await dialog.getByText('2028-03-30 （估算）',{exact:true}).waitFor();
  const editor = page.getByRole('dialog',{name:'编辑账号',exact:true});
  const pass = editor.getByLabel('密码',{exact:true});
  const seed = editor.getByLabel('验证器密钥',{exact:true});
  const editCredentials = async (password,totp) => {
    await dialog.getByRole('button',{name:'编辑账号',exact:true}).click();
    await editor.getByRole('heading',{name:'登录凭据'}).scrollIntoViewIfNeeded();
    await editor.locator('input[type=password]:enabled').first().waitFor();
    assert.equal(await pass.getAttribute('type'),'password');
    assert.equal(await seed.getAttribute('type'),'password');
    assert(await pass.inputValue()===password && await seed.inputValue()===totp,'wrong credentials in editor');
  };
  if (number==='GPT-006') {
    await editCredentials('mock-password','');
  } else {
    await editCredentials('mock----second','JBSWY3DPEHPK3PXP');
    const toggle = name => editor.getByRole('button',{name,exact:true}).click();
    await toggle('显示密码');
    assert.equal(await pass.getAttribute('type'),'text');
    assert.equal(await seed.getAttribute('type'),'password');
    await pass.focus();
    await pass.evaluate(input=>input.setSelectionRange(8,14));
    await page.keyboard.insertText('edited');
    await toggle('显示验证器密钥');
    await toggle('隐藏密码');
    assert.equal(await pass.getAttribute('type'),'password');
    assert.equal(await seed.getAttribute('type'),'text');
    await page.evaluate(()=>window.dispatchEvent(new Event('blur')));
    await editor.getByRole('button',{name:'显示验证器密钥'}).waitFor();
    assert.equal(await seed.getAttribute('type'),'password');
    await editor.getByRole('button',{name:'保存账号'}).click();
    await editCredentials('mock----edited','JBSWY3DPEHPK3PXP');
    await editor.getByLabel('备注',{exact:true}).fill('保留原凭据');
    await editor.getByRole('button',{name:'保存账号'}).click();
    await editCredentials('mock----edited','JBSWY3DPEHPK3PXP');
    await pass.fill('replacement');
    await toggle('显示验证器密钥');
    await editor.getByLabel('清除已保存密钥',{exact:true}).check();
    assert(await editor.getByRole('button',{name:'显示验证器密钥'}).isDisabled());
    assert(await seed.isDisabled() && await seed.inputValue()==='');
    await editor.getByRole('button',{name:'保存账号'}).click();
    await editCredentials('replacement','');
  }
  await editor.getByRole('button',{name:'取消',exact:true}).click();
  await dialog.getByRole('button',{name:'关闭',exact:true}).click();
}
console.log('PASS: masked imported credentials after unlock, edit, replacement, removal and stale read rejection');
await accountRow('haven@example.com').getByText('本地 005',{exact:true}).waitFor();
assert.equal(await accountRows.count(),beforeImport+2);
await page.clock.install();
const overdueDays = async (region) => {
  const field = region.getByText(/^已逾期 \d+ 天$/);
  await field.waitFor();
  return Number((await field.textContent()).match(/\d+/)[0]);
};
await button('使用价值').click();
const activeOverdue = await overdueDays(page.getByRole('table',{name:'Go 账号得分',exact:true}).getByRole('row').filter({hasText:'GPT-003'}));
await button('账号枢纽').click();
await button('查看 GPT-005 详情').click();
const suspendedOverdue = await overdueDays(dialog);
await dialog.getByRole('button',{name:'标记不可用',exact:true}).click();
await dialog.getByText('不可用',{exact:true}).waitFor();
await dialog.getByRole('button',{name:'关闭',exact:true}).click();
await page.clock.fastForward(2 * 24 * 60 * 60 * 1000);
await button('锁定账号库').click();
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await button('账号枢纽').click();
await button('查看 GPT-005 详情').click();
assert.equal(await overdueDays(dialog),suspendedOverdue);
await dialog.getByRole('button',{name:'确认可用',exact:true}).click();
await dialog.getByText(`已逾期 ${suspendedOverdue+2} 天`,{exact:true}).waitFor();
await dialog.getByRole('button',{name:'关闭',exact:true}).click();
await button('查看 GPT-003 详情').click();
assert.equal(await overdueDays(dialog),activeOverdue+2);
await dialog.getByRole('button',{name:'关闭',exact:true}).click();
await button('查看 GPT-005 详情').click();
const freeTexture = await avatarTexture(dialog);
await dialog.getByRole('button',{name:'编辑账号',exact:true}).click();
await page.getByLabel('套餐',{exact:true}).selectOption('pro100');
await button('保存账号').click();
await dialog.locator('.avatar.plan-pro100').waitFor();
await page.waitForFunction(old => {
  const canvas = document.querySelector('dialog[open] .avatar canvas');
  return canvas && canvas.toDataURL() !== old;
},freeTexture.image);
const upgradedTexture = await avatarTexture(dialog);
assert.equal(upgradedTexture.shape,freeTexture.shape);
assert.notEqual(upgradedTexture.image,freeTexture.image);
await dialog.getByRole('button',{name:'关闭',exact:true}).click();
await localStatus.getByText('点击检测',{exact:true}).waitFor();
const localStarts = () => readFile(join(localHome,'local-launches.txt'),'utf8');
const beforeIdle = await localStarts();
await page.clock.fastForward(65_000);
await page.evaluate(()=>window.dispatchEvent(new Event('focus')));
await changeLocalLogin({email:'haven@example.com',userId:'user_haven',limits:{planType:'plus',
  primary:{usedPercent:17,windowDurationMins:300,resetsAt:Math.floor(Date.now()/1000)+3600}}},'GPT-005');
const manualDesktop = await page.evaluate(async () =>
  (await window.__TAURI_INTERNALS__.invoke('snapshot')).accounts.find(row=>row.email==='haven@example.com'));
assert(!manualDesktop.linkProfile);
assert.equal(manualDesktop.plan,'plus');
assert.equal(manualDesktop.observed?.quota?.windows[0].usedPercent,17);
assert.equal(await localStarts(),beforeIdle+'x');
console.log('PASS: no idle desktop detection and manual quota without a linked profile');

// Keep a local read open while replacing the vault session. A new UI session
// must not open another CLI or switch the desktop login under the first one.
const beforeLock = await localStarts();
await writeFile(join(localHome,'hold-check'),'1');
await localStatus.click();
for (let i=0; i<60 && !(await readdir(localHome)).includes('check-running'); i++) await page.waitForTimeout(50);
assert((await readdir(localHome)).includes('check-running'));
await button('锁定账号库').click();
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await localStatus.getByText('检测中…',{exact:true}).waitFor();
assert(await localStatus.isDisabled());
const rejected = await page.evaluate(async () => {
  const invoke = window.__TAURI_INTERNALS__.invoke;
  return Promise.all([
    invoke('local_codex_identity',{force:true}),
    invoke('switch_desktop_account',{id:'00000000-0000-0000-0000-000000000000'}),
  ].map(request => request.then(() => false, error => String(error).includes('本机 Codex 正在检测登录或切换账号'))));
});
assert.deepEqual(rejected,[true,true]);
assert.equal(await localStarts(),beforeLock+'x');
await writeFile(join(localHome,'release-check'),'1');
await localStatus.getByText('点击检测',{exact:true}).waitFor();
await localStatus.click();
await localStatus.getByText('GPT-005',{exact:true}).waitFor();
assert.equal(await localStarts(),beforeLock+'xx');
console.log('PASS: local detection and desktop switching stay exclusive across lock and unlock');
await changeLocalLogin({email:'haven@example.com',userId:'user_haven',limits:{planType:'plus',
  primary:{usedPercent:91,windowDurationMins:300,resetsAt:Math.floor(Date.now()/1000)+3600}},
  switchTo:{email:'other@example.com'}},'登录已变化，请重新检测');
assert.equal(await page.locator('[data-local-login=true]').count(),0);
const snapshot = () => page.evaluate(()=>window.__TAURI_INTERNALS__.invoke('snapshot'));
const original = (await snapshot()).accounts;
assert.equal(original.find(row=>row.email==='haven@example.com').observed.quota.windows[0].usedPercent,17);
console.log('PASS: changed desktop login clears the highlight and discards the unverified quota');

// Stop the batch between a confirmed rejection and another profile's response.
const [slow,denied] = original.filter(row=>row.linkProfile && row.observed?.state==='connected' && row.availability!=='unavailable');
assert(slow && denied);
const slowDir = join(data,'codex',slow.linkProfile);
const deniedDir = join(data,'codex',denied.linkProfile);
await writeFile(join(slowDir,'hold-profile'),'1');
await writeFile(join(deniedDir,'revoke-profile'),'1');
const runBatch = ids => page.evaluate(ids=>window.__TAURI_INTERNALS__.invoke('refresh_accounts',{ids,automatic:false})
  .then(()=>null,error=>String(error)),ids);
const pendingBatch = runBatch([slow.id,denied.id]);
const deniedState = async () => (await snapshot()).accounts.find(row=>row.id===denied.id).observed.state;
for (let i=0; i<100; i++) {
  if ((await readdir(slowDir)).includes('profile-running') && await deniedState()==='reauth') break;
  await page.waitForTimeout(50);
}
assert((await readdir(slowDir)).includes('profile-running'));
assert.equal(await deniedState(),'reauth');
// Exercise real Tauri commands while the mock CLI is blocked, without retries.
const localOnly = original.find(row=>row.email==='batch-first@example.test');
assert(localOnly && !localOnly.linkProfile);
const removeDuringCheck = id => page.evaluate(id=>window.__TAURI_INTERNALS__.invoke('remove_account',{id})
  .then(result=>result.warning,error=>String(error)),id);
assert.match(await removeDuringCheck(slow.id),/此账号正在检查额度/);
assert.equal(await removeDuringCheck(localOnly.id),null);
assert(!(await snapshot()).accounts.some(row=>row.id===localOnly.id));
assert((await snapshot()).accounts.some(row=>row.id===slow.id && row.linkProfile===slow.linkProfile));
console.log('PASS: an active CLI check protects only its own account and allows unrelated local deletion');
await button('锁定账号库').click();
await page.getByLabel('主密码',{exact:true}).waitFor();
await writeFile(join(slowDir,'release-profile'),'1');
assert.match(await pendingBatch,/账号库已锁定/);
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await localStatus.getByText('点击检测',{exact:true}).waitFor();
assert.equal(await deniedState(),'reauth');
assert(!(await snapshot()).accounts.some(row=>row.id===localOnly.id));
// Unlock may already be refreshing other profiles. Wait only for that job.
let batchError = await runBatch([denied.id]);
for (let i=0; i<50 && batchError==='已有额度检查正在进行，请稍后再试。'; i++) {
  await page.waitForTimeout(100);
  batchError = await runBatch([denied.id]);
}
assert.equal(batchError,null);
assert.equal(await readFile(join(deniedDir,'rejected-checks.txt'),'utf8'),'x');
console.log('PASS: locking during a slow batch preserves earlier 401 and blocks retry');
const archivedId=original.find(r=>r.email==='atlas@example.com').id;
await page.evaluate(id=>window.__TAURI_INTERNALS__.invoke('remove_account',{id}),archivedId);
await button('锁定账号库').click();
await page.getByLabel('主密码',{exact:true}).fill(master);
await button('解锁').click();
await button('用量统计').click();
await button('全部').click();
const historicalLabel='历史账号 · '+archivedId.slice(0,8);
await page.getByLabel('筛选账号').selectOption({label:historicalLabel});
await logs.filter({hasText:historicalLabel}).first().waitFor();
assert.equal(await logs.filter({hasText:'未归属'}).count(),0);
console.log('PASS: deleted account history has its own selectable group');
console.log('PASS: account receipts, plan-linked contour avatars, Codex status, review, filters, quick import, overdue days, quota, usage and prices');
await browser.close();
