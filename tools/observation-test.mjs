// Pure domain checks and a synthetic monitor. No desktop profile or network access.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import ts from 'typescript';

function load(file, deps = {}) {
  const source = readFileSync(new URL('../src/'+file, import.meta.url),'utf8');
  const {outputText} = ts.transpileModule(source,{compilerOptions:{
    target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX
  }});
  const exports = {};
  new Function('exports','require',outputText)(exports, id=>{
    assert(Object.hasOwn(deps,id),id);
    return deps[id];
  });
  return exports;
}
const domain = load('domain.ts');
{
  const local = {id:'copy', email:'User@example.com', number:'GPT-066', tags:['同步冲突']};
  const peer = {id:'team', email:'user@example.com', number:'GPT-011', archivedAt:17, tags:[]};
  const book = {accounts:[local,peer],devices:{enabled:true,accounts:{team:{},other:{}}}};
  const lookup = domain.legacyConflictPeer;
  assert.deepEqual(lookup(local,book),{number:peer.number,archivedAt:17,teamArchived:undefined});
  assert.equal(lookup(local,{...book,accounts:[local,{...peer,teamArchived:true}]}).teamArchived,true);
  assert.equal(lookup({...local,tags:[]},book),null);
  assert.equal(lookup({...local,id:'other'},book),null);
  assert.equal(lookup({...local,email:'else@example.com'},book),null);
  assert.equal(lookup(local,{...book,accounts:[local,peer,{...peer,id:'other'}]}),null);
  assert.equal(lookup(local,{...book,accounts:[local,{...peer,pendingEmail:'new@example.com'}]}),null);
  assert.equal(lookup(local,{...book,devices:null}),null);
  assert.equal(lookup(local,{...book,devices:{...book.devices,suspended:true}}),null);
  console.log('PASS: legacy conflict hints include archived peers, exclude ambiguous or unrelated rows');
}
const deps = {'./domain':domain,'./owner-colors':load('owner-colors.ts'),'./quota-estimate':load('quota-estimate.ts')};
const {accountPool} = load('pool-health.ts',deps);
const {accountValue} = load('account-value.ts',{...deps,'./owner-colors':load('owner-colors.ts')});
const now = Math.floor(Date.now()/1000);
const quota = usedPercent => ({
  windows:[300,10080].map(durationMinutes=>({durationMinutes,usedPercent,resetsAt:now+3600})),
  resetCards:0,cardExpiries:[],nextCardExpiry:null,status:usedPercent===100?'limitReached':'available'
});
const observed = {state:'connected',checkedAt:now-100,onlineVerifiedAt:now-100,userId:'fixture',
  plan:'free',quota:quota(10)};
const row = {id:'one',email:'one@example.com',availability:'available',observed,plan:'plus',
  deviceReading:{at:now-1,name:'second',quota:quota(100)}};
{
  const first={...row,tags:['one'],editVersion:'unchanged',desktopSaved:true};
  const second={...structuredClone(row),id:'two',email:'two@example.com'};
  const prior={phase:'unlocked',vaultGeneration:3,accounts:[first,second]};
  const reuse=next=>domain.reuseSnapshotAccounts(prior,next);
  const same={...structuredClone(prior),manualOrder:true};
  assert.equal(reuse(same).accounts,prior.accounts);
  assert.equal(reuse(same).manualOrder,true);
  const moved={...same,accounts:[...same.accounts].reverse()};
  assert.equal(reuse(moved).accounts[0],second);
  assert.equal(reuse(moved).accounts[1],first);
  for(const change of [
    a=>a.deviceReading.quota.windows[0].usedPercent--,
    a=>a.tags.push('updated'),
    a=>delete a.desktopSaved,
    a=>a.desktopCurrent=true,
    a=>a.observed=null,
    a=>a.fingerprintHistory=[{detectedAt:now}],
  ]){
    const next=structuredClone(prior);
    change(next.accounts[0]);
    const actual=reuse(next);
    assert.equal(actual.accounts[0],next.accounts[0]);
    assert.equal(actual.accounts[1],second);
    assert.deepEqual(actual,next);
  }
  const locked={phase:'locked',deviceTrusted:false};
  assert.equal(reuse(locked),locked);
  assert.equal(domain.reuseSnapshotAccounts(locked,same),same);
  const other={...same,vaultGeneration:4};
  assert.equal(reuse(other),other);
  console.log('PASS: reorder reuses unchanged accounts, fresh readings and vault boundaries invalidate old views');
}
assert.equal(domain.effectiveStatus(row,now).kind,'limitReached');
assert.equal(accountPool([row],now).available,0);
assert.equal(accountValue(row,now).usable,0);
{
  const config = {settings:{desktopMonitor:true,cooperativeMonitor:true,smartMonitor:true},
    devices:{enabled:true,monitorLeases:true,accounts:{one:{activity:{a:now-86401}}}}};
  const saved = {...row,desktopSaved:true,deviceReading:null};
  const owned = {...saved,desktopCurrent:true,monitor:{name:'工作电脑',mine:true,device:'a',until:now+89}};
  const peer = {...owned,monitor:{...owned.monitor,mine:false}};
  const plan = (a,book=config)=>domain.monitorPlan(a,book,now);
  assert.equal(plan(saved).canPoll,false);
  assert.equal(plan(peer).canPoll,false);
  assert.equal(plan(owned).canPoll,true);
  assert.match(plan(peer).monitorStatus,/工作电脑/);
  assert.equal(plan({...owned,desktopCurrent:false}).canPoll,false);
  assert.equal(plan({...owned,desktopCurrent:true}).due,now-100+60);
  assert.equal(plan({...owned,observed:{...observed,quota:quota(100)}}).due,now+3540);
  const trial={kind:'separate',trial:true,willReset:true,windows:[{usedPercent:33,resetsAt:now+1600}]};
  const withTrial={...owned,observed:{...observed,quota:{...quota(100),skydive:trial}}};
  assert.equal(plan(withTrial).due,now-100+60);
  assert.equal(domain.effectiveStatus(withTrial,now).kind,'limitReached');
  trial.windows[0].usedPercent=100;
  assert.equal(plan(withTrial).due,now+1540);
  trial.windows[0].resetsAt=now;
  assert(plan(withTrial).due<=now);
  trial.willReset=false;
  assert.equal(plan(withTrial).due,now+3540);
  assert.equal(plan({...owned,monitorPaused:true}).canPoll,false);
  assert.equal(plan({...owned,monitor:{...owned.monitor,until:now}}).canPoll,false);
  assert.equal(plan({...owned,availability:'frozen'}).canPoll,false);
  const legacy = {...config,devices:{...config.devices,monitorLeases:false}};
  assert.equal(plan(saved,legacy).canPoll,false);
  assert.equal(plan(saved,{settings:config.settings}).canPoll,false);
  assert.equal(plan(saved,{settings:config.settings}).canSubscribe,true);
  assert.equal(plan(owned,legacy).canPoll,true);
  assert.equal(plan(owned,{settings:config.settings}).canPoll,true);
  const due=[owned,peer].map(a=>plan({...a,observed:{...observed,onlineVerifiedAt:now-1200}}))
    .filter(p=>p.canPoll && p.due<=now);
  assert.equal(due.length,1);
  console.log('PASS: one scheduled poll across two peers, expiry, adaptive intervals and legacy fallback');
}
const received = {...row,observed:null,deviceReading:{...row.deviceReading,quota:quota(10)}};
assert.equal(accountPool([received],now).available,1);
assert.equal(domain.effectiveStatus(received,now).kind,'available');
assert.equal(accountValue(received,now).plan,'plus');
assert.equal(domain.connectionState(received),undefined);
assert.equal(domain.displayObservation({...received,availability:'frozen'},now),null);
assert.equal(domain.displayObservation({...row,observed:{...observed,state:'identityMismatch'}},now),null);
assert.equal(domain.planGroup(row),'plus');
console.log('PASS: dashboard, ranking and list agree on remote readings without inventing a local login');

{
  const {renderToStaticMarkup}=await import('react-dom/server');
  const reactDeps={react:await import('react'),'react/jsx-runtime':await import('react/jsx-runtime'),'react-dom':await import('react-dom')};
  const {QuotaMeter}=load('quota-ui.tsx',{...deps,...reactDeps,'./hints':load('hints.tsx',reactDeps),'lucide-react':await import('lucide-react')});
  const trial={kind:'separate',trial:true,willReset:false,windows:[{usedPercent:41.5,durationMinutes:10080,resetsAt:now+3600}]};
  const remote={...received,deviceReading:{...received.deviceReading,quota:{...quota(10),skydive:trial}}};
  const meter=(account,time=now)=>renderToStaticMarkup(QuotaMeter({account,now:time}));
  assert.match(meter(remote),/Skydive 试用 · 每周剩余 58.5%/);
  for(const options of [{},{compact:true},{compact:true,dashboard:true}]){
    const bars=renderToStaticMarkup(QuotaMeter({account:remote,now,...options}));
    assert.match(bars,/<progress/);
    assert.doesNotMatch(bars,/class="quota-dial"/);
  }
  const cards=renderToStaticMarkup(QuotaMeter({account:remote,now,compact:true,dials:true}));
  assert.equal((cards.match(/class="quota-arc"/g)||[]).length,3);
  assert.match(cards,/<span class="dial-reset">1h<\/span>/);
  const precise=renderToStaticMarkup(QuotaMeter({account:remote,now:now+61,compact:true}));
  assert.match(precise,/59m 到期/);
  const combinedTime=renderToStaticMarkup(QuotaMeter({account:remote,now:now-901,compact:true,dials:true}));
  assert.match(combinedTime,/aria-label="到期".*1h 16m/);
  assert.match(combinedTime,/aria-valuetext="58.5% · 1h 16m 到期"/);
  assert.doesNotMatch(cards,/<progress|dial-caption/);
  assert.match(meter(remote),/1 小时后到期/);
  assert.match(meter(remote,now+3600),/已到期/);
  assert.doesNotMatch(meter({...remote,availability:'frozen'}),/Skydive/);
  assert.doesNotMatch(meter({...remote,observed:{...observed,state:'identityMismatch'}}),/Skydive/);
  assert.deepEqual(accountPool([remote],now),accountPool([received],now));
  assert.deepEqual(accountValue(remote,now),accountValue(received,now));
  console.log('PASS: separate Skydive trial renders in details and respects identity, expiry and Codex totals');
}

const inventory = {...quota(10),resetCards:2,nextCardExpiry:now+3600,cardExpiries:[now+3600,now+7200]};
const quotaOnly = {...quota(10),resetCards:null};
const teamQuotaOnly = {...row,observed:{...observed,quota:inventory},deviceReading:{...row.deviceReading,quota:quotaOnly}};
const combined = domain.displayObservation(teamQuotaOnly,now);
assert.equal(combined.onlineVerifiedAt,now-1);
assert.equal(combined.verifiedBy,teamQuotaOnly.deviceReading.name);
assert.equal(combined.quota.cardsCheckedAt,now-100);
assert.equal(combined.quota.resetCards,2);
assert.equal(domain.positiveResetCards(teamQuotaOnly),true);
const localQuotaOnly = {...row,observed:{...observed,checkedAt:now,onlineVerifiedAt:now,quota:quotaOnly},
  deviceReading:{...row.deviceReading,quota:inventory}};
assert.equal(domain.positiveResetCards(localQuotaOnly),true);
const emptyStock = {...teamQuotaOnly,deviceReading:{...row.deviceReading,quota:quota(10)}};
assert.equal(domain.positiveResetCards(emptyStock),false);
console.log('PASS: quota-only readings keep the last verified card stock and its own timestamp');

let cursor=0, effects=[];
const state=[],callbacks=[];
const react={
  createContext:()=>({}),useEffect:fn=>effects.push(fn),
  useRef:x=>state[cursor++]??={current:x},
  useState:x=>{const i=cursor++; if(!(i in state))state[i]=x; return [state[i],v=>state[i]=v];}
};
globalThis.window={setTimeout:fn=>callbacks.push(fn),clearTimeout:()=>{}};
const identity={email:row.email,userId:'fixture',verifiedAccount:row.id};
const results=[identity,null,identity,new Error('temporarily unavailable')];
const mock={
  react,'react/jsx-runtime':{jsx:()=>{},jsxs:(_,props)=>props},'lucide-react':{},
  '@tauri-apps/api/core':{invoke:async cmd=>{
    assert.equal(cmd,'monitor_desktop');
    const next=results.shift();
    if(next instanceof Error)throw next;
    return next;
  }}
};
const {useLocalLogin}=load('local-login.tsx',{...deps,...mock});
function render(accounts=[row]){
  cursor=0;effects=[];
  return useLocalLogin({accounts,vaultGeneration:1,settings:{desktopMonitor:true}},false);
}
render();effects.forEach(fn=>fn());
for(const expected of ['one',undefined,'one',undefined]){
  await callbacks.shift()();
  assert.equal(render().accountId,expected);
  assert.equal(render([{...row,id:'other'},row]).accountId,expected);
  assert.equal(render([{...row,id:'other'},{...row,id:'third'}]).accountId,undefined);
}
console.log('PASS: empty and unsuccessful samples clear the previous desktop badge');
// An explicit check supersedes the initial 1.5s sample. The next normal poll
// must still clear a previously verified login after sign-out.
let timer,wait,manual;
globalThis.window={
  setTimeout:(fn,ms)=>{assert(!timer); timer=fn;wait=ms;return 1;},
  clearTimeout:id=>{if(id!==undefined)assert.equal(id,1);timer=undefined;}
};
state.length=0;
const manualHook=load('local-login.tsx',{...deps,...mock,'@tauri-apps/api/core':{
  invoke:async(cmd,args)=>{
    assert.equal(cmd,'monitor_desktop');
    if(args.automatic)return null;
    manual={cmd,args};
    return identity;
  }
}});
function withAuth(monitoring=true){
  cursor=0;effects=[];
  return manualHook.useLocalLogin({accounts:[row],vaultGeneration:1,settings:{desktopMonitor:monitoring}},false);
}
const initial=withAuth();
effects.forEach(fn=>fn());
assert.equal(wait,1500);
await initial.refresh(row.id);
assert.deepEqual(manual,{cmd:'monitor_desktop',args:{automatic:false,expectedAccount:row.id}});
assert.equal(withAuth().accountId,row.id);
assert.equal(wait,60000);
const poll=timer;
timer=undefined;
await poll();
assert.equal(withAuth().accountId,undefined);
state.length=0;timer=undefined;manual=undefined;
const disabled=withAuth(false);
effects.forEach(fn=>fn());
assert.equal(timer,undefined);
await disabled.refresh(row.id);
assert.deepEqual(manual,{cmd:'monitor_desktop',args:{automatic:false,expectedAccount:row.id}});
assert.equal(timer,undefined);
console.log('PASS: disabled monitoring permits a one-shot check without scheduling further requests');
console.log('PASS: explicit check replaces the initial timer and the next monitor clears a signed-out account');
const {updateHidden}=load('app-updates.tsx',{...mock,'../package.json':{},'./ui':{}});
const snooze={version:'1',until:1000};
assert(updateHidden(snooze,'1',999));
assert(!updateHidden(snooze,'1',1000));
assert(updateHidden({...snooze,until:null},'1',1001));
assert(!updateHidden({...snooze,until:null},'2',1001));
console.log('PASS: update snooze expires and version-specific skip allows newer releases');
