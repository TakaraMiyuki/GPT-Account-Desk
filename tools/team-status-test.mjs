// Run with node tools/team-status-test.mjs. No browser, network or personal vault.
import assert from 'node:assert/strict';
import { createServer } from 'vite';

const vite = await createServer({
  configFile: false,
  server: {middlewareMode:true, hmr:false, watch:null},
  optimizeDeps: {noDiscovery:true},
});
try {
  const {accountQuickState, usageSummary} = await vite.ssrLoadModule('/src/team-usage.tsx');
  const now = Math.floor(Date.now()/1000);
  const team = {
    enabled:true, connected:true, usageSupported:true, userId:'one', usage:[],
    workspace:{time:now, directory:{a:{}}, members:[{id:'two',name:'Lin'}], activity:[]},
    excluded:[], usageLinks:{}, conflicts:[],
  };
  const quota = {status:'available',windows:[
    {durationMinutes:300, resetsAt:now+1000, usedPercent:10},
    {durationMinutes:10080, resetsAt:now+3600, usedPercent:10},
  ]};
  const obs = {state:'connected',availability:'available',onlineVerifiedAt:now-60,
    observedAt:now,sourceUser:'Lin',quota};
  const {quotaStale, cardsStale, effectiveStatus, connectionState, displayObservation, needsAttention} = await vite.ssrLoadModule('/src/domain.ts');
  const {accountPool,previewQuota,previewGlobalReset} = await vite.ssrLoadModule('/src/pool-health.ts');
  const plus = {availability:'available',plan:'plus',observed:obs};
  const poolAt = (time,row=plus)=>accountPool([row],time).pools[0];
  assert.equal(poolAt(now+999).short.remaining,90);
  const reset=poolAt(now+1000);
  assert.deepEqual(reset.short,{reported:0,estimated:1,remaining:100});
  assert.deepEqual(reset.week,{reported:1,estimated:0,remaining:90});
  assert.equal(reset.rated,0);
  assert.equal(reset.estimatedUsableShort,100);
  assert.equal(previewQuota(reset,now+2000).usableShort,100);
  assert.equal(previewGlobalReset(reset,now+2000).short.remaining,100);
  assert.equal(poolAt(now+3600).short.remaining,0);
  for(const used of [95,100]){
    const limited={...quota,status:'limitReached',windows:quota.windows.map((w,i)=>({...w,usedPercent:i?used:100}))};
    const capped=poolAt(now+1000,{...plus,observed:{...obs,quota:limited}});
    assert.equal(capped.estimatedUsableShort,used===95?32:0);
    assert.equal(capped.week.remaining,100-used);
  }
  assert(!poolAt(now+1000,{...plus,availability:'frozen'}));
  assert.equal(poolAt(now+1000,{...plus,observed:{...obs,state:'reauth'}}).short.estimated,0);
  const fresh={...obs,onlineVerifiedAt:now+1001,quota:{...quota,windows:quota.windows.map(w=>({...w,resetsAt:now+3600}))}};
  assert.deepEqual(poolAt(now+1001,{...plus,observed:fresh}).short,{reported:1,estimated:0,remaining:90});
  assert.equal(quota.windows[0].usedPercent,10);
  console.log('PASS: estimated short reset, weekly cap, stale exclusions and verified replacement');
  for(const state of ['reauth','unreachable']){
    const row={availability:'available',observed:{...obs,state,checkedAt:now-30},deviceReading:{at:now-1,name:'Desk',quota}};
    assert.equal(effectiveStatus(row,now).kind,'available');
    assert.equal(connectionState(row),state);
    assert(!needsAttention(row));
    assert.equal(displayObservation(row,now).detail,'Desk 核验');
    assert.equal(displayObservation(row,now+3700),row.observed);
    for(const at of [now-50,now-30])assert.equal(displayObservation({...row,deviceReading:{at,quota}},now),row.observed);
    for(const availability of ['frozen','unavailable']){
      assert.equal(effectiveStatus({...row,availability},now).kind,availability);
      assert.equal(displayObservation({...row,availability},now),null);
    }
    assert.equal(effectiveStatus({...row,observed:{...row.observed,state:'identityMismatch'}},now).kind,'unchecked');
  }
  console.log('PASS: newer team quota recovers account status while local authentication stays independent');
  const old = {...obs, onlineVerifiedAt:now-7200};
  const status = (observed,time=now)=>effectiveStatus({observed,availability:'available'},time);
  assert(!quotaStale(old,now) && !cardsStale(old,now));
  assert.equal(status(old).label,'Codex 可用');
  assert.equal(status({...old,state:'unreachable'}).label,'暂无法核验');
  assert.equal(status({...old,quota:null}).label,'未返回额度');
  const low={...old, quota:{...quota, windows:[{...quota.windows[0],usedPercent:99},quota.windows[1]]}};
  assert.equal(status(low).label,'额度不足');
  assert.equal(status(low,now+1000).label,'Codex 可用');
  assert.equal(status(low,now+3600).label,'周期已结束');
  assert.equal(status({...low,quota:{...low.quota,status:'workspaceLimited'}},now+3600).label,'工作区受限');
  console.log('PASS: personal quota remains valid across hours, real resets and failed checks stay distinct');
  const quick = (latest, overrides={}) =>
    accountQuickState({remoteId:'a',latest},{},{...team,...overrides},now);
  const valid = quick(obs);
  assert(valid.usable);
  for (const latest of [null, {...obs,state:'identityMismatch'}, {...obs,state:'reauth'},
    {...obs,availability:'unavailable'}, {...obs,availability:'unchecked'},
    {...obs,onlineVerifiedAt:null}, {...obs,quota:null}, {...obs,quota:{...quota,status:'limitReached'}}]) {
    assert.equal(quick(latest).usable,false);
  }
  assert.equal(quick(obs,{connected:false}).usable,false);
  for (const reset of [now-1,now,null]) {
    const stale = quick({...obs,quota:{...quota,windows:[{...quota.windows[0],resetsAt:reset},quota.windows[1]]}});
    assert.equal(stale.label,'待核验');
    assert(!stale.usable && stale.score < valid.score);
  }
  const mark = {userId:'two',accountId:'a',markedAt:now-250,userName:'Lin'};
  const selected = {...team,usage:[mark]};
  assert.equal(quick(obs,selected).label,'Lin近期选择');
  assert(!quick(obs,selected).usable);
  assert.equal(usageSummary(selected,'a',false,now+51),undefined);
  assert.equal(usageSummary({...selected,workspace:null},'a',false,now).label,'Lin近期选择');
  const workspace = {...team.workspace, activity:[{...mark,at:now,seen:null}]};
  assert.equal(quick(obs,{workspace}).label,'Lin近期登录');
  console.log('PASS: directory eligibility, expiration, selection vs login');
} finally {
  await vite.close();
}
