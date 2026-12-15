// Run with node tools/team-status-test.mjs. No browser, network or personal vault.
import assert from 'node:assert/strict';
import { createServer } from 'vite';

const vite = await createServer({
  configFile: false,
  server: {middlewareMode:true, hmr:false, watch:null},
  optimizeDeps: {noDiscovery:true},
});
try {
  const {accountQuickState, usageSummary, withTeamUsage} = await vite.ssrLoadModule('/src/team-usage.tsx');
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
  const original = {state:'connected',onlineVerifiedAt:now-500};
  const merge = latest => withTeamUsage([{id:'local',teamUsageId:'a',availability:'available',observed:original}],
    {...team,accounts:[{remoteId:'a',latest}]})[0];
  for (const latest of [{...obs,availability:'unavailable'},{...obs,state:'reauth'},
    {...obs,state:'identityMismatch'},{...obs,state:'unreachable'}]) {
    assert.equal(merge(latest).observed,original);
    assert.equal(merge(latest).teamQuotaSource,undefined);
  }
  assert.equal(merge(obs).teamQuotaSource,'Lin');
  console.log('PASS: eligibility, expiration, selection vs login, disabled observations and valid quota sharing');
} finally {
  await vite.close();
}
